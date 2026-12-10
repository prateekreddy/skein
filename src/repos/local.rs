//! A repo that lives only on this machine: making its master copy, empty, from a folder skein
//! was handed, or as a one-time copy of a remote, finding that copy again, and the folder upload
//! it may start from.

use super::*;

/// What a repo that lives only on this machine starts from (SKEIN-1660; the owner's decision A1:
/// "a local-only repo can start empty, from an uploaded folder, or as a one-time copy of a GitHub
/// repo").
#[derive(Debug, Clone, Copy)]
pub enum LocalStart<'a> {
    /// Nothing: one empty first commit on `main`, so its first box has a branch to start on.
    Empty,
    /// The files in this directory, as its first commit. The directory is one skein holds (an
    /// upload it received), never a path a person typed: skein runs inside the fleet sandbox and
    /// cannot read the person's own disk. Read once; nothing remembers where it was.
    Folder(&'a Path),
    /// Every branch and tag of this remote as they are now. Copied once: the master copy keeps
    /// no `origin`, so nothing fetches from the remote again and no box pushes to it.
    Copy(&'a str),
}

/// What [`add_machine_only_repo`] did: the repo it registered, and whether its master copy was
/// one already on disk, kept from a repo of this name removed earlier.
#[derive(Debug, Clone, Serialize)]
pub struct MachineOnlyAdded {
    pub repo: Repo,
    /// Set when no new master copy was made: says what was kept instead.
    pub kept: Option<String>,
}

/// The branch a master copy skein starts itself is made on.
const FIRST_BRANCH: &str = "main";

/// A machine-only repo's **master copy** — `~/.skein/repos/<id>/master`: the bare repository its
/// boxes push to, standing where a remote stands for any other repo ([`Repo::machine_only`]).
///
/// Beside the repo's mirror and not in place of it. The repo's boxes are bound this directory
/// read-write, so they can write its `config`, and git run *in* a repository obeys that config
/// (`docs/architecture.md` §9.1: "a box that could write that mirror's `config` would still get
/// execution as the host user"). So skein never runs git in it once it is made: it is fetched
/// from, over git's own transport, into the mirror, and the mirror is what skein reads.
pub fn master_path(id: &str) -> PathBuf {
    skein_home().join("repos").join(id).join("master")
}

/// The master copy of machine-only repo `repo`, or why it cannot be used: an error when it is not
/// there, in words for the owner. Nothing can remake it, since it is the upstream, and a box start
/// should say that instead of failing at a `git fetch` of a path.
///
/// Asked of the directory's own files and never of git, for the reason on [`master_path`].
pub fn master_copy(repo: &Repo) -> Result<PathBuf, String> {
    let at = master_path(&repo.id);
    match mirror_is_made(&at) {
        true => Ok(at),
        false => Err(format!(
            "{id} lives only on this machine, and its master copy at {at} is gone. skein has no \
             other remote to bring it back from. Its mirror at {mirror} and each of its boxes' \
             checkouts hold what they had fetched: `git clone --bare {mirror} {at}` on the fleet \
             puts a copy back, and a box then pushes what only it has.",
            id = repo.id,
            at = at.display(),
            mirror = mirror_path(&repo.id).display(),
        )),
    }
}

/// Where the launcher binds a box's master copy, read-write, or empty for a box whose repo has a
/// remote (`fleet::session_script`, `SKEIN_BOX_MASTER`). No box is given a mirror, its own
/// repo's included.
pub fn box_master_copy(box_name: &str) -> String {
    repo_for_box(box_name)
        .filter(|r| r.machine_only)
        .map(|r| master_path(&r.id).to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// **Add a repo that lives only on this machine** (SKEIN-1660): make its master copy at
/// [`master_path`], mirror that as any repo's remote is mirrored, provision its store and kit,
/// and record it with [`Repo::machine_only`] set and no `source`.
///
/// **This is not the local-path repo that was removed** (`f9174ae4`). That one registered a
/// checkout on the person's disk as the repo's upstream, which skein then read at every box start
/// (to clone from, and to copy gitignored files out of) and which is not reachable from inside
/// the fleet sandbox. Here nothing outside skein's own home is read after the add returns, and at
/// the add the only things read are the directory skein itself was handed ([`LocalStart::Folder`],
/// an upload) or a remote, once ([`LocalStart::Copy`]). [`add_repo`] still refuses a path.
///
/// Refused before anything is written: an id that is not a name, an id any registered repo holds,
/// and an id whose mirror is still on disk from a repo with a remote that was removed (its
/// history would be offered to this repo's boxes). The master copy is made beside its final path
/// and renamed into place only when whole, so a start that fails leaves nothing to be found later.
///
/// A master copy already at the path (removal keeps a repo's files) is kept when the start is
/// [`LocalStart::Empty`], and said in [`MachineOnlyAdded::kept`]: that is how a machine-only repo
/// removed from skein is added back with its history. The other two starts refuse over it, since
/// they would have to replace it.
pub fn add_machine_only_repo(id: &str, start: LocalStart) -> Result<MachineOnlyAdded, String> {
    let id = id.trim().to_string();
    if !valid_name(&id) {
        return Err(repo_id_refusal(&id));
    }
    if let LocalStart::Copy(from) = start {
        if !registrable_source(from) {
            return Err(format!(
                "{from} is not a git URL, and a one-time copy is cloned from one: give the \
                 repo's https://, ssh:// or git@ address. To start from files on your machine, \
                 choose the folder instead."
            ));
        }
    }
    if let Some(why) = held_by_another(&load_repos(), &id) {
        return Err(why);
    }
    let store = skein_home()
        .join("repos")
        .join(&id)
        .join("store")
        .join(crate::kit::STORE_NAME);
    if let Some(why) = store_refusal(&store, &id) {
        return Err(why);
    }
    let master = master_path(&id);
    let guard = master
        .parent()
        .ok_or_else(|| format!("{} has no parent to lock", master.display()))?
        .join(".master.lock");
    let kept = crate::util::with_lock(&guard, || make_master_copy(&id, &master, start))?;
    let repo = Repo {
        id: id.clone(),
        store: store.to_string_lossy().into_owned(),
        machine_only: true,
        // The same starting state `add_repo_with_token` decides for a repo with a remote, and for
        // its reasons: no queue (there is no GitHub to poll), on the peer network, no telemetry.
        review_queue: false,
        peer_messaging: true,
        anthropic_telemetry: false,
        sync_connection: match load_connections().as_slice() {
            [only] => only.id.clone(),
            _ => String::new(),
        },
        ..Repo::default()
    };
    // Everything after the master copy is made undoes it on failure, when this add made it: a
    // master copy with no repo is what a later add of the same name would keep as its history.
    let undo = |why: String| -> String {
        if kept.is_none() {
            let _ = fs::remove_dir_all(&master);
            let _ = fs::remove_dir_all(mirror_path(&id));
        }
        why
    };
    // The mirror of it, which is what a box is cloned from and what skein reads: before the repo
    // is registered, as a remote's is, so a repo that looks added has boxes that can start.
    ensure_mirror(&repo).map_err(undo)?;
    ensure_kit().map_err(undo)?;
    ensure_store(&store).map_err(undo)?;
    let repo = update_repos(|repos| {
        // Again under the lock: another add may have taken the id while the copy was made.
        if let Some(why) = held_by_another(repos, &id) {
            return Err(why);
        }
        repos.push(repo.clone());
        repos.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(repo.clone())
    })
    .map_err(undo)?;
    Ok(MachineOnlyAdded { repo, kept })
}

/// Why a machine-only repo cannot take this id: some registered repo has it. Unlike a repo with a
/// remote, there is no "the same repository, added again" to allow: a machine-only repo that is
/// still registered is already here.
fn held_by_another(repos: &[Repo], id: &str) -> Option<String> {
    let held = repos.iter().find(|r| r.id == id)?;
    let what = match held.machine_only {
        true => "a repo that lives only on this machine".to_string(),
        false => repo_origin_url(held).unwrap_or_else(|| "a repo skein already has".to_string()),
    };
    Some(format!(
        "the name {id:?} is already {what}. Nothing was changed. Choose another name for the new \
         repo."
    ))
}

/// Make the master copy at `master`, with its lock held. `Some` when one already there was kept
/// instead.
///
/// What is already on disk is judged by its files and by the MIRROR's config, never by running
/// git in a master copy: a master copy on disk is one boxes have been able to write.
fn make_master_copy(id: &str, master: &Path, start: LocalStart) -> Result<Option<String>, String> {
    let mirror = mirror_path(id);
    let at = master.to_string_lossy();
    // A mirror at this id that does not mirror this master copy is a removed repo's, with a
    // remote: `ensure_mirror` would hand it to this repo's boxes as it is.
    if mirror_is_made(&mirror) {
        let of = remote_origin_url(&mirror.to_string_lossy()).unwrap_or_default();
        if of != at {
            return Err(format!(
                "{} still holds the mirror of a repo called {id} that was removed from skein{}. \
                 A repo that lives only on this machine would hand its history to its boxes. \
                 Nothing was changed.\n  Choose another name.",
                mirror.display(),
                match of.is_empty() {
                    true => String::new(),
                    false => format!(" ({of})"),
                }
            ));
        }
    }
    // The mirror of a master copy that is no longer there: the mirror is then the fullest copy
    // left, and a new, empty master copy under it would have its branches pruned at the next fetch.
    if mirror_is_made(&mirror) && !mirror_is_made(master) {
        return Err(format!(
            "a repo called {id} lived only on this machine before, and its master copy at {at} \
             is gone while its mirror at {} remains. Nothing was changed.\n  `git clone --bare \
             {} {at}` on the fleet puts the master copy back; then add {id} again, empty.",
            mirror.display(),
            mirror.display()
        ));
    }
    if mirror_is_made(master) {
        return match start {
            LocalStart::Empty => Ok(Some(format!(
                "{id} was here before: its master copy at {at} was kept when it was removed, and \
                 is used again as it is, with its history."
            ))),
            _ => Err(format!(
                "a repo called {id} lived only on this machine before, and its master copy is \
                 still at {at}. Adding {id} again from a folder or a copy would replace that \
                 history. Nothing was changed.\n  Add it empty to keep what is there, or choose \
                 another name."
            )),
        };
    }
    // Something at the path that is not a repository: not skein's to clear, since a master copy
    // is the only copy of whatever it held.
    if master.exists() {
        return Err(format!(
            "{at} exists and is not a git repository skein can use, and may be what is left of \
             a master copy. Nothing was changed.\n  Move it away, or choose another name."
        ));
    }
    let parent = master
        .parent()
        .ok_or_else(|| format!("{at} has no parent"))?;
    fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    // Made beside the path and renamed over it, so what is at the path is always whole.
    let making = parent.join(format!(".master-making-{}", std::process::id()));
    if making.exists() {
        fs::remove_dir_all(&making).map_err(|e| format!("clearing {}: {e}", making.display()))?;
    }
    let made = match start {
        LocalStart::Empty => start_empty(id, &making),
        LocalStart::Folder(folder) => start_from_folder(id, &making, folder),
        LocalStart::Copy(from) => start_as_copy(id, &making, from),
    }
    .and_then(|()| {
        // Packed once, before anything clones from it, as a mirror is (SKEIN-406). Best effort.
        let _ = git_do(&making, &["gc", "--quiet"], 300);
        fs::rename(&making, master).map_err(|e| format!("moving the master copy into place: {e}"))
    });
    if made.is_err() {
        let _ = fs::remove_dir_all(&making);
    }
    made.map(|()| None)
}

/// Run git in the git directory `at`, saying what failed in git's own words.
fn git_do(at: &Path, args: &[&str], seconds: u64) -> Result<(), String> {
    let mut command = Command::new("git");
    isolated(&mut command);
    command.arg("--git-dir").arg(at).args(args);
    let what = format!("git {}", args.first().copied().unwrap_or_default());
    let out = bounded_output(&mut command, &what, Duration::from_secs(seconds))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(format!(
            "{what}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// What git prints for `args` in the git directory `at`, trimmed, or `None` when it fails or
/// prints nothing.
fn git_out(at: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    isolated(&mut command);
    command.arg("--git-dir").arg(at).args(args);
    let out = bounded_output(&mut command, "git", Duration::from_secs(20)).ok()?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !said.is_empty()).then_some(said)
}

/// Git that reads no config but the repository's own and commits as skein: the commits made here
/// are skein's, and a filter, hook or signing key configured on the machine has no business
/// running over a folder somebody uploaded. Never a terminal.
fn isolated(command: &mut Command) {
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "skein")
        .env("GIT_AUTHOR_EMAIL", "skein@localhost")
        .env("GIT_COMMITTER_NAME", "skein")
        .env("GIT_COMMITTER_EMAIL", "skein@localhost")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
}

/// A bare repository at `at` whose `HEAD` names [`FIRST_BRANCH`], with nothing in it yet.
fn init_bare(at: &Path) -> Result<(), String> {
    let mut command = Command::new("git");
    isolated(&mut command);
    command
        .args([
            "init",
            "--quiet",
            "--bare",
            "--initial-branch",
            FIRST_BRANCH,
        ])
        .arg(at);
    let out = bounded_output(&mut command, "git init", Duration::from_secs(20))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(format!(
            "git init: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// [`LocalStart::Empty`]: one commit with no files, so a clone has a branch and
/// `fleet::base_branch` has a `HEAD` to read, as a repository made on GitHub by the add dialog has.
fn start_empty(id: &str, at: &Path) -> Result<(), String> {
    init_bare(at)?;
    let tree = git_out(at, &["hash-object", "-t", "tree", "-w", "/dev/null"])
        .ok_or("git could not write an empty tree")?;
    let commit = git_out(
        at,
        &[
            "commit-tree",
            &tree,
            "-m",
            &format!("Start {id}\n\nMade by skein. This repo lives only on this machine."),
        ],
    )
    .ok_or("git could not write the first commit")?;
    git_do(
        at,
        &["update-ref", &format!("refs/heads/{FIRST_BRANCH}"), &commit],
        10,
    )
}

/// [`LocalStart::Folder`]: every file in `folder` as the first commit, read through git with
/// `folder` as its work tree, so nothing is copied twice and `folder` is left as it was.
///
/// What a `.gitignore` in the folder ignores is left out, as it would be from a commit made there
/// by hand. A `.git` inside it is not read: the files are what is taken, not a history.
fn start_from_folder(id: &str, at: &Path, folder: &Path) -> Result<(), String> {
    if !folder.is_dir() || folder.is_symlink() {
        return Err(format!(
            "{} is not a folder skein holds, so there is nothing to start {id} from",
            folder.display()
        ));
    }
    init_bare(at)?;
    // An index of this import's own, inside the new repository, and gone when it is done.
    let index = at.join("skein-import.index");
    let over = |args: &[&str], seconds: u64| -> Result<std::process::Output, String> {
        let mut command = Command::new("git");
        isolated(&mut command);
        command
            .env("GIT_INDEX_FILE", &index)
            .arg("--git-dir")
            .arg(at)
            .arg("--work-tree")
            .arg(folder)
            // No hook of the new repository's templates runs, and the folder's files are stored
            // as they are: a line-ending rewrite here would change what was handed over.
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .current_dir(folder);
        bounded_output(&mut command, "git", Duration::from_secs(seconds))
    };
    let said = |out: &std::process::Output| String::from_utf8_lossy(&out.stderr).trim().to_string();
    let added = over(&["add", "--all", "."], 600)?;
    if !added.status.success() {
        return Err(format!("reading the folder's files: {}", said(&added)));
    }
    let listed = over(&["ls-files", "--cached"], 60)?;
    if !listed.status.success() || listed.stdout.iter().all(u8::is_ascii_whitespace) {
        return Err(format!(
            "the folder has no files to start {id} from (what its .gitignore ignores is left \
             out). Nothing was added.\n  Start it empty instead, or choose another folder."
        ));
    }
    let committed = over(
        &[
            "commit",
            "--quiet",
            "--no-verify",
            "-m",
            &format!(
                "Start {id} from a folder\n\nMade by skein. This repo lives only on this machine."
            ),
        ],
        600,
    )?;
    let _ = fs::remove_file(&index);
    match committed.status.success() {
        true => Ok(()),
        false => Err(format!(
            "committing the folder's files: {}",
            said(&committed)
        )),
    }
}

/// [`LocalStart::Copy`]: clone `from` once, then cut the copy loose from it.
///
/// The clone is the one a mirror is made with, authenticated the way a mirror's is
/// ([`fleet_git_at_add`]: whatever credential the fleet holds that can read `from`). What makes
/// it a master copy is what is taken away afterwards: its `origin`, so nothing fetches from or
/// pushes to the remote again, and every ref that is not a branch or a tag, which on GitHub is
/// each pull request's head (`refs/pull/*`) and is no part of a repo nobody opens one against.
fn start_as_copy(id: &str, at: &Path, from: &str) -> Result<(), String> {
    let from = from.trim();
    // Only for the credential and the ssh wiring, which are chosen by the remote: never stored.
    let asked = Repo {
        id: id.to_string(),
        source: from.to_string(),
        ..Repo::default()
    };
    let mut command = Command::new("git");
    let auth = fleet_git_at_add(&mut command, &asked, None);
    command.args(["clone", "--mirror", "--", from]).arg(at);
    let out = bounded_output(&mut command, "git clone --mirror", Duration::from_secs(300))?;
    if !out.status.success() {
        return Err(git_refusal(
            &format!("copying {from}"),
            &String::from_utf8_lossy(&out.stderr),
            &auth,
        ));
    }
    git_do(at, &["remote", "remove", "origin"], 20)?;
    for name in git_out(at, &["for-each-ref", "--format=%(refname)"])
        .unwrap_or_default()
        .lines()
        .filter(|r| !r.starts_with("refs/heads/") && !r.starts_with("refs/tags/"))
    {
        git_do(at, &["update-ref", "-d", name], 10)?;
    }
    // A remote with no commits copies to a repository with no branch, which no box can start on.
    if git_out(at, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_none() {
        return Err(format!(
            "{from} has no commits on its default branch to copy. Nothing was added.\n  Start \
             {id} empty instead."
        ));
    }
    Ok(())
}

/// Where the files of a folder being handed to skein are kept until the repo is added from them:
/// `~/.skein/repo-folders/<ticket>`, which is under neither directory a box is given. `ticket` is
/// a name the page made up for one upload.
pub fn folder_upload_dir(ticket: &str) -> Result<PathBuf, String> {
    match valid_name(ticket) {
        true => Ok(skein_home().join("repo-folders").join(ticket)),
        false => Err(format!("{ticket:?} is not a name an upload can go by")),
    }
}

/// Where one uploaded file of that folder goes, its directory made: `rel` is its path inside the
/// folder, as the browser gives it. Refused unless every part of it is a plain name: nothing
/// absolute, no `.` or `..`, and nothing under a `.git`, which is a history and not the folder's
/// files ([`LocalStart::Folder`] takes the files).
pub fn folder_upload_file(ticket: &str, rel: &str) -> Result<PathBuf, String> {
    let dir = folder_upload_dir(ticket)?;
    let parts: Vec<&str> = rel.split('/').collect();
    let plain = |p: &&str| {
        !p.is_empty() && *p != "." && *p != ".." && !p.contains(['\\', '\0']) && p.len() <= 255
    };
    if rel.len() > 4096 || !parts.iter().all(plain) {
        return Err(format!("{rel:?} is not a path inside the folder"));
    }
    if parts.iter().any(|p| p.eq_ignore_ascii_case(".git")) {
        return Err(format!(
            "{rel:?} is inside a .git directory: the folder's files are taken, not its history"
        ));
    }
    let at = parts.iter().fold(dir, |at, p| at.join(p));
    let parent = at.parent().ok_or("no directory to write into")?;
    fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    Ok(at)
}

/// Forget an uploaded folder: once its repo is added, or when the add is given up.
pub fn discard_folder_upload(ticket: &str) {
    if let Ok(dir) = folder_upload_dir(ticket) {
        let _ = fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repos::testkit::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// A home of this test's own, with no credential of the machine's reaching git.
    fn home() -> (crate::testutil::TempDir, crate::testutil::EnvPins) {
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        no_host_credential(&home, &mut env);
        (home, env)
    }

    /// What `git` says in the bare repository `at`.
    fn in_bare(at: &Path, args: &[&str]) -> String {
        let mut all = vec!["--git-dir", at.to_str().unwrap()];
        all.extend_from_slice(args);
        git(at, &all)
    }

    /// **A repo that lives only on this machine starts with one commit, is mirrored like a
    /// remote, and a box's push to its master copy reaches the mirror at the next fetch**
    /// (SKEIN-1660).
    ///
    /// What fails each, planted and watched: `start_empty` without its `update-ref` fails the
    /// add (the mirror clone finds no branch, "a box has no branch to start on" is never
    /// reached); `repo_origin_url` without its `machine_only` arm fails "a box of it pushes to
    /// its master copy"; `clone_mirror` cloning `repo.source` for it fails the add with "has
    /// nothing to mirror from".
    #[test]
    fn a_machine_only_repo_starts_with_a_commit_is_mirrored_and_takes_a_push() {
        let _g = env_lock();
        let (home, _env) = home();

        let added = add_machine_only_repo("notes", LocalStart::Empty).unwrap();
        let repo = added.repo;
        assert!(added.kept.is_none(), "nothing was there to keep");
        assert!(repo.machine_only && repo.source.is_empty(), "{repo:?}");
        assert_eq!(
            load_repos()
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["notes"]
        );
        let master = master_path("notes");
        let mirror = mirror_path("notes");
        assert_eq!(master, home.join("repos/notes/master"));
        assert_eq!(master_copy(&repo).unwrap(), master);
        assert_eq!(
            in_bare(&master, &["rev-parse", "--is-bare-repository"]),
            "true"
        );
        assert_eq!(
            in_bare(&master, &["rev-list", "--count", "refs/heads/main"]),
            "1",
            "a box has no branch to start on"
        );
        assert_eq!(
            in_bare(&master, &["symbolic-ref", "HEAD"]),
            "refs/heads/main"
        );
        assert_eq!(
            in_bare(&master, &["remote"]),
            "",
            "a master copy has no remote"
        );
        assert!(Path::new(&repo.store).is_dir(), "its store was not made");
        // The mirror is of the master copy, and is the one a box is cloned from.
        assert_eq!(
            remote_origin_url(&mirror.to_string_lossy()).as_deref(),
            Some(master.to_string_lossy().as_ref())
        );
        assert_eq!(in_bare(&mirror, &["rev-list", "--count", "main"]), "1");

        // A box, as `fleet::clone_script` leaves it: cloned from the mirror, `origin` re-pointed
        // at where the repo pushes.
        let upstream = repo_origin_url(&repo).expect("a machine-only repo pushes somewhere");
        assert_eq!(
            upstream,
            master.to_string_lossy(),
            "a box of it pushes to its master copy"
        );
        let tree = home.join("box-tree");
        git(
            &home,
            &[
                "clone",
                "-q",
                &mirror.to_string_lossy(),
                &tree.to_string_lossy(),
            ],
        );
        git(&tree, &["remote", "set-url", "origin", &upstream]);
        fs::write(tree.join("a.txt"), "one\n").unwrap();
        git(&tree, &["add", "-A"]);
        git(&tree, &["commit", "-q", "-m", "from a box"]);
        git(&tree, &["push", "-q", "origin", "main"]);
        assert_eq!(in_bare(&master, &["rev-list", "--count", "main"]), "2");
        assert_eq!(
            in_bare(&mirror, &["rev-list", "--count", "main"]),
            "1",
            "the mirror moved before anything fetched it"
        );
        fetch_mirror(&repo).expect("fetching the mirror from the master copy");
        assert_eq!(in_bare(&mirror, &["rev-list", "--count", "main"]), "2");
        assert_eq!(pull_repo("notes").unwrap(), "Mirror updated.");

        // Where it pushes is skein's record, whatever the master copy's config is made to say:
        // the repo's boxes can write that config. And it is no GitHub repository to anything.
        in_bare(
            &master,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/thing.git",
            ],
        );
        assert_eq!(repo_origin_url(&repo).as_deref(), Some(upstream.as_str()));
        assert_eq!(crate::gitgate::repo_slug(&repo), None);
        assert_eq!(remote_warning(&repo), None);
    }

    /// **A machine-only repo started from a folder has that folder's files as its first commit,
    /// and a folder with nothing to commit adds nothing.**
    ///
    /// What fails each, planted and watched: `start_from_folder` committing with `--allow-empty`
    /// in place of the `ls-files` refusal fails "an empty folder was added"; `make_master_copy`
    /// not removing what a failed start left fails "a failed start left a copy behind".
    #[test]
    fn a_machine_only_repo_from_a_folder_holds_its_files_and_an_empty_folder_is_refused() {
        let _g = env_lock();
        let (home, _env) = home();
        let folder = home.join("upload");
        fs::create_dir_all(folder.join("src")).unwrap();
        fs::write(folder.join("README.md"), "hello\n").unwrap();
        fs::write(folder.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(folder.join(".gitignore"), "secret.env\n").unwrap();
        fs::write(folder.join("secret.env"), "KEY=1\n").unwrap();
        // A `.git` that came along with the folder is not read as files or as a history.
        fs::create_dir_all(folder.join(".git")).unwrap();
        fs::write(folder.join(".git/config"), "[core]\n").unwrap();

        let repo = add_machine_only_repo("site", LocalStart::Folder(&folder))
            .unwrap()
            .repo;
        let master = master_path("site");
        let mut files: Vec<String> = in_bare(&master, &["ls-tree", "-r", "--name-only", "main"])
            .lines()
            .map(str::to_string)
            .collect();
        files.sort();
        assert_eq!(files, [".gitignore", "README.md", "src/main.rs"]);
        assert_eq!(in_bare(&master, &["rev-list", "--count", "main"]), "1");
        assert!(repo.machine_only);
        assert!(
            folder.join("secret.env").is_file() && !folder.join(".git/index").exists(),
            "the folder was written to"
        );
        assert!(!master.join("skein-import.index").exists());

        let empty = home.join("nothing");
        fs::create_dir_all(&empty).unwrap();
        let why = add_machine_only_repo("blank", LocalStart::Folder(&empty))
            .expect_err("an empty folder was added");
        assert!(why.contains("no files to start blank from"), "{why}");
        assert!(
            !load_repos().iter().any(|r| r.id == "blank"),
            "a refused add was registered"
        );
        let left: Vec<String> = fs::read_dir(home.join("repos/blank"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| !n.ends_with(".lock"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            left.is_empty(),
            "a failed start left a copy behind: {left:?}"
        );
    }

    /// **A one-time copy has the remote's branches and tags, and nothing that leads back to it.**
    ///
    /// The remote is a directory here, reached through a URL git rewrites to it, so nothing
    /// leaves the machine. What fails each, planted and watched: `start_as_copy` without `remote
    /// remove` fails "the copy still fetches from where it was copied"; without the ref sweep
    /// fails "a ref that is neither a branch nor a tag came along".
    #[test]
    fn a_one_time_copy_keeps_branches_and_tags_and_no_way_back_to_the_remote() {
        let _g = env_lock();
        let (home, mut env) = home();
        let upstream = home.join("upstream");
        origin_repo(&upstream);
        git(&upstream, &["branch", "feature"]);
        git(&upstream, &["tag", "v1"]);
        git(&upstream, &["update-ref", "refs/pull/7/head", "HEAD"]);
        let config = home.join("gitconfig");
        fs::write(
            &config,
            format!(
                "[url \"{}/\"]\n\tinsteadOf = https://git.example.test/\n",
                home.display()
            ),
        )
        .unwrap();
        env.set("GIT_CONFIG_GLOBAL", &config)
            .set("GIT_CONFIG_NOSYSTEM", "1");

        let why = add_machine_only_repo("copy", LocalStart::Copy(&upstream.to_string_lossy()))
            .expect_err("a path was copied from");
        assert!(why.contains("is not a git URL"), "{why}");

        let repo = add_machine_only_repo(
            "copy",
            LocalStart::Copy("https://git.example.test/upstream"),
        )
        .unwrap()
        .repo;
        let master = master_path("copy");
        let mut refs: Vec<String> = in_bare(&master, &["for-each-ref", "--format=%(refname)"])
            .lines()
            .map(str::to_string)
            .collect();
        refs.sort();
        assert_eq!(
            refs,
            ["refs/heads/feature", "refs/heads/master", "refs/tags/v1"],
            "a ref that is neither a branch nor a tag came along"
        );
        assert_eq!(
            in_bare(&master, &["remote"]),
            "",
            "the copy still fetches from where it was copied"
        );
        assert!(repo.source.is_empty() && repo.machine_only, "{repo:?}");
        assert_eq!(
            in_bare(&mirror_path("copy"), &["rev-parse", "feature"]),
            in_bare(&master, &["rev-parse", "feature"]),
            "the mirror a box is cloned from lacks a branch of the copy"
        );
        assert_eq!(
            in_bare(&master, &["symbolic-ref", "HEAD"]),
            "refs/heads/master"
        );
    }

    /// **A name is never taken from another repo, and a master copy kept from a removed repo is
    /// used again only when nothing would replace it.**
    ///
    /// What fails each, planted and watched: `add_machine_only_repo` without `held_by_another`
    /// fails "a registered repo's name was taken"; `id_collision` without its `machine_only` arm
    /// fails "a remote was added over a machine-only repo"; `make_master_copy` without its look
    /// at the mirror's origin fails "a removed repo's mirror became this repo's history";
    /// `clone_mirror` without its `master_copy` check fails "a lost master copy" (git's words
    /// about a path come back in place of skein's).
    #[test]
    fn a_name_is_never_taken_and_a_kept_master_copy_is_used_again_only_as_it_is() {
        let _g = env_lock();
        let (home, _env) = home();
        add_machine_only_repo("notes", LocalStart::Empty).unwrap();
        let master = master_path("notes");
        let first = in_bare(&master, &["rev-parse", "main"]);

        let why = add_machine_only_repo("notes", LocalStart::Empty)
            .expect_err("a registered repo's name was taken");
        assert!(
            why.contains("already a repo that lives only on this machine"),
            "{why}"
        );
        let why = add_repo("https://github.com/acme/notes.git", Some("notes"), None)
            .expect_err("a remote was added over a machine-only repo");
        assert!(why.contains("lives only on this machine"), "{why}");
        assert_eq!(in_bare(&master, &["rev-parse", "main"]), first);
        assert!(load_repos()[0].machine_only);

        // Removed, its files stay; added again empty, it is the same repo with its history.
        remove_repo("notes").unwrap();
        let folder = home.join("upload");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("x"), "x\n").unwrap();
        let why = add_machine_only_repo("notes", LocalStart::Folder(&folder))
            .expect_err("a kept master copy was replaced");
        assert!(why.contains("would replace that history"), "{why}");
        let again = add_machine_only_repo("notes", LocalStart::Empty).unwrap();
        assert!(again.kept.is_some_and(|k| k.contains("was kept")));
        assert_eq!(in_bare(&master, &["rev-parse", "main"]), first);

        // The mirror of a repo with a remote, left by its removal, is nobody's master copy.
        let upstream = home.join("upstream");
        origin_repo(&upstream);
        registered("web", &upstream);
        remove_repo("web").unwrap();
        let why = add_machine_only_repo("web", LocalStart::Empty)
            .expect_err("a removed repo's mirror became this repo's history");
        assert!(why.contains("still holds the mirror"), "{why}");
        assert!(!load_repos().iter().any(|r| r.id == "web"));

        assert!(
            !master_path("web").exists(),
            "a refused add left a master copy"
        );

        // A mirror that is gone is made again from the master copy. A master copy that is gone
        // is said, in skein's words: nothing could remake it.
        let repo = load_repos().into_iter().find(|r| r.id == "notes").unwrap();
        fs::remove_dir_all(mirror_path("notes")).unwrap();
        ensure_mirror(&repo).expect("a lost mirror is remade from the master copy");
        assert_eq!(
            in_bare(&mirror_path("notes"), &["rev-parse", "main"]),
            first
        );
        fs::remove_dir_all(mirror_path("notes")).unwrap();
        fs::remove_dir_all(&master).unwrap();
        for why in [
            ensure_mirror(&repo).expect_err("a lost master copy was remade empty"),
            fetch_mirror(&repo).expect_err("a lost master copy was fetched from"),
        ] {
            assert!(
                why.contains("its master copy") && why.contains("is gone"),
                "a lost master copy: {why}"
            );
        }
        assert!(!master.exists());
    }

    /// **A box of a machine-only repo is given no GitHub token of any kind, and is scoped even
    /// when skein has nothing to issue**, so the account-wide token is taken from it too.
    ///
    /// The other box here is the control: a box of a repo on GitHub, in the same fleet with the
    /// same credentials stored, gets its write token and the read token. What fails each, planted
    /// and watched: `refresh_tokens` without its `box_lives_only_here` arm fails "a machine-only
    /// repo's box holds a GitHub token" (the read token is placed); `box_is_scoped` without its
    /// arm fails "left with the account-wide token".
    #[test]
    fn a_machine_only_repos_box_gets_no_github_token_and_is_always_scoped() {
        let _g = env_lock();
        let (_home, mut env) = home();
        // Nothing listens at either: GitHub is not asked, and the audit line a token change
        // writes goes to no warden.
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        env.set("SKEIN_WARDEN", "127.0.0.1:1");
        add_machine_only_repo("notes", LocalStart::Empty).unwrap();
        update_repos(|repos| {
            repos.push(
                serde_json::from_value(serde_json::json!({
                    "id": "other", "source": "https://github.com/acme/other.git", "store": "",
                }))
                .unwrap(),
            );
            Ok(())
        })
        .unwrap();
        assert!(
            crate::gitgate::box_is_scoped("notes-main"),
            "with nothing to issue, a machine-only repo's box was left with the account-wide token"
        );
        assert!(
            !crate::gitgate::box_is_scoped("other-main"),
            "the control is scoped with nothing to issue, so the line above shows nothing"
        );

        crate::gitgate::store_repo_token("acme/other", "skein-test-pat").unwrap();
        crate::gitgate::set_read_pat("skein-test-read").unwrap();
        let held = |name: &str| -> Vec<String> {
            let dir = Path::new(&crate::gitgate::token_file(name, "acme/other"))
                .parent()
                .unwrap()
                .to_path_buf();
            let mut found = Vec::new();
            for sub in [dir.clone(), dir.join("read")] {
                for entry in fs::read_dir(&sub).into_iter().flatten().flatten() {
                    if entry.path().is_file() {
                        found.push(entry.file_name().to_string_lossy().into_owned());
                    }
                }
            }
            found.sort();
            found
        };
        crate::gitgate::refresh_tokens("other-main");
        assert_eq!(
            held("other-main"),
            ["_any", "acme%2Fother"],
            "the control box was given no tokens, so an empty directory below shows nothing"
        );
        // One left from before, as a repo's box would hold had it been on GitHub once.
        let stale = crate::gitgate::token_file("notes-main", "acme/other");
        fs::create_dir_all(Path::new(&stale).parent().unwrap()).unwrap();
        fs::write(&stale, "left-over").unwrap();
        crate::gitgate::refresh_tokens("notes-main");
        assert_eq!(
            held("notes-main"),
            Vec::<String>::new(),
            "a machine-only repo's box holds a GitHub token"
        );
        assert!(crate::gitgate::identity_questions().is_empty());
    }

    /// **An uploaded file lands inside its own upload's folder or is refused.**
    ///
    /// What fails each, planted and watched: `folder_upload_file` without the plain-name check
    /// fails "a path climbed out of the upload"; without the `.git` arm, "a history was taken".
    #[test]
    fn an_uploaded_file_lands_inside_its_upload_or_is_refused() {
        let _g = env_lock();
        let (home, _env) = home();
        let at = folder_upload_file("t1", "src/deep/main.rs").unwrap();
        assert_eq!(at, home.join("repo-folders/t1/src/deep/main.rs"));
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
        for history in [".git/config", "sub/.git/HEAD", ".GIT/config"] {
            assert!(
                folder_upload_file("t1", history).is_err(),
                "a history was taken: {history:?}"
            );
        }
        assert!(folder_upload_file("../t1", "a").is_err());
        assert!(folder_upload_dir("").is_err());
        discard_folder_upload("t1");
        assert!(!home.join("repo-folders/t1").exists());
    }
}

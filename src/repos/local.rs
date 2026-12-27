//! A repo that lives only on this machine: making its master copy, empty, from a folder skein
//! was handed, or as a one-time copy of a remote, and finding that copy again. The folder upload
//! it may start from is `staging.rs`.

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
    /// no `origin`, so nothing fetches from the remote again and no box pushes to it. Where it
    /// came from is kept only as a record, [`Repo::copied_from`].
    Copy(&'a str),
}

/// What [`add_machine_only_repo`] did: the repo it registered, and whether its master copy was
/// one already on disk, kept from a repo of this name removed earlier.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
/// (`docs/decisions/a-box-is-covered-not-enumerated.md`: "a box that could write that mirror's `config` would still get
/// execution as the host user"). So skein never runs git in it once it is made: it is fetched
/// from, over git's own transport, into the mirror, and the mirror is what skein reads. The half of
/// that transport which runs in the master copy has nothing else in reach (`boxgit::far_side`), so
/// what the mirror gets is the master copy's own.
pub fn master_path(id: &str) -> PathBuf {
    crate::state::home::repo_master(&skein_home(), id)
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

/// **Refuse a forced push and a branch deletion into the master copy at `at`** (SKEIN-1674):
/// `receive.denyNonFastForwards` and `receive.denyDeletes`, set in its own `config`. Written when
/// the master copy is made and again at every start of one of its boxes, so a master copy made
/// before this existed is guarded from its next box start, and the file the launcher binds
/// read-only over the box's read-write bind (`SKEIN_BOX_MASTER` in `box-session.sh`) is one skein
/// has just written, under a name no other link shares: `git config` writes a lock file and
/// renames it over `config`.
///
/// Why a box cannot undo it from inside. A push to a path is received by `git receive-pack` run
/// in the box, as the box, so it reads this file as the repository's own config, which outranks
/// the box's `~/.gitconfig`; the `-c` and `GIT_CONFIG_*` of the push itself are not passed to a
/// local receive-pack. And the box cannot change this file: inside its namespace it is a
/// read-only bind, so writing it is `EROFS`, and renaming over it or removing it is `EBUSY`,
/// because it is a mount point; bwrap leaves the box no capability to unmount it.
///
/// What it does not stop, said plainly: the rest of the master copy is still the box's to
/// write, so a box that sets out to (`--receive-pack` naming its own command, or writing
/// `refs/` and `packed-refs` by hand) can still rewrite or delete a branch. This refuses the
/// forced push an agent makes by mistake, not one made on purpose; that needs the push received
/// outside the box. It covers every branch, not only the default one: config cannot name a
/// branch, and a box that rebased its own branch pushes it under a new name.
///
/// Run as a file edit and never as git in the repository (the reason is on [`master_path`]): `git
/// config --file` reads and writes that one file, from `/`, with no repository found around it.
/// Refused when `config` is not a plain file, which only a box from before this could have made
/// it: the box start stops there, with the reason, rather than start a box on an unguarded copy.
/// The launcher makes the same check and binds no master copy whose `config` is not a plain file.
pub fn guard_master_copy(at: &Path) -> Result<(), String> {
    let config = at.join("config");
    match fs::symlink_metadata(&config) {
        Ok(m) if m.file_type().is_file() => {}
        _ => {
            return Err(format!(
                "{} is not a plain file, so skein cannot refuse a forced push into this master \
                 copy, and no box of it starts. Nothing was changed.\n  On the fleet, look at \
                 what is there and put the repository's config back as a file.",
                config.display()
            ))
        }
    }
    for key in ["receive.denyNonFastForwards", "receive.denyDeletes"] {
        let mut command = Command::new("git");
        isolated(&mut command);
        command
            .current_dir("/")
            .env("GIT_CEILING_DIRECTORIES", "/")
            .arg("config")
            .arg("--file")
            .arg(&config)
            .args([key, "true"]);
        let out = bounded_output(&mut command, "git config", Duration::from_secs(20))?;
        if !out.status.success() {
            return Err(format!(
                "setting {key} in {config}: {git}. skein will not leave a master copy that takes \
                 a forced push, so it stopped here and nothing was started or added.\n  `git \
                 config --file {config} {key} true` on the fleet is what failed; once it \
                 succeeds, do again what this refused.",
                config = config.display(),
                git = String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }
    Ok(())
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
/// [`master_path`], mirror that as any repo's remote is mirrored, provision its store,
/// and record it with [`Repo::machine_only`] set and no `source`.
///
/// **No checkout on the person's disk is the repo's upstream**: one would be read at every box start
/// and is not reachable from inside the fleet sandbox. Here nothing outside skein's own home is read after the add returns, and at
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
    add_machine_only_repo_with(id, start, &[])
}

/// [`add_machine_only_repo`], with `git_env` added to the environment of the clone a
/// [`LocalStart::Copy`] makes. Production passes nothing. A test passes the git config it owns
/// there, on the one `git` it means, rather than setting it for the whole process, where every
/// other test's `git` would read it too (SKEIN-1865).
fn add_machine_only_repo_with(
    id: &str,
    start: LocalStart,
    git_env: &[(&str, &Path)],
) -> Result<MachineOnlyAdded, String> {
    // Before the master copy is made, and again under the lock, as `add_repo_with_token` does.
    if let Some(why) = crate::config::holds_refusal() {
        return Err(why);
    }
    let id = id.trim().to_string();
    if !valid_name(&id) {
        return Err(repo_id_refusal(&id));
    }
    if let LocalStart::Copy(from) = start {
        match registrable_source(from) {
            Ok(()) => {}
            Err(Unregistrable::Ssh(why)) => return Err(why),
            Err(Unregistrable::NotARemote) => {
                return Err(format!(
                    "{from} is not a git URL, and a one-time copy is cloned from one: give the \
                     repo's https:// address. To start from files on your machine, choose the \
                     folder instead."
                ))
            }
        }
    }
    if let Some(why) = held_by_another(&load_repos(), &id) {
        return Err(why);
    }
    let store = crate::state::home::repo_store(&skein_home(), &id).join(crate::kit::STORE_NAME);
    if let Some(why) = store_refusal(&store, &id) {
        return Err(why);
    }
    let master = master_path(&id);
    let guard = crate::state::locks::repo_master(&skein_home(), &id);
    let kept =
        crate::state::locks::hold(&guard, || make_master_copy(&id, &master, start, git_env))?;
    let repo = Repo {
        id: id.clone(),
        store: store.to_string_lossy().into_owned(),
        machine_only: true,
        // Recorded only when this add made the master copy: one kept from before was not copied
        // by this add, and an add over it refuses any start but empty.
        copied_from: match (start, &kept) {
            (LocalStart::Copy(from), None) => url_without_userinfo(from.trim()),
            _ => String::new(),
        },
        // The same starting state `add_repo_with_token` decides for a repo with a remote.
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
    ensure_store(&store).map_err(undo)?;
    let repo = update_repos(|repos| {
        if let Some(why) = crate::config::holds_refusal() {
            return Err(why);
        }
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

/// `url` with any `user:password@` before its host left out, for [`Repo::copied_from`]: a URL a
/// person pasted may carry a token, and the record is shown on every page that shows the repo.
/// The scp form (`git@github.com:o/n`) has a user and no secret, and is kept as given.
pub fn url_without_userinfo(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let end = rest.find('/').unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_string(),
    }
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
fn make_master_copy(
    id: &str,
    master: &Path,
    start: LocalStart,
    git_env: &[(&str, &Path)],
) -> Result<Option<String>, String> {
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
                "{id} was here before: its master copy at {at}, kept from a repo that was removed \
                 or from adding one that was cut off, is used again as it is, with its history."
            ))),
            _ => Err(format!(
                "a master copy called {id} is at {at} already: a repo of that name was removed, or \
                 adding one was cut off. Adding {id} from a folder or a copy would replace that \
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
    clear_part_made(parent)?;
    let making = parent.join(format!("{MAKING}{}", std::process::id()));
    let made = match start {
        LocalStart::Empty => start_empty(id, &making),
        LocalStart::Folder(folder) => start_from_folder(id, &making, folder),
        LocalStart::Copy(from) => start_as_copy(id, &making, from, git_env),
    }
    .and_then(|()| {
        // Packed once, before anything clones from it, as a mirror is (SKEIN-406). Best effort.
        let _ = git_do(&making, &["gc", "--quiet"], 300);
        guard_master_copy(&making)?;
        fs::rename(&making, master).map_err(|e| format!("moving the master copy into place: {e}"))
    });
    if made.is_err() {
        let _ = fs::remove_dir_all(&making);
    }
    made.map(|()| None)
}

/// What a master copy is called, with a process id after it, while it is being made.
const MAKING: &str = ".master-making-";

/// Remove from the repo's directory `at` each master copy whose making was cut off. The caller holds
/// the lock a master copy is made under, so none is being made.
fn clear_part_made(at: &Path) -> Result<(), String> {
    for entry in fs::read_dir(at).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(MAKING) {
            let making = entry.path();
            fs::remove_dir_all(&making)
                .map_err(|e| format!("clearing {}: {e}", making.display()))?;
        }
    }
    Ok(())
}

/// Remove what adding a repo that lives only on this machine left when it was cut off part way
/// (SKEIN-2142), registered since or not. One being made now, whose lock is held, is left. Answers
/// what could not be removed.
pub fn sweep_part_made() -> Vec<String> {
    let mut said = Vec::new();
    for entry in fs::read_dir(crate::state::home::repos_dir(&skein_home()))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Some(id) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let part_made = fs::read_dir(entry.path())
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(MAKING));
        if !part_made || !valid_name(&id) {
            continue;
        }
        let guard = crate::state::locks::repo_master(&skein_home(), &id);
        let cleared = crate::state::locks::take_within(&guard, Duration::ZERO)
            .and_then(|held| held.map_or(Ok(()), |_held| clear_part_made(&entry.path())));
        said.extend(cleared.err());
    }
    said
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
            "{} is not a folder skein holds, so there is nothing to start {id} from. Nothing \
             was added.\n  Choose the folder again in the add dialog, which sends its files to \
             skein, then add {id}.",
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
                // The modes are the ones skein gave the files as they arrived
                // (`FolderUpload::finish`), whatever this disk let `git init` conclude.
                "-c",
                "core.fileMode=true",
            ])
            .args(args)
            .current_dir(folder);
        bounded_output(&mut command, "git", Duration::from_secs(seconds))
    };
    let said = |out: &std::process::Output| String::from_utf8_lossy(&out.stderr).trim().to_string();
    let added = over(&["add", "--all", "."], 600)?;
    if !added.status.success() {
        return Err(format!(
            "reading the folder's files: {}. Nothing was added.\n  git names the file it could \
             not take: choose the folder again without it, or start {id} empty.",
            said(&added)
        ));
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
            "committing the folder's files: {}. Nothing was added.\n  git's words say what \
             stopped it; once that is put right, add {id} again, or start it empty.",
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
fn start_as_copy(id: &str, at: &Path, from: &str, git_env: &[(&str, &Path)]) -> Result<(), String> {
    let from = from.trim();
    // Only for the credential, which is chosen by the remote: never stored.
    let asked = Repo {
        id: id.to_string(),
        source: from.to_string(),
        ..Repo::default()
    };
    let mut command = Command::new("git");
    let auth = fleet_git_at_add(&mut command, &asked, None);
    command.envs(git_env.iter().copied());
    command
        .args(["clone", "--mirror", "--progress", "--", from])
        .arg(at);
    let out = transfer(&mut command, "git clone --mirror")?;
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

    /// **A master copy whose making was cut off is removed at the next start, and by the next add of
    /// that name; one being made now is left, and so is a whole one** (SKEIN-2142). What would make
    /// it fail: only this process's own leftover cleared (another's stays for ever), or the sweep
    /// not asking for the lock (an add in another process loses what it is making).
    #[test]
    fn what_a_cut_off_add_left_is_removed_and_one_under_way_is_not() {
        let _g = env_lock();
        let (home, _env) = home();
        let at = |id: &str| crate::state::home::repo(&home, id).join(".master-making-4194999");
        for id in ["cut", "busy", "notes"] {
            fs::create_dir_all(at(id).join("objects")).unwrap();
        }
        let whole = crate::state::home::repo_master(&home, "cut");
        fs::create_dir_all(&whole).unwrap();
        let busy = crate::state::locks::repo_master(&home, "busy");
        let held = crate::state::locks::take(&busy).unwrap();
        let notes = crate::state::locks::take(&crate::state::locks::repo_master(&home, "notes"));
        assert_eq!(sweep_part_made(), Vec::<String>::new());
        assert!(!at("cut").exists(), "left at the start");
        assert!(whole.is_dir() && at("busy").is_dir(), "more than that went");
        drop((held, notes));
        add_machine_only_repo("notes", LocalStart::Empty).unwrap();
        assert!(!at("notes").exists(), "left by the next add");
    }

    /// **The clean-up never takes a master copy, nor one another process is making** (SKEIN-2142). A
    /// master copy is the only copy of what it holds: a registered repo's, and one a removed repo
    /// left, are the same after it, history and all, whether it runs at the start or in an add. The
    /// server's start and `skein add` are two processes, so the lock is held here by another one.
    ///
    /// What would make it fail: the sweep matching more than a part-made copy's name (the history
    /// goes), or asking for the lock only of its own process (what the other is making goes).
    #[test]
    fn the_clean_up_takes_no_master_copy_and_nothing_another_process_is_making() {
        let _g = env_lock();
        let (home, _env) = home();
        let part_made = |id: &str| {
            let at = crate::state::home::repo(&home, id).join(".master-making-4194999");
            fs::create_dir_all(at.join("objects")).unwrap();
            at
        };
        let head = |id: &str| in_bare(&master_path(id), &["rev-parse", "main"]);
        add_machine_only_repo("kept", LocalStart::Empty).unwrap();
        add_machine_only_repo("gone", LocalStart::Empty).unwrap();
        remove_repo("gone").unwrap();
        let before = [head("kept"), head("gone")];
        let left = [part_made("kept"), part_made("gone")];
        assert_eq!(sweep_part_made(), Vec::<String>::new());
        assert!(left.iter().all(|at| !at.exists()), "left at the start");
        assert_eq!([head("kept"), head("gone")], before);
        add_machine_only_repo("gone", LocalStart::Empty).unwrap();
        assert_eq!([head("kept"), head("gone")], before);

        let making = part_made("busy");
        let lock = crate::state::home::repo(&home, "busy").join(".master.lock");
        let mut other = Command::new("flock")
            .arg(&lock)
            .args(["sh", "-c", "echo held; read _"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("flock");
        let mut said = [0u8; 4];
        std::io::Read::read_exact(other.stdout.as_mut().unwrap(), &mut said).unwrap();
        let swept = sweep_part_made();
        let there = making.join("objects").is_dir();
        drop(other.stdin.take());
        other.wait().unwrap();
        assert_eq!((swept, there), (Vec::new(), true), "another's was taken");
        assert_eq!(sweep_part_made(), Vec::<String>::new());
        assert!(!making.exists(), "left once nobody is making it");
    }

    /// **A machine-only repo refused at its master copy says what to do next, in full**
    /// (SKEIN-752): a folder that is not there names the add dialog that sends one, a folder git
    /// cannot read names the file-or-empty choice, and a guard git cannot write names the command
    /// that failed. What would make it fail: any of the three going back to the bare cause ("is
    /// not a folder skein holds, so there is nothing to start {id} from", "reading the folder's
    /// files: {git}", "setting {key} in {config}: {git}"), or the refused add leaving a repo.
    #[test]
    fn a_master_copy_refused_says_what_to_do_next() {
        let _g = env_lock();
        let (home, mut env) = home();
        let gone = home.join("nowhere");
        assert_eq!(
            add_machine_only_repo("notes", LocalStart::Folder(&gone)).unwrap_err(),
            format!(
                "{} is not a folder skein holds, so there is nothing to start notes from. \
                 Nothing was added.\n  Choose the folder again in the add dialog, which sends \
                 its files to skein, then add notes.",
                gone.display()
            )
        );
        // A file git cannot open: its `git add` names it.
        let folder = home.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let locked = folder.join("secret.txt");
        std::fs::write(&locked, "x").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let why = add_machine_only_repo("notes", LocalStart::Folder(&folder)).unwrap_err();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            why.starts_with("reading the folder's files: ")
                && why.contains("secret.txt")
                && why.ends_with(
                    ". Nothing was added.\n  git names the file it could not take: choose the \
                     folder again without it, or start notes empty."
                ),
            "{why}"
        );
        assert!(load_repos().is_empty(), "a refused add left a repo");
        assert!(
            !master_path("notes").exists(),
            "a refused add left a master copy"
        );
        // A master copy whose config git cannot parse, so it cannot be guarded.
        let master = home.join("master");
        std::fs::create_dir_all(&master).unwrap();
        let config = master.join("config");
        std::fs::write(&config, "[core\n").unwrap();
        let why = guard_master_copy(&master).unwrap_err();
        let lead = format!(
            "setting receive.denyNonFastForwards in {}: ",
            config.display()
        );
        let tail = format!(
            ". skein will not leave a master copy that takes a forced push, so it stopped here \
             and nothing was started or added.\n  `git config --file {} \
             receive.denyNonFastForwards true` on the fleet is what failed; once it succeeds, do \
             again what this refused.",
            config.display()
        );
        assert!(
            why.starts_with(&lead) && why.ends_with(&tail) && why.len() > lead.len() + tail.len(),
            "{why}"
        );
        // A folder git reads but will not commit: a `git` ahead on `$PATH` that refuses `commit`
        // and hands every other command to the real one, the stand-in `no_host_credential` uses.
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap().trim().to_string();
        assert!(real.starts_with('/'), "no git on $PATH: {real:?}");
        let bin = home.join("no-commit");
        std::fs::create_dir_all(&bin).unwrap();
        crate::testutil::write_executable(bin.join("git"), format!(
                "#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = commit ] && {{ echo 'fatal: the stand-in \
                 refuses commits' >&2; exit 128; }}; done\nexec {real} \"$@\"\n"
            ));
        env.set(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        );
        let readable = home.join("readable");
        std::fs::create_dir_all(&readable).unwrap();
        std::fs::write(readable.join("notes.txt"), "x").unwrap();
        assert_eq!(
            add_machine_only_repo("notes", LocalStart::Folder(&readable)).unwrap_err(),
            "committing the folder's files: fatal: the stand-in refuses commits. Nothing was \
             added.\n  git's words say what stopped it; once that is put right, add notes again, \
             or start it empty."
        );
        assert!(load_repos().is_empty(), "a refused commit left a repo");
        assert!(
            !master_path("notes").exists(),
            "a refused commit left a master copy"
        );
    }

    /// **On a machine set to hold no repos every way of adding one is refused with the switch's
    /// sentence and leaves nothing behind; and the switch cannot be turned off while the machine
    /// holds a repo, the refusal naming it** (SKEIN-1739).
    ///
    /// What would make it fail: `add_repo_with_token` not asking `config::holds_refusal` before
    /// it clones, `add_machine_only_repo` asking it nowhere, or `begin_folder_upload` not asking
    /// it ("<path> was not refused"); `unless_holding` running its write with a repo held
    /// ("turned off over notes"), or not running it with none ("never written"). The machine-only
    /// add's early ask alone is not proved here: without it the ask under the lock still refuses,
    /// and the add's undo removes the master copy it made.
    #[test]
    fn holds_off_refuses_every_add_and_cannot_be_turned_off_over_a_repo() {
        let _g = env_lock();
        let (home, _env) = home();
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"holds_repos":false}"#,
        )
        .unwrap();
        let said = crate::config::holds_refusal().expect("the switch is off");
        assert!(
            said.ends_with(
                "is set to hold no repos; turn on Holds repos and boxes in its Fleet page"
            ),
            "{said}"
        );
        let refused: [(&str, Result<(), String>); 3] = [
            (
                "skein add",
                add_repo("https://github.com/o/n.git", None).map(|_| ()),
            ),
            (
                "add --local",
                add_machine_only_repo("notes", LocalStart::Empty).map(|_| ()),
            ),
            (
                "the folder upload",
                begin_folder_upload("t-1", "a.txt").map(|_| ()),
            ),
        ];
        for (path, got) in refused {
            assert_eq!(
                got.err().as_deref(),
                Some(said.as_str()),
                "{path} was not refused"
            );
        }
        assert!(load_repos().is_empty());
        assert!(
            !master_path("notes").exists(),
            "the refused add left a master copy"
        );

        // On again, a repo is added; turning it off over that repo is refused and names it.
        std::fs::write(crate::state::home::config(&home), r#"{"holds_repos":true}"#).unwrap();
        add_machine_only_repo("notes", LocalStart::Empty).expect("added with Holds on");
        let off = || {
            crate::config::update_config(|c| {
                c.holds_repos = false;
                Ok(())
            })
        };
        match unless_holding(off) {
            Err(still) => {
                assert_eq!(still.repos, vec!["notes".to_string()]);
                assert!(
                    still
                        .said
                        .contains("holds notes, so it cannot be set to hold no repos"),
                    "{}",
                    still.said
                );
                assert!(
                    still
                        .said
                        .contains("Move it to another machine or remove it"),
                    "{}",
                    still.said
                );
            }
            Ok(_) => panic!("turned off over notes"),
        }
        assert!(
            crate::config::load_config().holds_repos,
            "turned off over notes"
        );

        // With none held, the write runs, under the lock.
        update_repos(|repos| {
            repos.clear();
            Ok(())
        })
        .unwrap();
        unless_holding(off)
            .expect("refused with no repo")
            .expect("written");
        assert!(!crate::config::load_config().holds_repos, "never written");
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
    /// Planted and watched to fail it: `repo_origin_url` without its `machine_only` arm ("a
    /// machine-only repo pushes somewhere").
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
        assert_eq!(master, crate::state::home::repo_master(&home, "notes"));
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
    }

    /// **A machine-only repo started from a folder has that folder's files as its first commit,
    /// and a folder with nothing to commit adds nothing.**
    ///
    /// No line of this one was broken to watch it fail: it has passed and nothing more.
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
        let left: Vec<String> = fs::read_dir(crate::state::home::repo(&home, "blank"))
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

    /// **A one-time copy has the remote's branches and tags, and nothing that leads back to it**
    /// but the record of where it came from (`Repo::copied_from`, SKEIN-1674).
    ///
    /// The remote is a directory here, reached through a URL git rewrites to it, so nothing
    /// leaves the machine. Planted and watched to fail it: `start_as_copy` without its `remote
    /// remove`, and `add_machine_only_repo` recording no `copied_from`. The ref sweep was not
    /// broken.
    #[test]
    fn a_one_time_copy_keeps_branches_and_tags_and_no_way_back_to_the_remote() {
        let _g = env_lock();
        let (home, _env) = home();
        let upstream = home.join("upstream");
        origin_repo(&upstream);
        git(&upstream, &["branch", "feature"]);
        git(&upstream, &["tag", "v1"]);
        git(&upstream, &["update-ref", "refs/pull/7/head", "HEAD"]);
        let config = crate::state::home::gitconfig(&home);
        fs::write(
            &config,
            format!(
                "[url \"{}/\"]\n\tinsteadOf = https://git.example.test/\n",
                home.display()
            ),
        )
        .unwrap();
        // Handed to the clone, never set for the process, where every other test's `git` would
        // read this `insteadOf` too (SKEIN-1865).
        let git_env: &[(&str, &Path)] = &[
            ("GIT_CONFIG_GLOBAL", &config),
            ("GIT_CONFIG_SYSTEM", Path::new("/dev/null")),
        ];

        let why = add_machine_only_repo("copy", LocalStart::Copy(&upstream.to_string_lossy()))
            .expect_err("a path was copied from");
        assert!(why.contains("is not a git URL"), "{why}");
        // And an SSH address in the one sentence every add path gives it (SKEIN-1671).
        let why = add_machine_only_repo("copy", LocalStart::Copy("git@github.com:acme/web.git"))
            .expect_err("skein speaks only HTTPS to git hosts");
        assert!(
            why.contains("Use https://github.com/acme/web.git instead"),
            "{why}"
        );

        let repo = add_machine_only_repo_with(
            "copy",
            LocalStart::Copy("https://git.example.test/upstream"),
            git_env,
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
            load_repos()
                .iter()
                .find(|r| r.id == "copy")
                .map(|r| r.copied_from.as_str()),
            Some("https://git.example.test/upstream"),
            "the registry does not say where the copy came from"
        );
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

    /// **Where a copy came from is recorded without the user name or password a pasted URL may
    /// carry**, and an empty start records nothing. Planted and watched to fail it:
    /// `url_without_userinfo` returning its argument, and `copied_from` recorded for every start.
    #[test]
    fn where_a_copy_came_from_is_kept_without_its_password() {
        for (given, kept) in [
            (
                "https://someone:skein-test-secret@git.example.test/acme/web.git",
                "https://git.example.test/acme/web.git",
            ),
            (
                "https://x-access-token@git.example.test/a/b",
                "https://git.example.test/a/b",
            ),
            (
                "https://github.com/acme/web.git",
                "https://github.com/acme/web.git",
            ),
            ("ssh://git@github.com/acme/web", "ssh://github.com/acme/web"),
            ("git@github.com:acme/web.git", "git@github.com:acme/web.git"),
            // An `@` in the path is not userinfo.
            (
                "https://git.example.test/a/b@c",
                "https://git.example.test/a/b@c",
            ),
        ] {
            assert_eq!(url_without_userinfo(given), kept, "{given}");
        }
        let _g = env_lock();
        let (_home, _env) = home();
        let repo = add_machine_only_repo("notes", LocalStart::Empty)
            .unwrap()
            .repo;
        assert_eq!(repo.copied_from, "", "an empty start says it was copied");
        let written =
            fs::read_to_string(crate::state::home::repos(&crate::config::skein_home())).unwrap();
        assert!(
            !written.contains("copied_from"),
            "an empty record is written: {written}"
        );
    }

    /// **A name is never taken from another repo, and a master copy kept from a removed repo is
    /// used again only when nothing would replace it.**
    ///
    /// Planted and watched to fail it: `id_collision` without its `machine_only` arm ("a remote
    /// was added over a machine-only repo"), and `make_master_copy` without its look at the
    /// mirror's origin ("a removed repo's mirror became this repo's history"). Removing the first
    /// `held_by_another` call alone does NOT fail it: the same question is asked again under the
    /// registry's lock, and that second asking is what the test then exercises.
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
        let why = add_repo("https://github.com/acme/notes.git", Some("notes"))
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
        assert!(again
            .kept
            .is_some_and(|k| k.contains("is used again as it is")));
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

    /// **A box of a machine-only repo is given no GitHub token of any kind.** Every box is scoped
    /// since SKEIN-1643, so no account-wide token is left to take from it.
    ///
    /// The other box here is the control: a box of a repo on GitHub, in the same fleet with the
    /// same credentials stored, gets its write token and the read token. Planted and watched to
    /// fail it: `refresh_tokens` without its `box_goes_without_identity` arm.
    #[test]
    fn a_machine_only_repos_box_gets_no_github_token() {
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
        crate::gitgate::store_repo_token("acme/other", "skein-test-pat").unwrap();
        crate::gitgate::set_read_pat("skein-test-read").unwrap();
        let held = |name: &str| -> Vec<String> {
            let dir = Path::new(&crate::gitgate::token_file(
                &crate::util::Name::new(name).unwrap(),
                "acme/other",
            ))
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
        let stale = crate::gitgate::token_file(
            &crate::util::Name::new("notes-main").unwrap(),
            "acme/other",
        );
        fs::create_dir_all(Path::new(&stale).parent().unwrap()).unwrap();
        fs::write(&stale, "left-over").unwrap();
        crate::gitgate::refresh_tokens("notes-main");
        // The one file left is the line saying it has no identity.
        assert_eq!(
            held("notes-main"),
            ["identity"],
            "a machine-only repo's box holds a GitHub token"
        );
        assert!(crate::gitgate::identity_questions().is_empty());
    }
}

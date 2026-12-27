//! The repo list on disk (`~/.skein/repos.json`): reading it, cached and not, writing it only
//! under its lock, and every setting changed through it — per-pull-request triggers, reading,
//! reviewer switches, a rename followed, a repo removed.

use super::*;

/// 1s micro-cache over `repos.json`: a single `load_views` pass consults the repo list dozens of
/// times per box (store_for_box, turn_state, current_task, …) and each SSE tick repeats that
/// per open browser tab — hundreds of disk reads every 2s on a busy fleet, all returning the same
/// bytes. A write puts its own list in it ([`write_repos`]), so a mutation is visible immediately.
///
/// **A miss reads the file with this lock held, and a write writes with it held** (SKEIN-1774).
/// Without it, a reader between a write's emptying the cache and its writing — a cockpit's tick —
/// would read the file before the write and cache it for a second, and a page that read the list
/// once after its own write would draw the state from before it (the repo page's moved repo
/// staying "moved to" after Bring it back here).
pub(crate) static REPOS_CACHE: std::sync::Mutex<Option<(std::time::Instant, Vec<Repo>)>> =
    std::sync::Mutex::new(None);

/// The refusal of a repo id this machine holds no repo by, and where the ids it does hold are
/// listed. Every lookup of a repo by id says this one sentence, so none of them stops at the
/// failure (SKEIN-752).
pub fn no_such_repo(id: &str) -> String {
    format!("no repo with id {id:?}: the rail lists the ones this machine holds")
}

/// Every repo skein manages (empty if none added yet / file absent or malformed). Micro-cached —
/// see REPOS_CACHE.
pub fn load_repos() -> Vec<Repo> {
    // cfg!(test): unit tests point $SKEIN_HOME at per-test temp dirs and run in parallel — a
    // process-wide cache would leak one test's repo list into the next. Prod (server/CLI) keeps it.
    let mut cache = REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if !cfg!(test) {
        if let Some((at, repos)) = cache.as_ref() {
            if at.elapsed() < Duration::from_secs(1) {
                return repos.clone();
            }
        }
    }
    let repos = read_repos_uncached();
    *cache = Some((std::time::Instant::now(), repos.clone()));
    repos
}

/// The repo list read again from disk, for a caller that knows another process has just written it
/// (the cockpit, after a `skein` command it ran): the micro-cache is dropped and refilled.
pub fn reread_repos() -> Vec<Repo> {
    *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    load_repos()
}

/// What the repo list says now, as one number that moves when it does: a repo added, archived or
/// changed by anybody, another process included. Read from disk, and into the micro-cache, so a page
/// told that it moved (`stream::stale_when_moved`) is not answered with the list from before.
pub fn list_mark() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut mark = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&reread_repos())
        .unwrap_or_default()
        .hash(&mut mark);
    mark.finish()
}

/// The repo list straight off disk. For the writers, which must see what another writer just put
/// down rather than what this process read a moment ago.
///
/// Lossy on purpose, and only safe because every caller of it is a **reader**: a fleet whose
/// `repos.json` will not parse shows an empty board, which is wrong but is not destructive. The
/// writers ask [`read_repos_or_why`] instead — see [`update_repos`] for what happens when they do
/// not.
fn read_repos_uncached() -> Vec<Repo> {
    match read_repos_or_why() {
        Ok(repos) => repos,
        Err(why) => {
            // Once per process, for `load_config`'s reason: this is on the path of nearly every
            // request, and a line per call buries the one line that matters under thousands of
            // copies of itself.
            static TOLD: std::sync::Once = std::sync::Once::new();
            TOLD.call_once(|| {
                eprintln!(
                    "skein: cannot read your repo list ({why}) — every surface will show no repos \
                     until that file parses, and skein will refuse to write over it. Fix or move \
                     the file."
                );
            });
            Vec::new()
        }
    }
}

/// The repo list, or why it could not be read — the distinction the writers cannot do without.
///
/// **"Not there" and "there and unreadable" are different answers**, and reading the second as the
/// first is how one `skein add` deletes a fleet: `add_repo` loads the list, pushes one repo onto
/// what it was handed, and writes the result back. Handed an empty list for a `repos.json` that is
/// merely *unparseable*, that write replaces every other managed repo — store path, review-queue
/// setting, tracker connection — with a single new entry, and reports the add as successful
/// (SKEIN-347). The file is the only copy.
///
/// So a missing file is `Ok(no repos)`, which is what a fresh install genuinely is, and anything
/// else — a read error, a parse error, the zero-length file a crash between
/// a write and its rename can leave behind — is `Err`.
pub fn read_repos_or_why() -> Result<Vec<Repo>, String> {
    crate::state::repos::read(&skein_home())
}

/// Persist the repo list to `~/.skein/repos.json` (pretty, atomic).
///
/// **Refuses over a file skein cannot read**, exactly as `config::save_config` does and for the
/// same reason one line up from it: the caller has just been handed an empty list by
/// [`load_repos`] for a file that is unparseable rather than absent, so writing that list back
/// replaces every repo in it with nothing. One dropdown would have been enough.
///
/// The refusal is not the same guarantee as [`update_repos`]'s, and the difference is the reason
/// nothing new should call this: the caller's *read* happened outside the lock, so a whole-list
/// save still overwrites whatever another writer put down in between. No production caller is
/// left: this is for test fixtures.
pub fn save_repos(repos: &[Repo]) -> Result<(), String> {
    crate::state::locks::hold(&repos_lock(), || {
        read_repos_or_why().map_err(unreadable_refusal)?;
        write_repos(repos)
    })
}

/// What skein says instead of destroying the repo list, in both places that could.
///
/// One wording rather than two, because the two paths differ only in which call is about to lose
/// the file: what the person needs to hear is the same either way, and the sentence that mattered
/// in `config::save_config` is the one naming what a save would cost.
fn unreadable_refusal(why: String) -> String {
    format!(
        "not saving over a repo list skein cannot read ({why}). Saving now would replace every \
         repo in that file — store paths, review-queue settings, tracker connections — with a \
         default nobody chose, and that file is the only copy. Fix or move it, then try again."
    )
}

/// Change the repo list of the volume at `home`, which may not be the one this process runs on, and
/// write it only when `f` says it changed something. Under the lock [`update_repos`] holds.
pub(crate) fn update_repos_at<T>(
    home: &std::path::Path,
    f: impl FnOnce(&mut Vec<Repo>) -> Result<(bool, T), String>,
) -> Result<T, String> {
    crate::state::locks::hold(&crate::state::locks::repos(home), || {
        // Off disk, as `update_repos` reads it.
        let mut current = crate::state::repos::read(home)?;
        let (changed, out) = f(&mut current)?;
        if changed {
            let mut cache = REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            *cache = None;
            crate::state::repos::write(home, &current)?;
        }
        Ok(out)
    })
}

/// Where the repo-list lock lives. Beside the file it guards.
fn repos_lock() -> crate::state::locks::Lock {
    crate::state::locks::repos(&crate::config::skein_home())
}

/// Write the repo list with the lock **already held**. Never call this without it.
///
/// The micro-cache is held for the write and left holding what was written, so no reader can cache
/// the file from before it (see [`REPOS_CACHE`]). A write that fails leaves it empty.
fn write_repos(repos: &[Repo]) -> Result<(), String> {
    let mut cache = REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = None;
    crate::state::repos::write(&skein_home(), repos)?;
    *cache = Some((std::time::Instant::now(), repos.to_vec()));
    crate::reconcile::happened(crate::reconcile::Happened::Repos);
    Ok(())
}

/// Change the repo list: read, apply, write — all under one lock.
///
/// Worth more here than for the settings, because every mutation of this file is a read-modify-write
/// over the **whole list**. Losing one is not losing a field, it is losing a repository: adding one
/// while another tab renames a second, and the new repo is simply gone.
///
/// The read happens inside the lock. `f` may refuse by returning `Err`, and nothing is written then
/// — which is what `set_repo_settings` needs, since a half-applied update across two fields is
/// worse than a refusal.
///
/// **And the read itself may refuse.** A lost update was the failure this function was written for;
/// the larger one is the same sentence with a different subject. `add_repo` pushes one repo onto
/// what the read handed it, so a read that answers "no repos" for a `repos.json` it merely could
/// not *parse* turns one add into a delete of every other repo — and returns Ok (SKEIN-347). The
/// window is not hypothetical: [`crate::util::write_atomic`] had no fsync, and a crash after its
/// rename leaves a zero-length file, which is unparseable.
pub fn update_repos<T>(f: impl FnOnce(&mut Vec<Repo>) -> Result<T, String>) -> Result<T, String> {
    crate::state::locks::hold(&repos_lock(), || {
        // Straight off disk, not through the micro-cache: the cache exists to spare a per-tick read
        // and is exactly the wrong thing here, where the point is to see what another writer just
        // put down. And `_or_why`, not `_uncached`: a writer is the one caller that may not read
        // "unreadable" as "empty".
        let mut current = read_repos_or_why().map_err(unreadable_refusal)?;
        let out = f(&mut current)?;
        write_repos(&current)?;
        Ok(out)
    })
}

/// Change the record of repo `id` with `f`, under the list's lock: refused whole when `f` refuses.
pub fn update_repo(
    id: &str,
    f: impl FnOnce(&mut Repo) -> Result<(), String>,
) -> Result<Repo, String> {
    update_repos(|repos| {
        let repo = repos
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| no_such_repo(id))?;
        f(repo)?;
        Ok(repo.clone())
    })
}

/// Why this machine cannot be set to hold no repos: the repos it holds, by id, and the sentence
/// that says so and offers moving or removing them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillHolding {
    pub repos: Vec<String>,
    pub said: String,
}

/// Run `f`, which turns **Holds repos and boxes** off, only while this machine holds no repo, and
/// with the repo list's lock held until it returns.
///
/// The lock is what makes the refusal true rather than likely. Every add records its repo under
/// this lock and asks `config::holds_refusal` inside it, so an add either lands before this reads
/// the list (and is named here) or reads the switch after `f` wrote it (and is refused). Lock
/// order is repo list, then settings; nothing takes them the other way round.
///
/// An archived repo is still held: its files and boxes are on this machine.
pub fn unless_holding<T>(
    f: impl FnOnce() -> Result<T, String>,
) -> Result<Result<T, String>, StillHolding> {
    let mut held: Option<StillHolding> = None;
    let out = crate::state::locks::hold(&repos_lock(), || {
        let repos = read_repos_or_why().map_err(unreadable_refusal)?;
        if !repos.is_empty() {
            let ids: Vec<String> = repos.iter().map(|r| r.id.clone()).collect();
            let said = crate::config::still_holding_said(&ids);
            held = Some(StillHolding { repos: ids, said });
            return Err(String::new());
        }
        f()
    });
    match held {
        Some(still) => Err(still),
        None => Ok(out),
    }
}

/// Record that a repository was renamed on GitHub, rewriting the name wherever skein spells it.
///
/// A repository NAME is not an identifier, and skein stored one as if it were. Everything downstream
/// is keyed on it — `gitgate`'s per-repo write credentials, what a box is allowed to push to, the CI
/// and update checks that ask GitHub about it — so following the rename in one place and not the
/// others would leave a credential scoped to a repository nobody can name any more.
///
/// **The id is untouched, deliberately.** `Repo::id` is what box names, box roots, store paths and
/// placement records are built from; renaming it would rename running boxes and orphan their state,
/// for a change GitHub made to a label. `source` is the URL, and the URL is the thing that moved.
///
/// Substring replacement on the URL rather than reconstruction, because skein does not own the
/// shape: `git@github.com:o/n.git`, `https://github.com/o/n`, and `https://github.com/o/n.git` are
/// all in use, and rebuilding one would quietly change a repo's transport along with its name.
pub fn follow_rename(id: &str, was: &str, now: &str) -> Result<(), String> {
    if was.eq_ignore_ascii_case(now) {
        return Ok(());
    }
    if now.split('/').count() != 2 || now.split('/').any(|part| part.is_empty()) {
        return Err(format!("{now:?} is not an owner/name"));
    }
    update_repos(|repos| {
        let repo = repos
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| no_such_repo(id))?;
        if repo.source.contains(was) {
            repo.source = repo.source.replace(was, now);
        }
        Ok(())
    })?;
    // The mirror's origin too, so a fetch stops relying on GitHub's redirect. Best-effort: the name
    // above is what the queue needed, and a mirror that keeps working through the redirect is not a
    // reason to fail the rename that just fixed it.
    let _ = repoint_mirror(id);
    eprintln!("skein: {was} is now {now}; recorded");
    Ok(())
}

/// Point a mirror's `origin` at the URL now recorded for the repo — which `follow_rename` has
/// just rewritten, so this reads it back rather than being told the name twice.
fn repoint_mirror(id: &str) -> Result<(), String> {
    let Some(repo) = load_repos().into_iter().find(|r| r.id == id) else {
        return Err(no_such_repo(id));
    };
    let mirror = mirror_path(id);
    // A master copy has no origin to point anywhere (`Repo::machine_only`).
    if !mirror.exists() || repo.machine_only {
        return Ok(());
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&mirror)
        .args(["remote", "set-url", "origin", &repo.source]);
    let out = bounded_output(&mut command, "git remote set-url", Duration::from_secs(20))
        .map_err(|e| e.to_string())?;
    match out.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// Update a repo's own settings. Every field is optional: `None` leaves it alone, `Some("")` clears
/// it back to the global default. One function — and one route — rather than one per field, because
/// there are three of these now and a fourth would have been a fourth copy of the same lookup.
///
/// Validation happens before anything is written: a half-applied update across two fields is worse
/// than a refusal. A mistyped Plane project is refused rather than stored, because it would
/// otherwise surface as a token that authenticates and then 403s on the agent's first write.
///
/// **A change of `sync_connection` retires the tokens its boxes hold from the old one**
/// (SKEIN-1753), before the change is written: a box that follows its repo and was wired at the old
/// connection held a token that could still claim work there, and nothing revoked it. What became
/// of them is the second half of the answer ([`crate::tracking::retire_tokens_for_repo_change`]).
pub fn set_repo_settings(
    id: &str,
    plane_project: Option<&str>,
    sync_connection: Option<&str>,
) -> Result<(Repo, crate::tracking::TokensRetired), String> {
    set_repo_settings_and(id, plane_project, sync_connection, |_| Ok(()))
}

/// [`set_repo_settings`], with whatever else `also` changes on the record in the same write, so a
/// save of several settings is kept whole or not at all (SKEIN-2080). `also` is asked first of a
/// copy, before any token is retired, and again of the record itself under the lock.
pub fn set_repo_settings_and(
    id: &str,
    plane_project: Option<&str>,
    sync_connection: Option<&str>,
    also: impl Fn(&mut Repo) -> Result<(), String>,
) -> Result<(Repo, crate::tracking::TokensRetired), String> {
    if let Some(project) = plane_project.map(str::trim) {
        if !project.is_empty() && plane_project_id(project).is_none() {
            return Err(
                "that isn't a Plane project — paste the project URL, or the uuid from it".into(),
            );
        }
    }
    // A selection that names nothing would read on screen as "tracked" and behave as "not tracked",
    // which is the silent-wrong-result this whole surface exists to avoid.
    if let Some(conn) = sync_connection.map(str::trim) {
        if !conn.is_empty() && !load_connections().iter().any(|c| c.id == conn) {
            return Err(format!("no work-tracking connection called {conn:?}"));
        }
    }
    let mut tried = load_repos()
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| no_such_repo(id))?;
    also(&mut tried)?;
    let mut retired = crate::tracking::TokensRetired::default();
    if let Some(conn) = sync_connection.map(str::trim) {
        if tried.sync_connection.trim() != conn {
            retired = crate::tracking::retire_tokens_for_repo_change(id, conn)?;
        }
    }
    let repo = update_repo(id, |repo| {
        also(repo)?;
        if let Some(v) = plane_project {
            repo.plane_project = v.trim().to_string();
        }
        if let Some(v) = sync_connection {
            repo.sync_connection = v.trim().to_string();
            // A connection chosen answers the offer a repo moved here kept (`Repo::tracker_gateway`).
            if !repo.sync_connection.is_empty() {
                repo.tracker_gateway.clear();
            }
        }
        Ok(())
    })?;
    Ok((repo, retired))
}

/// Set the branch a new box of this repo starts from ([`Repo::base_branch`]). Empty clears it,
/// which means the remote's own default.
///
/// Refused only for what cannot be a branch at all. Whether the remote HAS it is asked where it
/// matters, at the clone ([`crate::fleet::base_branch`]), because a branch can be created or
/// deleted after this is saved and a check made now would be stale by then.
pub fn put_base_branch(repo: &mut Repo, branch: &str) -> Result<(), String> {
    let branch = branch.trim();
    if !branch.is_empty() && !could_be_a_branch(branch) {
        return Err(format!(
            "{branch:?} cannot be a branch name — leave it blank to start from the remote's default"
        ));
    }
    repo.base_branch = branch.to_string();
    Ok(())
}

/// [`put_base_branch`] on the record of repo `id`.
#[cfg(test)]
pub fn set_base_branch(id: &str, branch: &str) -> Result<Repo, String> {
    update_repo(id, |repo| put_base_branch(repo, branch))
}

/// What `git check-ref-format --branch` would refuse, for the cases a person can type: spaces,
/// `..`, the characters git reserves, a leading `-` that `git` would read as an option.
fn could_be_a_branch(branch: &str) -> bool {
    !branch.starts_with('-')
        && !branch.starts_with('/')
        && !branch.ends_with('/')
        && !branch.ends_with('.')
        && !branch.ends_with(".lock")
        && !branch.contains("..")
        && !branch.contains("@{")
        && !branch
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c))
}

/// Unregister a repo from `repos.json` by id. Returns the removed `Repo`. Does NOT delete the working
/// clone or store on disk (they may hold unpushed work / a clone-mode box's only copy) — only skein's
/// registration is removed; report the paths so the user can delete them deliberately.
///
/// **It also leaves any token it was sharing** (SKEIN-1231): its name comes off that credential and
/// the token stays for the repositories still on it. Not when another registered repo is the same
/// GitHub repository, which still needs the coverage. A token the repo held alone is left, as it
/// always was. The repo is gone either way, so a failure to update the token list is said rather
/// than returned — returning it would read as the removal having failed.
pub fn remove_repo(id: &str) -> Result<Repo, String> {
    let (removed, still) = update_repos(|repos| {
        let pos = repos
            .iter()
            .position(|r| r.id == id)
            .ok_or_else(|| no_such_repo(id))?;
        forget_landed_import(id);
        let removed = repos.remove(pos);
        let still: Vec<String> = repos.iter().filter_map(crate::gitgate::repo_slug).collect();
        Ok((removed, still))
    })?;
    if let Some(slug) = crate::gitgate::repo_slug(&removed) {
        if !still.iter().any(|s| crate::gitgate::same_repo(s, &slug)) {
            if let Err(why) = crate::gitgate::release_shared_coverage(&slug) {
                eprintln!(
                    "skein: {id} is removed, but {slug} could not be taken off the token it was \
                     sharing ({why}); that token still names it"
                );
            }
        }
    }
    Ok(removed)
}

/// Remove the receipt of the import that brought `id` here, which only says that the repo is here from
/// that file. While `id` is still registered, so no import of it can have begun another. Left when it
/// cannot go: what reads it once the repo is gone passes over a finished one.
fn forget_landed_import(id: &str) {
    let receipt = crate::state::home::import_receipt(&skein_home(), id);
    if crate::state::repos::import_landed(&skein_home(), id) && fs::remove_file(&receipt).is_ok() {
        // Empty now, unless a stage could not be cleared.
        let _ = receipt.parent().map(fs::remove_dir);
    }
}

/// How a person confirms removing a repo: by typing its id into the page, or by
/// naming it again on the command line. The check is the same; only the instruction differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    /// `DELETE /api/repos/:id` with `{"name": <typed>}`: the repo page's dialog.
    Typed,
    /// `skein remove <id> --confirm <id>`.
    Flag,
}

/// **Why removing repo `id` must not go ahead**, if it must not (SKEIN-1604, SKEIN-1659,
/// SKEIN-1944): it takes the repo's id given exactly, as a box's delete takes the box's name
/// (`sandbox::destroy_typed_name`). A repo that still has boxes is removed with them, so its
/// refusal names them; one with none loses only its registration, and is asked for its name all
/// the same, so a stray or replayed call removes nothing.
///
/// *Inform and offer*: the refusal says what would go, and offers archiving, which keeps all of it.
pub fn removal_refused(
    id: &str,
    boxes: &[String],
    typed: Option<&str>,
    how: Confirm,
) -> Option<String> {
    if boxes.is_empty() {
        let refused =
            crate::util::typed_confirmation(id, typed, "the repo's name", "remove it from skein");
        return match (refused, how) {
            (Ok(()), _) => None,
            (Err(why), Confirm::Typed) => Some(why),
            (Err(_), Confirm::Flag) => Some(format!(
                "Name the repo again to remove it from skein: `skein remove {id} --confirm {id}`."
            )),
        };
    }
    let n = boxes.len();
    let them = match n {
        1 => format!("its box {}", boxes[0]),
        _ => format!("its {n} boxes ({})", boxes.join(", ")),
    };
    let (ask, keep) = match how {
        Confirm::Typed => (
            format!("Type the repo's name, {id}, to remove it and them"),
            "Archive keeps the repo and its boxes, stopped".to_string(),
        ),
        Confirm::Flag => (
            format!("`skein remove {id} --confirm {id}` removes it and them"),
            format!("`skein archive {id}` keeps the repo and its boxes, stopped"),
        ),
    };
    match typed.map(str::trim) {
        Some(t) if t == id => None,
        None | Some("") => Some(format!(
            "{id} still has {them}, which are deleted with it. {ask}. {keep}."
        )),
        Some(t) => Some(format!(
            "{t:?} is not {id}: give the repo's name exactly to remove it and {them}. {keep}."
        )),
    }
}

/// Why a repo removal did not happen, kept apart so a route can answer each with its own status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveRefused {
    /// No repo has that id.
    NotFound(String),
    /// The repo has boxes and its id was not given exactly ([`removal_refused`]).
    Unconfirmed(String),
    /// A box could not be deleted, so the repo stays registered; says which went first.
    BoxStayed(String),
    /// The registration itself could not be written.
    Unwritten(String),
}

impl RemoveRefused {
    /// The sentence, whichever kind it is.
    pub fn why(&self) -> &str {
        match self {
            RemoveRefused::NotFound(s)
            | RemoveRefused::Unconfirmed(s)
            | RemoveRefused::BoxStayed(s)
            | RemoveRefused::Unwritten(s) => s,
        }
    }
}

/// What a repo removal did: the registration it took away, the boxes deleted with it, and what
/// each deletion said went only partly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemovedRepo {
    pub repo: Repo,
    pub deleted: Vec<String>,
    pub warnings: Vec<String>,
}

/// **Remove a repo from skein with its boxes** — the one removal both `DELETE /api/repos/:id` and
/// `skein remove` run (SKEIN-1604, SKEIN-1659). [`remove_repo`] alone unregisters and strands the
/// boxes: each keeps running with no repo and loses its token at the next refresh.
///
/// `boxes` are the repo's boxes as the caller's board lists them, and `destroy` deletes one the way
/// a box's own Delete does (`sandbox::destroy_box`, passed in because `sandbox` depends on this
/// module). The confirmation is checked before anything is touched; then the boxes go one at a
/// time and the first that cannot be deleted stops it, so the repo stays registered and the boxes
/// still left keep their repo and their tokens. The repo on GitHub is not touched, and the mirror
/// and store stay on disk, as they always have.
pub fn remove_repo_and_boxes(
    id: &str,
    boxes: &[String],
    typed: Option<&str>,
    how: Confirm,
    mut destroy: impl FnMut(&str) -> Result<Option<String>, String>,
) -> Result<RemovedRepo, RemoveRefused> {
    if !load_repos().iter().any(|r| r.id == id) {
        return Err(RemoveRefused::NotFound(no_such_repo(id)));
    }
    if let Some(why) = removal_refused(id, boxes, typed, how) {
        return Err(RemoveRefused::Unconfirmed(why));
    }
    let mut deleted: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for name in boxes {
        match destroy(name) {
            Ok(None) => deleted.push(name.clone()),
            Ok(Some(warning)) => {
                deleted.push(name.clone());
                warnings.push(format!("{name} is deleted, but {warning}"));
            }
            Err(why) => {
                let gone = match deleted.as_slice() {
                    [] => String::new(),
                    some => format!(" {} deleted first.", some.join(", ")),
                };
                return Err(RemoveRefused::BoxStayed(format!(
                    "{name} could not be deleted ({why}), so {id} was not removed.{gone}"
                )));
            }
        }
    }
    let repo = remove_repo(id).map_err(RemoveRefused::Unwritten)?;
    Ok(RemovedRepo {
        repo,
        deleted,
        warnings,
    })
}

/// **Refuse to start box `name` of repo `id` while that repo is archived** (SKEIN-1657).
///
/// Read off the registry as it is now, not off a `Repo` a caller loaded earlier, so an archive that
/// lands while a start is on its way still stops it. Called wherever a box comes up — the create
/// route's admission, `sandbox::start_target` (so a restart refuses before it stops anything),
/// `fleet::start_box` and `fleet::ensure_box_session` — so every way of starting meets one wall.
pub fn refuse_if_archived(id: &str, name: &str) -> Result<(), String> {
    if !load_repos().iter().any(|r| r.id == id && r.archived) {
        return Ok(());
    }
    Err(format!(
        "{name} is a box of {id}, which is archived, so skein has not started it. Its checkout, \
         branch and conversation are kept. Unarchive {id} on its page, then start it again."
    ))
}

/// What archiving a repo did: the record as it now stands, the boxes it stopped, and the ones it
/// could not.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchivedRepo {
    pub repo: Repo,
    pub stopped: Vec<String>,
    pub warnings: Vec<String>,
}

/// **Archive a repo: keep everything, run nothing** (SKEIN-1657) — the safe step the Remove dialog
/// offers ([`Repo::archived`]).
///
/// The flag is written first and the boxes stopped after, so nothing can start one again in
/// between: every start reads the flag ([`refuse_if_archived`]). `running` are the repo's boxes
/// that are up, and `stop` stops one as a box's own Stop does (`sandbox::stop_box`, passed in for
/// the reason [`remove_repo_and_boxes`] takes its destroy). A box that will not stop does not undo
/// the archive: it is named in the warnings, still running, for the person to stop.
///
/// **Then every box of the repo, `boxes`, gives back the GitHub tokens it holds** (SKEIN-1667),
/// running or not, and one that would not stop as well: `gitgate::refresh_tokens` reads the flag
/// just written and empties the box's token directory. After the stops, so a box is not left
/// running a turn with its tokens gone when it was about to be stopped anyway. What could not be
/// taken back is a warning, and the server's token pass tries again within twenty minutes, which
/// is also what finishes this if skein stops between the flag and here.
pub fn archive_repo(
    id: &str,
    boxes: &[String],
    running: &[String],
    stop: impl FnMut(&str) -> Result<(), String>,
) -> Result<ArchivedRepo, String> {
    let repo = set_archived(id, true)?;
    Ok(stop_and_disarm(repo, boxes, running, stop))
}

/// **Begin moving a repo to another machine: archive it and record where it is going, in one
/// update** (`docs/designs/move-a-repo.md` §2), then stop and disarm its boxes as
/// [`archive_repo`] does.
///
/// One update, so no box can start between the flag and the record, and the record never stands
/// on a repo that still runs. Refused for a repo that has arrived somewhere (it was moved, and is
/// moved back from there), and for one already moving somewhere else. The same move asked again
/// goes on, so a pack that failed partway can be run again, by one process at a time
/// ([`Move::by`]).
pub fn archive_for_move(
    id: &str,
    to: MoveTo,
    boxes: &[String],
    running: &[String],
    stop: impl FnMut(&str) -> Result<(), String>,
) -> Result<ArchivedRepo, String> {
    let me = std::process::id();
    // A file the person was given is not packed over; one that is gone is written again.
    let packed = |on: &Move| match (on.stage, &on.to) {
        (Some(Stage::Send | Stage::Start), _) => true,
        (Some(Stage::Done), MoveTo::File(path)) => Path::new(path).exists(),
        _ => false,
    };
    let repo = update_repos(|repos| {
        let repo = repos
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| no_such_repo(id))?;
        match &repo.moving {
            Some(was) if was.arrived => {
                return Err(format!(
                    "{id} was already moved to {}, so it is not moved again from here: move it \
                     from there, or first bring it back here with Bring it back here, on its \
                     page.",
                    move_to_text(&was.to)
                ))
            }
            Some(was) if was.to != to => {
                return Err(format!(
                    "{id} is already moving to {}. Unarchive, on its page, calls that move off; \
                     then move it again.",
                    move_to_text(&was.to)
                ))
            }
            Some(was) if packed(was) => {
                return Err(format!(
                    "{id} is already packed for its move to {}. Unarchive, on its page, calls \
                     that move off; then move it again.",
                    move_to_text(&was.to)
                ))
            }
            Some(was)
                if was
                    .by
                    .as_ref()
                    .is_some_and(|by| by.0 != me && crate::util::still_runs(by)) =>
            {
                return Err(format!("{id} is already being packed for this move."))
            }
            Some(_) => {}
            None => begin(
                repo,
                Move {
                    to,
                    ..Move::default()
                },
                running,
            ),
        }
        if let Some(on) = repo.moving.as_mut() {
            on.stage = Some(Stage::Stop);
            on.said.clear();
            on.by = crate::util::process_now(me.into()).map(|(boot, at)| (me, boot, at));
        }
        repo.archived = true;
        Ok(repo.clone())
    })?;
    Ok(stop_and_disarm(repo, boxes, running, stop))
}

/// Where a move goes, as a sentence says it.
pub fn move_to_text(to: &MoveTo) -> String {
    match to {
        MoveTo::Machine(name) => name.clone(),
        MoveTo::File(path) => format!("the file {path}"),
    }
}

/// The half of archiving after the flag: stop what runs, then take back every box's tokens.
fn stop_and_disarm(
    repo: Repo,
    boxes: &[String],
    running: &[String],
    mut stop: impl FnMut(&str) -> Result<(), String>,
) -> ArchivedRepo {
    let mut stopped = Vec::new();
    let mut warnings = Vec::new();
    for name in running {
        match stop(name) {
            Ok(()) => stopped.push(name.clone()),
            Err(why) => warnings.push(format!(
                "{name} did not stop ({why}); it is still running, and will not start again once \
                 stopped"
            )),
        }
    }
    for name in boxes {
        for problem in crate::gitgate::refresh_tokens(name) {
            warnings.push(format!(
                "{name} may still hold a GitHub token ({problem}); skein tries again within 20 \
                 minutes"
            ));
        }
    }
    ArchivedRepo {
        repo,
        stopped,
        warnings,
    }
}

/// Set or clear [`Repo::archived`]. Unarchiving starts nothing: the boxes come back stopped, as
/// archiving left them, and each starts when somebody starts it.
///
/// Unarchiving also calls off a move that has not arrived ([`Repo::moving`]): the repo runs here
/// again, which is what the move's Cancel means (design, "Failure cases").
///
/// **Two archived repos are not unarchived here** (design, "Never running on both"): the copy left
/// behind by a move that has arrived, which may be running on the other machine and comes back
/// only through [`bring_back`]; and a repo moved here whose arrival the machine it left has not
/// recorded, which that machine could still call off and run, and which starts only through
/// [`finish_arrival`].
pub fn set_archived(id: &str, on: bool) -> Result<Repo, String> {
    let repo = update_repos(|repos| {
        let repo = repos
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| no_such_repo(id))?;
        if !on {
            if let Some(why) = unarchive_refused(repo) {
                return Err(why);
            }
        }
        repo.archived = on;
        if !on && repo.moving.as_ref().is_some_and(|m| !m.arrived) {
            repo.moving = None;
        }
        Ok(repo.clone())
    })?;
    // A move called off leaves its file in the moves folder naming a move that did not happen
    // (SKEIN-1806).
    if !on {
        super::sweep_moves();
    }
    Ok(repo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    fn one_repo() {
        save_repos(&[Repo {
            id: "acme".into(),
            source: "https://example.com/acme.git".into(),
            store: "/s".into(),
            ..Default::default()
        }])
        .unwrap();
    }

    /// **A repo with boxes is removed only when its name is given, and the refusal names the boxes
    /// that would go with it and offers archiving** (SKEIN-1604, SKEIN-1659).
    ///
    /// What fails it: [`removal_refused`] answering `None` whatever was given — the first three
    /// asserts; a refusal that does not name the boxes; a repo with no box removed with no name or
    /// a wrong one (SKEIN-1944); the command line told to type into a page, or the page told to
    /// pass a flag; no archive offered.
    #[test]
    fn a_repo_with_boxes_is_removed_only_by_its_name_given_again() {
        let boxes = vec!["acme-one".to_string(), "acme-two".to_string()];
        let none = removal_refused("acme", &boxes, None, Confirm::Typed)
            .expect("removed with no name typed");
        assert!(none.contains("acme-one") && none.contains("acme-two") && none.contains("2 boxes"));
        assert!(none.contains("Type the repo's name") && none.contains("Archive keeps"));
        let wrong = removal_refused("acme", &boxes, Some("acm"), Confirm::Typed)
            .expect("removed by a wrong name");
        assert!(wrong.contains("\"acm\" is not acme"), "{wrong}");
        assert!(removal_refused("acme", &boxes, Some(""), Confirm::Typed).is_some());
        assert_eq!(
            removal_refused("acme", &boxes, Some(" acme "), Confirm::Typed),
            None
        );
        let bare = removal_refused("acme", &[], None, Confirm::Flag)
            .expect("a repo with no box removed with no name given");
        assert!(bare.contains("--confirm"), "{bare}");
        assert!(removal_refused("acme", &[], Some("acm"), Confirm::Typed).is_some());
        assert_eq!(
            removal_refused("acme", &[], Some("acme"), Confirm::Typed),
            None
        );
        let one = removal_refused("acme", &boxes[..1], None, Confirm::Flag).unwrap();
        assert!(one.contains("its box acme-one"), "{one}");
        assert!(
            one.contains("`skein remove acme --confirm acme`")
                && one.contains("`skein archive acme`"),
            "{one}"
        );
    }

    /// **Removing a repo deletes its boxes before its registration, and a box that will not go
    /// leaves the repo registered** (SKEIN-1659).
    ///
    /// What fails it: the confirmation checked after a destroy (the unconfirmed call deletes
    /// something); the registration removed when a box stayed (the boxes left lose their repo);
    /// the loop going on past the failure; the repo left registered after a clean removal.
    #[test]
    fn removing_a_repo_deletes_its_boxes_first_and_stops_at_one_that_stays() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        one_repo();
        let boxes = vec![
            "acme-one".to_string(),
            "acme-two".to_string(),
            "acme-three".to_string(),
        ];
        let mut asked: Vec<String> = Vec::new();

        let refused = remove_repo_and_boxes("acme", &boxes, None, Confirm::Flag, |n| {
            asked.push(n.into());
            Ok(None)
        })
        .unwrap_err();
        assert!(
            matches!(refused, RemoveRefused::Unconfirmed(_)),
            "{refused:?}"
        );
        assert!(
            asked.is_empty(),
            "a box was deleted before the name was given: {asked:?}"
        );

        let stayed = remove_repo_and_boxes("acme", &boxes, Some("acme"), Confirm::Flag, |n| {
            asked.push(n.into());
            match n {
                "acme-two" => Err("busy".into()),
                _ => Ok(None),
            }
        })
        .unwrap_err();
        assert_eq!(
            asked,
            ["acme-one", "acme-two"],
            "the loop went on past a box that stayed"
        );
        assert!(
            stayed
                .why()
                .contains("acme-two could not be deleted (busy)")
                && stayed.why().contains("acme-one deleted first"),
            "{stayed:?}"
        );
        assert_eq!(
            load_repos().len(),
            1,
            "unregistered while a box of it stayed"
        );

        let done = remove_repo_and_boxes("acme", &boxes, Some("acme"), Confirm::Flag, |n| {
            Ok((n == "acme-three").then(|| "its clone may be left".to_string()))
        })
        .unwrap();
        assert_eq!(done.deleted, boxes);
        assert_eq!(
            done.warnings,
            ["acme-three is deleted, but its clone may be left"]
        );
        assert!(
            load_repos().is_empty(),
            "still registered after its boxes went"
        );
        assert!(matches!(
            remove_repo_and_boxes("acme", &[], Some("acme"), Confirm::Flag, |_| Ok(None)),
            Err(RemoveRefused::NotFound(_))
        ));
    }

    /// **Archiving writes the flag before it stops a box, keeps the repo, and no box of it may
    /// start until it is unarchived** (SKEIN-1657).
    ///
    /// What fails it: the stop run before the flag is written (the stop sees the repo unarchived,
    /// so a heal between the two could start the box again); a box that will not stop undoing the
    /// archive or going unsaid; [`refuse_if_archived`] letting an archived repo's box start, or
    /// refusing one of a repo that is not archived; unarchiving leaving the refusal in place.
    #[test]
    fn an_archived_repo_stops_its_boxes_and_starts_none_until_unarchived() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        one_repo();
        assert!(refuse_if_archived("acme", "acme-one").is_ok());

        let running = vec!["acme-one".to_string(), "acme-two".to_string()];
        let mut flag_at_stop: Vec<bool> = Vec::new();
        let out = archive_repo("acme", &running, &running, |n| {
            flag_at_stop.push(load_repos()[0].archived);
            match n {
                "acme-two" => Err("no answer".into()),
                _ => Ok(()),
            }
        })
        .unwrap();
        assert_eq!(
            flag_at_stop,
            [true, true],
            "a box was stopped before the flag was written"
        );
        assert!(out.repo.archived);
        assert_eq!(out.stopped, ["acme-one"]);
        assert!(
            out.warnings[0].starts_with("acme-two did not stop (no answer)"),
            "{out:?}"
        );
        assert_eq!(load_repos().len(), 1, "archiving lost the registration");

        let why =
            refuse_if_archived("acme", "acme-one").expect_err("an archived repo's box started");
        assert!(
            why.contains("acme, which is archived") && why.contains("Unarchive acme on its page"),
            "{why}"
        );
        assert!(refuse_if_archived("other", "other-x").is_ok());

        assert!(!set_archived("acme", false).unwrap().archived);
        assert!(refuse_if_archived("acme", "acme-one").is_ok());
        assert!(archive_repo("nope", &[], &[], |_| Ok(())).is_err());
    }

    /// **A move archives the repo and records where it goes in the same write, before any box is
    /// stopped; a second move elsewhere is refused, the same one goes on, and unarchiving calls an
    /// unfinished move off** (`docs/designs/move-a-repo.md` §2, SKEIN-1746).
    ///
    /// What fails it: the record written in a second update after the flag (a stop sees the flag
    /// without the record); a move to somewhere else allowed over one in progress; a retry of the
    /// same move refused (a failed pack could never be run again); a moved repo moved again;
    /// unarchiving leaving the record behind, or unarchiving one that has arrived; the boxes that
    /// were running not recorded.
    #[test]
    fn a_move_archives_the_repo_and_records_its_destination_in_one_write() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        one_repo();
        let to = MoveTo::File("/carry/acme.bundle".into());
        let running = vec!["acme-one".to_string()];
        let mut seen_at_stop = Vec::new();
        let out = archive_for_move("acme", to.clone(), &[], &running, |_| {
            let repo = load_repos().remove(0);
            seen_at_stop.push((repo.archived, repo.moving.map(|m| m.to)));
            Ok(())
        })
        .unwrap();
        assert_eq!(seen_at_stop, [(true, Some(to.clone()))]);
        assert_eq!(out.stopped, ["acme-one"]);
        let first = load_repos().remove(0).moving.unwrap();
        assert!(!first.arrived);
        assert_eq!(
            first.running,
            ["acme-one"],
            "the boxes running at the start went unsaid"
        );

        let elsewhere = archive_for_move(
            "acme",
            MoveTo::Machine("mac-studio".into()),
            &[],
            &[],
            |_| Ok(()),
        )
        .expect_err("a second move went over the first");
        assert!(
            elsewhere.contains("already moving to the file /carry/acme.bundle"),
            "{elsewhere}"
        );
        archive_for_move("acme", to.clone(), &[], &[], |_| Ok(())).expect("the same move refused");
        assert_eq!(
            load_repos().remove(0).moving.unwrap(),
            first,
            "a retry restamped the move"
        );

        let back = set_archived("acme", false).unwrap();
        assert!(!back.archived && back.moving.is_none(), "{back:?}");

        update_repos(|repos| {
            repos[0].archived = true;
            repos[0].moving = Some(Move {
                to: MoveTo::Machine("mac-studio".into()),
                at: "2026-12-11T00:00:00Z".into(),
                arrived: true,
                ..Move::default()
            });
            Ok(())
        })
        .unwrap();
        let moved = archive_for_move("acme", to, &[], &[], |_| Ok(()))
            .expect_err("a moved repo was moved again");
        assert!(
            moved.contains("already moved to mac-studio")
                && moved.contains("Bring it back here, on its page"),
            "{moved}"
        );
        assert!(
            set_archived("acme", false).is_err(),
            "a moved repo was unarchived"
        );
        let kept = load_repos().remove(0);
        assert!(kept.archived && kept.moving.is_some_and(|m| m.arrived));
    }

    /// **Removing a repo removes the receipt of the import that brought it, once that import is whole,
    /// and no other repo's** (SKEIN-2145).
    ///
    /// What would make it fail: the receipt left; or one of an import still to finish, or of a repo
    /// that stays, removed.
    #[test]
    fn a_removed_repo_takes_the_receipt_of_its_finished_import() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let ids = ["whole", "half", "stays"];
        let row = |id: &str| Repo {
            id: id.into(),
            ..Default::default()
        };
        save_repos(&ids.map(row)).unwrap();
        let receipt = |id: &str| crate::state::home::import_receipt(&home, id);
        for id in ids {
            fs::create_dir_all(receipt(id).parent().unwrap()).unwrap();
            let whole = serde_json::json!({ "bundle": "b", "done": [], "complete": id != "half" });
            fs::write(receipt(id), whole.to_string()).unwrap();
        }
        remove_repo("whole").unwrap();
        remove_repo("half").unwrap();
        assert!(!receipt("whole").parent().unwrap().exists());
        assert!(receipt("half").exists() && receipt("stays").exists());
    }

    /// **Archiving takes the GitHub tokens out of every box of the repo, stopped, running or
    /// refusing to stop, and says which box it could not take them from** (SKEIN-1667).
    ///
    /// What fails it: [`archive_repo`] not refreshing its boxes' tokens, or only the running ones
    /// (`acme-idle` keeps its file); the withdrawal run before the flag is written (the refresh
    /// sees the repo unarchived and mints); a box whose tokens could not be removed going unsaid.
    #[test]
    fn archiving_a_repo_takes_the_tokens_out_of_every_box_of_it() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let _warden = crate::testutil::no_warden();
        one_repo();
        let tokens = |name: &str| {
            crate::state::boxes::of_box(&crate::config::skein_home(), name).join("git-tokens")
        };
        for name in ["acme-idle", "acme-up", "acme-stuck"] {
            std::fs::create_dir_all(tokens(name).join("read")).unwrap();
            std::fs::write(tokens(name).join("acme%2Facme"), "skein-test-not-a-token").unwrap();
            std::fs::write(tokens(name).join("read/_any"), "skein-test-not-a-token").unwrap();
        }
        // One box whose token directory skein will not empty: a link, which it refuses to follow.
        let elsewhere = home.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::create_dir_all(crate::state::boxes::of_box(
            &crate::config::skein_home(),
            "acme-linked",
        ))
        .unwrap();
        std::os::unix::fs::symlink(&elsewhere, tokens("acme-linked")).unwrap();

        let boxes: Vec<String> = ["acme-idle", "acme-up", "acme-stuck", "acme-linked"]
            .map(String::from)
            .to_vec();
        let running = vec!["acme-up".to_string(), "acme-stuck".to_string()];
        let out = archive_repo("acme", &boxes, &running, |n| match n {
            "acme-stuck" => Err("no answer".into()),
            _ => Ok(()),
        })
        .unwrap();
        for name in ["acme-idle", "acme-up", "acme-stuck"] {
            assert_eq!(
                std::fs::read_dir(tokens(name)).unwrap().count(),
                0,
                "{name} still holds a token after its repo was archived"
            );
        }
        assert_eq!(out.warnings.len(), 2, "{:?}", out.warnings);
        assert!(out.warnings[0].starts_with("acme-stuck did not stop"));
        assert!(
            out.warnings[1].starts_with("acme-linked may still hold a GitHub token (")
                && out.warnings[1].contains("symbolic link")
                && out.warnings[1].ends_with("skein tries again within 20 minutes"),
            "{:?}",
            out.warnings
        );
    }

    /// **The card's field takes a branch, clears to the remote's default, and refuses what cannot
    /// be a branch** before writing anything.
    ///
    /// What would make it fail: a space or a leading `-` stored and later handed to
    /// `git ls-remote`/`git clone` (`refused`); or empty refused rather than clearing.
    #[test]
    fn a_repos_base_branch_is_set_cleared_and_refused_when_it_cannot_be_one() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        save_repos(&[Repo {
            id: "thing".into(),
            source: "https://example.com/thing.git".into(),
            store: "/s".into(),
            ..Default::default()
        }])
        .unwrap();

        assert_eq!(
            set_base_branch("thing", " feat/x ").unwrap().base_branch,
            "feat/x"
        );
        for bad in ["has space", "-x", "a..b", "x~1"] {
            assert!(set_base_branch("thing", bad).is_err(), "refused: {bad:?}");
        }
        assert_eq!(
            load_repos()[0].base_branch,
            "feat/x",
            "a refusal wrote nothing"
        );
        assert_eq!(set_base_branch("thing", "").unwrap().base_branch, "");
    }

    /// Two writers adding repos at once, and none of them vanishes.
    ///
    /// Worse here than for the settings: every mutation of this file is a read-modify-write over
    /// the whole list, so a lost update is a lost **repository** rather than a lost field. Adding
    /// one while another tab renames a second, and the new repo is simply not there — no error, no
    /// half-written file, just a registration that never happened.
    ///
    /// Counting, for the reason the settings test spells out: a version where each thread writes
    /// its own distinct thing passes against the unlocked code often enough to be useless.
    #[test]
    fn two_writers_adding_repos_lose_none_of_them() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        save_repos(&[]).unwrap();

        const EACH: usize = 60;
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let hands: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|who| {
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    for n in 0..EACH {
                        update_repos(|repos| {
                            repos.push(Repo {
                                id: format!("{who}{n}"),
                                source: String::new(),
                                store: String::new(),
                                plane_project: String::new(),
                                sync_connection: String::new(),
                                ..Default::default()
                            });
                            Ok(())
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for h in hands {
            h.join().unwrap();
        }

        let end = read_repos_uncached();
        assert_eq!(
            end.len(),
            EACH * 2,
            "repositories were lost between two writers"
        );
    }

    #[test]
    fn a_repo_refuses_a_project_no_uuid_can_be_read_from() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        save_repos(&[Repo {
            id: "web".into(),
            source: "/src/web".into(),
            store: dir.join("store").to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        }])
        .unwrap();
        assert!(set_repo_settings("web", Some("the backlog one"), None).is_err());
        assert_eq!(
            load_repos()[0].plane_project,
            "",
            "a refusal stores nothing"
        );
        // The URL is kept verbatim — the uuid is derived, so a board link stays possible.
        let url =
            "https://plane.example.net/acme/projects/1e2a3b4c-5d6e-4f70-8912-abcdefabcdef/issues";
        set_repo_settings("web", Some(url), None).unwrap();
        assert_eq!(load_repos()[0].plane_project, url);
        set_repo_settings("web", Some(""), None).unwrap();
        assert_eq!(load_repos()[0].plane_project, "", "empty clears it");
    }

    /// **Choosing a connection for a repo moved here answers the offer its page made**
    /// (SKEIN-1751, `Repo::tracker_gateway`): the gateway kept from the machine it left goes once
    /// a connection is chosen, and stays while the repo is set to none or only its project changes.
    /// What fails it: [`set_repo_settings`] leaving the gateway behind, so the page goes on
    /// offering a connection the repo already has, or clearing it on any save.
    #[test]
    fn a_connection_chosen_answers_a_moved_repos_offer() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir);
        crate::tracking::upsert_connection(Some("ours"), "ours", "https://plane.example", None)
            .unwrap();
        save_repos(&[Repo {
            id: "web".into(),
            store: dir.join("store").to_string_lossy().into_owned(),
            tracker_gateway: "https://elsewhere.example".into(),
            ..Default::default()
        }])
        .unwrap();
        set_repo_settings("web", None, Some("")).unwrap();
        assert_eq!(load_repos()[0].tracker_gateway, "https://elsewhere.example");
        let (repo, _) = set_repo_settings("web", None, Some("ours")).unwrap();
        assert_eq!(
            (repo.sync_connection.as_str(), repo.tracker_gateway.as_str()),
            ("ours", "")
        );
        assert_eq!(load_repos()[0].tracker_gateway, "");
    }

    /// **An unreadable `repos.json` is not an empty one, and a write must not turn it into one.**
    ///
    /// SKEIN-347. `add_repo` pushes one repo onto whatever the read handed it and writes the whole
    /// list back (`repos.push(repo.clone())`). A read that answered `T::default()` for a file that
    /// merely would not parse would have a single `skein add` against a corrupted list replace
    /// every other repo in it — store paths, tracker connections — with the one being added, and
    /// return Ok.
    ///
    /// The corruption is not invented for the test: a zero-length file is what a crash between
    /// `write_atomic`'s write and its rename leaves on ext4, and zero bytes are unparseable JSON.
    ///
    /// Asserted on the BYTES on disk rather than on the returned error, because the error is the
    /// nice half — the half that matters is that the file somebody's fleet is described by is still
    /// there afterwards.
    #[test]
    fn a_repo_list_skein_cannot_read_is_never_written_over_by_an_add() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let established = |id: &str| -> Repo {
            serde_json::from_value(serde_json::json!({
                "id": id,
                "source": format!("https://github.com/acme/{id}.git"),
                "source_tree": "",
                "store": format!("/store/{id}"),
            }))
            .unwrap()
        };
        save_repos(&[established("alpha"), established("beta")]).unwrap();

        // The crash artifact, exactly: present, zero-length, unparseable.
        let path = crate::state::home::repos(&crate::config::skein_home());
        std::fs::write(&path, b"").unwrap();

        let added = update_repos(|repos| {
            repos.push(established("gamma"));
            Ok(())
        });
        assert!(
            added.is_err(),
            "adding a repo over an unreadable list reported success"
        );
        let why = added.unwrap_err();
        assert!(
            why.contains("cannot read"),
            "the refusal has to say the list could not be read, not just that something failed: {why}"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"",
            "the unreadable repo list was replaced by the add"
        );

        // The same for a file that is present and holds something that is not this list at all —
        // half a JSON document, the other shape a torn write leaves.
        std::fs::write(&path, b"[{\"id\":\"alpha\"").unwrap();
        assert!(
            update_repos(|repos| {
                repos.push(established("gamma"));
                Ok(())
            })
            .is_err(),
            "a half-written repo list was accepted as an empty one"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[{\"id\":\"alpha\"",
            "the half-written repo list was replaced by the add"
        );
    }

    /// The other half of the same distinction: **a repo list nobody has written yet is empty, and
    /// that is a fact.**
    ///
    /// Written beside the refusal because the refusal is one line away from breaking every fresh
    /// install — `skein add` on a machine that has never had a repo reads a file that is not there,
    /// and if that were treated as unreadable nobody could ever add their first repo.
    #[test]
    fn a_repo_list_nobody_has_written_yet_still_takes_the_first_add() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        assert!(
            !crate::state::home::repos(&crate::config::skein_home()).exists(),
            "the fixture already has a repo list"
        );

        update_repos(|repos| {
            repos.push(
                serde_json::from_value(serde_json::json!({
                    "id": "first", "source": "", "source_tree": "", "store": "",
                }))
                .unwrap(),
            );
            Ok(())
        })
        .expect("the first repo of a fresh install could not be added");
        assert_eq!(
            load_repos().into_iter().map(|r| r.id).collect::<Vec<_>>(),
            vec!["first".to_string()]
        );
    }

    /// `save_repos` refuses too, because a whole-list save reaches the same file.
    ///
    /// `update_repos` is the locked path and the one `add_repo` takes; this is the unlocked shape
    /// beside it — read the list somewhere, change a field, `save_repos(&repos)`. A whole-list save
    /// must still not write a default over a file it could not read.
    #[test]
    fn saving_a_whole_repo_list_refuses_over_one_skein_cannot_read() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        std::fs::create_dir_all(home.as_ref() as &std::path::Path).unwrap();
        std::fs::write(
            crate::state::home::repos(&crate::config::skein_home()),
            b"not json at all",
        )
        .unwrap();

        let saved = save_repos(&[serde_json::from_value(serde_json::json!({
            "id": "whatever", "source": "", "source_tree": "", "store": "",
        }))
        .unwrap()]);
        assert!(
            saved.is_err(),
            "a whole-list save went over an unreadable file"
        );
        assert_eq!(
            std::fs::read_to_string(crate::state::home::repos(&crate::config::skein_home()))
                .unwrap(),
            "not json at all",
            "the unreadable repo list was replaced by a save"
        );
    }

    /// **Changing one repo's setting must not delete a repo somebody added while it ran.**
    ///
    /// A setter that reads the list, changes a field and calls `save_repos` takes the lock after the
    /// read, so everything another writer put down in between is written back out of a stale
    /// snapshot and gone. In production the snapshot can be a second staler still, because
    /// `load_repos` serves the micro-cache.
    ///
    /// **Not two racing threads and a hope**: the interleaving is *made*, so the test is arithmetic
    /// rather than timing. This thread holds the repo lock; the setter starts under it; the add
    /// happens with the lock still held; only then is it released. An unlocked setter reads the
    /// one-repo list and writes it back over the add, so `beta` is gone. The locked one blocks at
    /// `update_repos`, reads after the add, and keeps both.
    #[test]
    fn changing_a_setting_does_not_lose_a_repo_added_while_it_ran() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let established = |id: &str| -> Repo {
            serde_json::from_value(serde_json::json!({
                "id": id,
                "source": format!("https://github.com/acme/{id}.git"),
                "source_tree": "",
                "store": format!("/store/{id}"),
            }))
            .unwrap()
        };
        save_repos(&[established("alpha")]).unwrap();

        let switch = crate::state::locks::hold(&repos_lock(), || {
            let switch = std::thread::spawn(move || set_base_branch("alpha", "develop"));
            // Long enough that the unlocked shape has certainly taken its snapshot — it reads
            // before asking for any lock — while the locked one is still waiting on this thread.
            std::thread::sleep(std::time::Duration::from_millis(300));
            let mut repos = read_repos_or_why().unwrap();
            repos.push(established("beta"));
            write_repos(&repos).unwrap();
            Ok(switch)
        })
        .unwrap();
        switch
            .join()
            .unwrap()
            .expect("the switch itself failed, so it proves nothing about the add");

        let after = load_repos();
        let ids: Vec<&str> = after.iter().map(|r| r.id.as_str()).collect();
        assert!(
            ids.contains(&"beta"),
            "the repo added while the switch ran was written out of existence by it: {ids:?}"
        );
        assert!(
            after
                .iter()
                .find(|r| r.id == "alpha")
                .expect("alpha went missing")
                .base_branch
                == "develop",
            "the setting did not stick"
        );
    }
}

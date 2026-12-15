//! Adding a repo and bringing one up to date, and the one `gh` login skein still reads.

use super::*;

/// Every visiting repo's id starts with this: the repo skein records for a visiting box, which runs
/// another machine's job here. The job queue ranks such a repo's jobs after this machine's own
/// (`jobs::VISITING`), so no repo the person adds may take it.
pub const VISITING_PREFIX: &str = "visiting-";

/// Add a repo to skein: mirror its remote, provision its shared store, seed gh
/// auth, and record it in `repos.json`. Returns the stored `Repo`. This is the whole
/// `skein add <git-url>` flow; the box launch then needs nothing from the repo.
pub fn add_repo(source: &str, id: Option<&str>) -> Result<Repo, String> {
    add_repo_with_token(source, id, AddToken::None)
}

/// Which write token a repo being added is to use — the add dialog's choice (SKEIN-1231,
/// SKEIN-1599).
///
/// No `Debug`, on purpose: `Paste` holds a token, and a derived `Debug` is how a credential reaches
/// a log line.
#[derive(Clone, Copy)]
pub enum AddToken<'a> {
    /// Nothing chosen: the clone uses whatever skein would resolve for the repository anyway.
    None,
    /// A token pasted for this repository, to be stored as its own.
    Paste(&'a str),
    /// The stored credential with this id, to be ticked for this repository as well — a token
    /// entered once and reused, never pasted again.
    Credential(&'a str),
}

/// [`add_repo`], with the write token the person chose for this repository (SKEIN-1231,
/// SKEIN-1599): one they pasted, or one already stored.
///
/// **The token chosen is the one the clone uses, and it is saved only once that clone has worked.**
/// A pasted token used to be stored by the cockpit after the add returned, which meant the clone of
/// a private repository went out with no credential at all — a repository being added has none
/// stored — and was refused, and the token went with the failed add. So an add of a private
/// repository could never succeed. Now it reaches git through [`fleet_git_at_add`], and a token
/// GitHub turns down is never written anywhere: not `github-pats/`, not `github-pats.json`, not
/// `repos.json`.
///
/// * **Paste** saves it as this repository's own ([`crate::gitgate::store_repo_token`]), filed
///   under the id the repo card stores by, so a new token stored there later replaces it.
/// * **Credential** first asks GitHub whether that stored token can push to this repository
///   ([`crate::gitgate::shareable_token`]) and refuses if it cannot; then the clone uses it, and
///   only then is this repository ticked on it ([`crate::gitgate::share_credential`]) — one
///   token, one file, so replacing it later reaches every repo ticked on it. What that lets the
///   boxes of each repo do is said by the add dialog before the person confirms; see the doc on
///   [`crate::gitgate::WriteCredential`].
///
/// Either way the repo is recorded under the identity that holds the token it was added with
/// ([`Repo::identity`]). Added with none, it is given the one identity that can reach it, when
/// exactly one can ([`crate::gitgate::choose_identity`]); otherwise it has none, and
/// [`Repo::identity_note`] says why.
///
/// A token for a remote that is not on GitHub is refused before anything is written: skein files a
/// token under the GitHub repository it covers, and there is none to file this one under.
pub fn add_repo_with_token(
    source: &str,
    id: Option<&str>,
    token: AddToken,
) -> Result<Repo, String> {
    add_repo_with_token_with(source, id, token, &[])
}

/// [`add_repo_with_token`], with `git_env` added to the environment of the `git` that reaches the
/// remote: the clone, or the reach of a token over a mirror already on disk. Production passes
/// nothing. A test passes the git config it owns there, on the one `git` it means, rather than
/// setting it for the whole process, where every other test's `git` would read it too (SKEIN-1865).
fn add_repo_with_token_with(
    source: &str,
    id: Option<&str>,
    token: AddToken,
    git_env: &[(&str, &Path)],
) -> Result<Repo, String> {
    // Before anything is fetched or written, and again under the lock below, so a switch turned
    // off while the clone ran still refuses the record (`unless_holding` takes the same lock).
    if let Some(why) = crate::config::holds_refusal() {
        return Err(why);
    }
    let token = match token {
        AddToken::Paste(t) if t.trim().is_empty() => AddToken::None,
        AddToken::Credential(c) if c.trim().is_empty() => AddToken::None,
        chosen => chosen,
    };
    let id = id
        .map(|s| s.to_string())
        .unwrap_or_else(|| repo_id_from_source(source));
    if id.is_empty() {
        return Err(no_id_in_source(source));
    }
    // **This is the one place a repo id is ever minted**, so it is the one place the id has to be
    // checked — and everything that later joins an id onto a path (`mirror_path` here) reads it
    // back out of `repos.json` and is safe by that. The alternative, a guard at each join, is the shape that
    // left two review routes writing outside `~/.skein`.
    //
    // `POST /api/repos {"id": "../../x"}` wrote a bare git mirror at `<home>/repos/../../x/mirror`
    // before this line existed; reproduced against a running server, not reasoned.
    if !valid_name(&id) {
        return Err(repo_id_refusal(&id));
    }
    // **A visiting repo's prefix is skein's own** (SKEIN-1796): the job queue ranks a job after
    // every one of this machine's own when its repo id starts with it (`VISITING_PREFIX`), so a repo
    // of the person's named so would have its jobs wait behind everyone else's.
    if id.starts_with(VISITING_PREFIX) {
        return Err(format!(
            "{id:?} cannot be a repo id: ids starting with `{}` are kept for the boxes that run \
             another machine's jobs here, and a repo of yours named so would have its jobs wait \
             behind every other repo's. Pass `--id <name>` to choose another.",
            VISITING_PREFIX
        ));
    }
    let home = skein_home();
    // The repo's shared-data folder (its store), shared live across all the repo's boxes —
    // cross-box memory/mailbox/skills/statusline. Always skein's own, under its home, named `data`
    // and never `.claude` (SKEIN-1330, `docs/decisions/store-is-not-dot-claude.md`). There used to
    // be a `--store` that pointed a new repo at a store kept elsewhere; it went with the owner's
    // product review (SKEIN-1607), and a repo already registered that way keeps its store, because
    // everything that mounts one reads `Repo::store`. `ensure_store` is idempotent (adds the probe,
    // seeds only what's absent), so a store left by an earlier add of this id is adopted, not
    // clobbered.
    let store = home
        .join("repos")
        .join(&id)
        .join("store")
        .join(crate::kit::STORE_NAME);

    // **A repo is a remote, and a path is not one.** Adopting a local checkout is no longer
    // supported: skein runs inside the fleet sandbox, where no host checkout is reachable at all, so
    // a path-registered repo could not be fetched, could not seed the gitignored files that were its
    // only remaining reason to exist, and differed from a URL repo in nothing a box could observe.
    //
    // Refused rather than resolved. Reading `git remote get-url origin` out of the directory and
    // registering THAT would be skein silently substituting something for what a person typed — and
    // a `source` that disagreed with what its mirror fetches is exactly the state that took a repo's
    // fetch down while its clones went on working, invisibly, until somebody looked.
    if let Err(not) = registrable_source(source) {
        if let Unregistrable::Ssh(why) = not {
            return Err(why);
        }
        return Err(format!(
            "{source} is a path, and skein registers repos by remote. skein runs inside the fleet \
             sandbox and cannot reach a checkout on your machine, so a path-registered repo has \
             nothing to fetch from.\n  Give the remote instead — `git -C {source} remote get-url \
             origin` prints it."
        ));
    }
    let slug = match (token, crate::gitgate::slug_from_url(source)) {
        (AddToken::None, _) => String::new(),
        (_, Some(slug)) => slug,
        (_, None) => {
            return Err(format!(
                "{source} is not a GitHub repository, and skein files a write token under the \
                 GitHub repository it covers, so the token you chose would reach nothing.\n  \
                 Choose no token and add the repo again."
            ))
        }
    };
    // Before anything is written: the store and the mirror are both named by the id, so going on
    // would fetch this repository into the other one's mirror (SKEIN-1505).
    if let Some(why) = id_collision(&load_repos(), &id, source) {
        return Err(why);
    }
    // **A store the fleet would refuse to mount is refused here, before anything is written** —
    // the store, the mirror, `repos.json`. The mounter's rule is the one asked
    // (`fleet::volume_exposure`), not a copy of it (SKEIN-943, from when `--store` could name any
    // path). skein's own store is under `repos/`, which the fleet does mount, so it passes the
    // same question rather than being excused from it.
    if let Some(why) = store_refusal(&store, &id) {
        return Err(why);
    }
    ensure_store(&store)?;

    let mut repo = Repo {
        id: id.clone(),
        source: source.to_string(),
        store: store.to_string_lossy().into_owned(),
        // A repo skein has just been told about reads nothing on its own until somebody says so.
        // And it acts on nothing. Spelled out rather than defaulted, because `add` is the one place
        // a repo's starting state is DECIDED: everything else that builds a `Repo` is a fixture or
        // a file being read back. The rule for the whole feature — "I will toggle on when needed.
        // So no default" — is this line.
        // Never chosen: each box reads the kinds off its own checkout (`Repo::kinds`).
        kinds: None,
        // The remote's default until somebody names another on the repo card.
        base_branch: String::new(),
        plane_project: String::new(),
        // One connection ⇒ adopt it, so a single-tracker fleet needs no ceremony per repo. Two or
        // more ⇒ leave it unset: which backlog this repo belongs to is not skein's guess to make,
        // and a wrong one mints a real credential against the wrong Plane.
        sync_connection: match load_connections().as_slice() {
            [only] => only.id.clone(),
            _ => String::new(),
        },
        // Set below, once the token it is added with is saved: the identity holding that token;
        // or, added with none, the one identity that reaches it (SKEIN-1638).
        identity: None,
        identity_candidates: Vec::new(),
        identity_note: String::new(),
        // Only a repo that lives only on this machine has its identity for reading only.
        identity_reads_only: false,
        // A repo just added is in use: archiving is something the owner does to it later.
        archived: false,
        moving: None,
        arrival: None,
        // This add is of a remote. A repo with none is added by `add_machine_only_repo`.
        machine_only: false,
        copied_from: String::new(),
        // Off until the owner says its jobs may run on other machines (SKEIN-1743).
        jobs_may_leave: false,
        tracker_gateway: String::new(),
    };
    // Before registering it: a repo whose boxes cannot clone is a repo that looks added and does
    // not work, and the failure would surface later as a box that never starts. This is the one
    // clone that happens, where there used to be two.
    //
    // With a pasted token, this clone is the check that it reaches the repository. A mirror already
    // on disk — a repo removed and added again keeps its files — means no clone runs, so the remote
    // is asked directly instead: a token is never saved on the strength of a clone it took no part in.
    let given = match token {
        AddToken::None => None,
        AddToken::Paste(t) => Some((
            crate::secret::Secret::new(t),
            "the token you pasted".to_string(),
        )),
        AddToken::Credential(credential) => {
            Some(crate::gitgate::shareable_token(credential, &slug)?)
        }
    };
    let offered = given.as_ref().map(|(t, named)| (t, named.as_str()));
    if let Some(offered) = offered {
        if mirror_is_made(&mirror_path(&repo.id)) {
            reach_at_add(&repo, offered, git_env)?;
        }
    }
    let mirror = ensure_mirror_at_add(&repo, offered, true, git_env)?;
    drop(given);
    // A mirror kept from before (a repo removed and added again keeps its files) still fetches from
    // whatever it was pointed at, and for a repo registered by an SSH address that is an address
    // nothing fetches any more. `id_collision` has already said it is this same repository, so it
    // is pointed at what was typed (SKEIN-1671). A mirror this add just cloned already is.
    if origin_as_configured(&mirror).as_deref() != Some(source.trim()) {
        let mut set = Command::new("git");
        set.arg("-C")
            .arg(&mirror)
            .args(["remote", "set-url", "origin", source.trim()]);
        let out = bounded_output(&mut set, "git remote set-url", Duration::from_secs(10))?;
        if !out.status.success() {
            return Err(set_url_refusal(
                source,
                &id,
                &mirror,
                String::from_utf8_lossy(&out.stderr).trim(),
            ));
        }
    }
    let saved = match token {
        AddToken::None => Ok(None),
        AddToken::Paste(t) => crate::gitgate::store_repo_token_reaching(&slug, t).map(Some),
        AddToken::Credential(credential) => crate::gitgate::share_credential(credential, &slug)
            .map(|()| Some(credential.to_string())),
    };
    match saved {
        Ok(Some(credential)) => repo.identity = crate::gitgate::identity_of_credential(&credential),
        Ok(None) => {}
        Err(why) => {
            return Err(format!(
                "{source} was cloned, but the token could not be saved for it ({why}), so the \
                 repo was not added. Add it again: the clone is kept, so the retry is quick."
            ))
        }
    }
    // **Added with no token, it is given the identity that can reach it** (SKEIN-1638): exactly one
    // reaching it assigns it; several leave it with none and put the question to the owner
    // (`gitgate::identity_questions`, an Inbox row); none, or GitHub not answering, leave it with
    // none and say why. Asked outside the lock, since it asks GitHub, and only when a repository
    // re-added without a token has no identity of its own to keep.
    let kept = load_repos()
        .into_iter()
        .find(|r| r.id == id)
        .and_then(|r| r.identity);
    if repo.identity.is_none() && kept.is_none() {
        if let Some(slug) = crate::gitgate::slug_from_url(source) {
            match crate::gitgate::choose_identity(&slug) {
                crate::gitgate::IdentityChoice::One(chosen) => repo.identity = Some(chosen),
                crate::gitgate::IdentityChoice::Several { ids, why } => {
                    eprintln!("skein: {why}");
                    repo.identity_candidates = ids;
                    repo.identity_note = why;
                }
                crate::gitgate::IdentityChoice::Undecided(why) => {
                    eprintln!("skein: {why}");
                    repo.identity_note = why;
                }
            }
        }
    }
    update_repos(|repos| {
        if let Some(why) = crate::config::holds_refusal() {
            return Err(why);
        }
        // Again under the lock: another add may have taken the id during the clone.
        if let Some(why) = id_collision(repos, &id, source) {
            return Err(why);
        }
        // Re-added with no token, it keeps the identity it had.
        let mut repo = repo.clone();
        if repo.identity.is_none() {
            if let Some(had) = repos
                .iter()
                .find(|r| r.id == id)
                .and_then(|r| r.identity.clone())
            {
                repo.identity = Some(had);
                repo.identity_candidates.clear();
                repo.identity_note.clear();
            }
        }
        repos.retain(|r| r.id != id); // replace the same repo's entry, re-added
        repos.push(repo.clone());
        repos.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(repo.clone())
    })
}

/// Why a repo was refused for want of an id, and the two ways to give one (SKEIN-752). The add
/// dialog sends no id, so the address is the one it can fix; a command takes `--id` as well, and is
/// named only by its flag, since no shell the person has holds a `skein` (SKEIN-1939).
fn no_id_in_source(source: &str) -> String {
    let source = source.trim();
    format!(
        "skein names a repo after the last part of its address, and {source:?} has none to name \
         it by, so nothing was added.\n  Give the repository's own address, which ends in its \
         name (https://github.com/<owner>/<repo>.git), or, adding it from a command, name it \
         yourself with `--id <name>` (the add dialog names a repo after its address only)."
    )
}

/// A kept mirror that would not be pointed at the address typed (SKEIN-752). The command is the
/// one that failed, so running it shows git's reason in full and says when it is put right; the
/// add is then the same add again, which finds the mirror pointed where it should be.
fn set_url_refusal(source: &str, id: &str, mirror: &Path, git: &str) -> String {
    let source = source.trim();
    format!(
        "{source} could not be set as where {id}'s mirror fetches from ({git}), so the repo was \
         not added again. Nothing else was changed.\n  `git -C {} remote set-url origin {source}` \
         on the fleet is what failed; once it succeeds, add {id} again.",
        mirror.display()
    )
}

/// Why `add` must refuse this id, if it already names a **different** repository (SKEIN-1505).
///
/// The id defaults to the last path segment, so `owner-b/tools` after `owner-a/tools` asked for the
/// same id, and the second replaced the first while its store, memory and boxes stayed.
///
/// Re-adding the same repository stays allowed, however its URL is spelled. So does replacing an
/// entry registered from a path whose remote cannot be read: adding it again by URL is the way
/// forward the repo card gives it (SKEIN-812).
fn id_collision(repos: &[Repo], id: &str, source: &str) -> Option<String> {
    let held = repos.iter().find(|r| r.id == id)?;
    // A repo that lives only on this machine has no remote to compare, and its master copy is the
    // one place its history is kept: an add that took its id would use that copy as the new repo's
    // mirror and fetch another repository's branches into it (SKEIN-1660).
    if held.machine_only {
        return Some(format!(
            "the repo id {id:?} is already a repo that lives only on this machine, so adding \
             {source} under it would fetch into its master copy, the only copy of its history. \
             Nothing was changed.\n  It needs another id: from a command, `--id <id>` gives \
             one; the add dialog names a repo after its address and cannot."
        ));
    }
    // An SSH address held from before skein spoke only HTTPS is compared as its https form, so the
    // add that replaces it — what the `repairs` check asks of the owner — is the same repository.
    let theirs = repo_origin_url(held)
        .map(|url| match is_ssh_url(&url) {
            true => github_https_of_ssh(&url)
                .or_else(|| ssh_to_https(&url))
                .unwrap_or(url),
            false => url,
        })
        .filter(|url| registrable_source(url).is_ok())?;
    if same_remote(&theirs, source) {
        return None;
    }
    let suggested = crate::gitgate::slug_from_url(source)
        .map(|slug| slug.replace('/', "-"))
        .filter(|name| valid_name(name) && !repos.iter().any(|r| r.id == *name))
        .unwrap_or_else(|| "<id>".to_string());
    Some(format!(
        "the repo id {id:?} is already {theirs}, so adding {source} under it would replace that \
         repo and leave its store, memory and boxes pointing at the wrong one. Nothing was \
         changed.\n  It needs another id, such as {suggested}: from a command, `--id {suggested}` \
         gives it; the add dialog names a repo after its address and cannot."
    ))
}

/// Do these two URLs reach the same repository? By `owner/name` on GitHub, which ignores case, and
/// by host and path elsewhere, where a path's case is the host's to interpret.
fn same_remote(a: &str, b: &str) -> bool {
    use crate::gitgate::{same_repo, slug_from_url};
    if let (Some(a), Some(b)) = (slug_from_url(a), slug_from_url(b)) {
        return same_repo(&a, &b);
    }
    let place = |url: &str| {
        let url = url.trim().trim_end_matches('/');
        let url = url.strip_suffix(".git").unwrap_or(url);
        let rest = url.split_once("://").map_or(url, |(_, r)| r);
        let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
        rest.replacen(':', "/", 1)
    };
    place(a) == place(b)
}

/// Why `add` must refuse this store, if the fleet would decline to mount it. `None` when the fleet
/// would mount it, which skein's own store under `repos/` always is.
pub(super) fn store_refusal(store: &Path, id: &str) -> Option<String> {
    let path = store.to_string_lossy();
    let home = skein_home();
    let home = home.display();
    let relation = match crate::fleet::volume_exposure(&path)? {
        crate::fleet::VolumeExposure::Contains => "contains",
        crate::fleet::VolumeExposure::Inside => "is inside",
    };
    Some(format!(
        "{path} {relation} skein's own volume ({home}), and skein never mounts that into a box — a \
         box given it would read the API token, the GitHub credentials and every other box's \
         state. So this repo's boxes would come up with no store.\n  skein keeps a repo's store \
         at {home}/repos/{id}/store/data, which the fleet does mount; a store anywhere else is \
         not one skein can be adding."
    ))
}

/// The token `gh` is logged in with here, or `None` if it has none.
///
/// **The last resort of every GitHub credential skein resolves** (`gitgate::gh_login`). It was
/// extracted for the fleet-wide seeding as well; that seeding is deleted (docs/decisions/five-nouns-replace-the-primitives.md §13a's machine-global
/// secret store), so what is left is the final arm that only answers on a machine where somebody
/// has run `gh auth login`. Inside the fleet that is usually nobody.
///
/// **Bounded, and worth being last.** `gh` keeps its token in the system keyring on a modern Linux,
/// so this can unlock one. Every caller should try the sources that cost nothing first and reach
/// this only when they would otherwise have no credential at all.
pub fn gh_cli_token() -> Option<String> {
    let mut command = Command::new("gh");
    command.args(["auth", "token"]);
    let out = bounded_output(&mut command, "gh auth token", Duration::from_secs(15)).ok()?;
    if !out.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!token.is_empty()).then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repos::testkit::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// **A second repo with the same last segment is refused, and the first is untouched**
    /// (SKEIN-1505).
    ///
    /// What makes it fail: removing the `id_collision` call before the store is made. The add then
    /// goes on to scaffold `repos/tools` and fails at the clone instead. Planted and watched.
    #[test]
    fn a_second_repo_with_the_same_last_segment_is_refused_and_the_first_kept() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let first = Repo {
            id: "tools".into(),
            source: "https://127.0.0.1:1/owner-a/tools.git".into(),
            store: home.join("kept-store").to_string_lossy().into_owned(),
            ..Repo::default()
        };
        save_repos(std::slice::from_ref(&first)).unwrap();
        let before = std::fs::read(crate::state::home::repos(&home)).unwrap();

        let second = "https://127.0.0.1:1/owner-b/tools.git";
        let why = add_repo(second, None).expect_err("the id belongs to another repo");
        assert!(
            why.contains(&first.source) && why.contains(second) && why.contains("--id <id>"),
            "the refusal does not name both repos and a way to choose an id: {why}"
        );
        assert_eq!(
            std::fs::read(crate::state::home::repos(&home)).unwrap(),
            before,
            "the registry changed"
        );
        assert!(
            !home.join("repos/tools").exists(),
            "the refused add wrote a store or a mirror under the first repo's id"
        );
    }

    /// **A repo id starting with the visiting prefix is refused, with nothing written**
    /// (SKEIN-1796): its jobs would rank as another machine's. Asked for outright, and derived from
    /// a remote whose name has the prefix.
    ///
    /// What makes it fail: removing the prefix check in `add_repo_with_token`. The add then goes on
    /// to scaffold `repos/visiting-tools` and fails at the clone with another sentence. Planted and
    /// watched.
    #[test]
    fn a_repo_id_with_the_visiting_prefix_is_refused() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        for (source, id) in [
            (
                "https://127.0.0.1:1/owner/tools.git",
                Some("visiting-tools"),
            ),
            ("https://127.0.0.1:1/owner/visiting-tools.git", None),
        ] {
            let why = add_repo(source, id).expect_err("the visiting prefix is skein's own");
            assert!(
                why.contains("\"visiting-tools\" cannot be a repo id")
                    && why.contains("another machine's jobs")
                    && why.contains("--id <name>"),
                "the refusal does not say why or how to choose another: {why}"
            );
            assert!(
                !home.join("repos/visiting-tools").exists(),
                "the refused add wrote a store or a mirror"
            );
        }
        assert!(load_repos().is_empty(), "the registry changed");
    }

    /// **A repo refused for want of an id, or for a kept mirror git would not repoint, says what to
    /// do next, in full** (SKEIN-752). The add dialog sends no id, so the address is the fix it can
    /// make; `skein add` takes `--id` too; and the repoint is the command that failed, run by hand.
    /// What would make it fail: either sentence going back to "could not derive a repo id — pass
    /// one explicitly" or to no step at all, or `add_repo` refusing an address with no last part
    /// with any other words, or after writing anything.
    #[test]
    fn a_repo_with_no_id_or_an_unpointable_mirror_says_what_to_do_next() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let source = "https://127.0.0.1:1/owner/.git";
        assert_eq!(
            add_repo(source, None).unwrap_err(),
            "skein names a repo after the last part of its address, and \
             \"https://127.0.0.1:1/owner/.git\" has none to name it by, so nothing was added.\n  \
             Give the repository's own address, which ends in its name \
             (https://github.com/<owner>/<repo>.git), or, adding it from a command, name it \
             yourself with `--id <name>` (the add dialog names a repo after its address only)."
        );
        assert!(load_repos().is_empty(), "the registry changed");
        assert_eq!(
            set_url_refusal(
                " https://github.com/acme/tools.git ",
                "tools",
                Path::new("/m/tools/mirror"),
                "error: could not lock config file"
            ),
            "https://github.com/acme/tools.git could not be set as where tools's mirror fetches \
             from (error: could not lock config file), so the repo was not added again. Nothing \
             else was changed.\n  `git -C /m/tools/mirror remote set-url origin \
             https://github.com/acme/tools.git` on the fleet is what failed; once it succeeds, \
             add tools again."
        );
    }

    /// **Only a different repository collides.** Fails if `same_remote` compares the strings as
    /// typed (the respelled rows), or if `id_collision` refuses an entry with no readable remote,
    /// which would close the re-add a path-registered repo is told to do.
    #[test]
    fn the_same_repo_respelled_and_a_path_entry_can_be_added_again() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let held = |source: &str| {
            vec![Repo {
                id: "tools".into(),
                source: source.into(),
                ..Repo::default()
            }]
        };
        for (was, now) in [
            (
                "https://github.com/acme/tools.git",
                "https://github.com/acme/tools",
            ),
            (
                "https://github.com/acme/tools.git",
                "git@github.com:Acme/Tools.git",
            ),
            // Held from before skein spoke only HTTPS, and added again by https, which is what the
            // `repairs` check tells the owner to do (SKEIN-1671).
            (
                "git@gitlab.example:acme/tools.git",
                "https://gitlab.example/acme/tools",
            ),
            (
                "git@github.com:acme/tools.git",
                "https://github.com/acme/tools.git",
            ),
        ] {
            assert_eq!(
                id_collision(&held(was), "tools", now),
                None,
                "{was} / {now}"
            );
        }
        assert_eq!(
            id_collision(
                &held("/Users/me/code/tools"),
                "tools",
                "https://github.com/acme/tools"
            ),
            None,
            "a path entry could not be replaced by its URL"
        );
        for (was, now) in [
            (
                "https://github.com/a/tools.git",
                "https://github.com/b/tools.git",
            ),
            (
                "https://gitlab.example/a/tools",
                "https://gitlab.example/A/tools",
            ),
            // An SSH address held is still a repository: another one may not take its id.
            (
                "git@gitlab.example:a/tools.git",
                "https://gitlab.example/b/tools",
            ),
        ] {
            assert!(
                id_collision(&held(was), "tools", now).is_some(),
                "{was} / {now}"
            );
        }
        let why = id_collision(
            &held("https://github.com/a/tools.git"),
            "tools",
            "https://github.com/b/tools.git",
        )
        .unwrap();
        assert!(why.contains("--id b-tools"), "no id to copy: {why}");
        assert_eq!(
            id_collision(
                &held("https://github.com/a/x"),
                "other",
                "https://github.com/b/x"
            ),
            None
        );
    }

    /// **A repo is a remote, and a path is refused rather than resolved.**
    ///
    /// skein runs inside the fleet sandbox, where no checkout on the host is reachable — so a
    /// path-registered repo has nothing to fetch from, cannot seed the gitignored files that were
    /// its last remaining purpose, and differs from a URL repo in nothing a box can observe.
    ///
    /// Refused and NOT resolved. Reading `git remote get-url origin` out of the directory and
    /// registering that would be skein silently substituting something for what a person typed, and
    /// a `source` disagreeing with what its mirror fetches is the exact state that took a repo's
    /// fetch down while its clones went on working — invisible until somebody looked (2026-08-30).
    ///
    /// The message has to carry the way forward, or it is a refusal a person cannot act on.
    #[test]
    fn a_repo_registered_from_a_path_is_refused_and_told_what_to_pass_instead() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let checkout = tempdir();
        origin_repo(&checkout);

        let why = add_repo(&checkout.to_string_lossy(), Some("proj"))
            .expect_err("a path must not register");
        assert!(
            why.contains("registers repos by remote") && why.contains("remote get-url origin"),
            "the refusal does not say what to pass instead, so it cannot be acted on: {why}"
        );
        assert!(
            load_repos().is_empty(),
            "the repo was refused and registered anyway"
        );

        // An SSH address is refused in `registrable_source`'s own sentence, not worded as a path
        // (SKEIN-1671), and before anything is cloned or written.
        let why = add_repo("git@github.com:acme/thing.git", Some("thing"))
            .expect_err("skein speaks only HTTPS to git hosts");
        assert!(
            why.contains("Use https://github.com/acme/thing.git instead")
                && !why.contains("registers repos by remote"),
            "{why}"
        );
        assert!(load_repos().is_empty() && !mirror_path("thing").exists());

        // Non-vacuity, WITHOUT touching the network: a URL gets past the path check and fails
        // later, at the clone. What matters is which check rejected it — a bare `is_err()` here
        // would pass just as well if `add_repo` refused everything.
        let later = add_repo("https://github.com/acme/thing.git", Some("thing"))
            .expect_err("no such repository exists to clone");
        assert!(
            !later.contains("registers repos by remote"),
            "a URL was rejected by the path check, so the refusal above proves nothing: {later}"
        );
    }

    /// **A repo left on an SSH address off GitHub is moved by adding it again by https, and its kept
    /// mirror then fetches from what was typed** (SKEIN-1671).
    ///
    /// The migration cannot carry such a repo over, and the `repairs` check tells the owner to add
    /// it again. No network: the mirror is already on disk, so the add clones nothing.
    ///
    /// What would make this fail: `id_collision` refusing the held SSH address as some other
    /// repository, or the kept mirror left pointing at the SSH address, which nothing fetches.
    #[test]
    fn a_repo_left_on_ssh_is_moved_by_adding_it_again_by_https() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let ssh = "ssh://git@gitlab.example.com/acme/tools";
        let mirror = mirror_path("tools");
        fs::create_dir_all(&mirror).unwrap();
        crate::repos::testkit::git(&mirror, &["init", "--bare", "-q"]);
        crate::repos::testkit::git(&mirror, &["remote", "add", "origin", ssh]);
        save_repos(&[Repo {
            id: "tools".into(),
            source: ssh.into(),
            ..Repo::default()
        }])
        .unwrap();

        let https = "https://gitlab.example.com/acme/tools.git";
        let repo = add_repo(https, Some("tools")).expect("the same repository, by https");
        assert_eq!(repo.source, https);
        assert_eq!(
            origin_as_configured(&mirror).as_deref(),
            Some(https),
            "the kept mirror still fetches from its SSH address"
        );
        assert_eq!(load_repos().len(), 1);
    }

    /// **skein's own default store is under the volume and is NOT refused** — the one store a
    /// repo can be added with since `--store` went (SKEIN-1607).
    ///
    /// It gets past the guard and fails later, at the clone of an address that answers nothing,
    /// and the proof it got past it is that the store was scaffolded: `ensure_store` runs after the
    /// guard and before the clone. Flipping `exposure_among` to refuse everything under the volume
    /// (dropping the `repos/`/`boxes/` exception) fails the assertion here.
    #[test]
    fn the_default_store_is_accepted() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let source = "https://127.0.0.1:1/thing.git";

        let why = add_repo(source, Some("thing"))
            .expect_err("nothing answers at that address, so the clone fails");
        assert!(
            !why.contains("skein's own volume") && home.join("repos/thing/store/data").is_dir(),
            "skein's default store was refused, or not scaffolded: {why}"
        );
    }

    /// **Nothing in this tree writes a machine-global secret**, and that is the deletion, not a
    /// tidy-up.
    ///
    /// `ensure_gh_secret` ran `sbx secret set -g github -t <token>` once per *machine*. Two things
    /// were wrong with it and only one is obvious: the token rode in on argv, readable from the
    /// host's process table (`github`'s `--config -` document exists to close exactly that), and the
    /// store it wrote to belonged to the machine rather than to the fleet — so two fleets on one
    /// host shared one credential, which docs/decisions/five-nouns-replace-the-primitives.md §13a is the decision to stop.
    ///
    /// Asserted over the source because the property is an ABSENCE, and an absence has no call to
    /// observe. Same instrument, and the same reason, as `deployment`'s "decided by one variable and
    /// nothing else". `#[cfg(test)]` bodies are cut first: a fixture may spell the command it is
    /// standing in for.
    ///
    /// **The scan asserts on itself.** A matcher that read nothing, or that had been pointed at an
    /// empty directory, would pass by having nothing to compare — so the control is a string this
    /// module really does still contain: `fn gh_cli_token`, the one read of the host's `gh` login
    /// left here. It was `gh_secret_seeded` until that reader went with the fleet scope
    /// (SKEIN-1643), having had no caller since.
    #[test]
    fn skein_no_longer_writes_a_secret_that_belongs_to_the_machine_rather_than_the_fleet() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut read = 0usize;
        let mut control = false;
        let mut offenders: Vec<String> = Vec::new();
        let mut walk = vec![root.clone()];
        while let Some(dir) = walk.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let body = std::fs::read_to_string(&path).unwrap_or_default();
                // Production only. The test module below is where a fake `sbx` is allowed to spell
                // the very command this forbids.
                let production: String = body
                    .lines()
                    .take_while(|l| !l.starts_with("#[cfg(test)]"))
                    .collect::<Vec<_>>()
                    .join("\n");
                read += 1;
                if production.contains("fn gh_cli_token") {
                    control = true;
                }
                // Code, not prose. Both halves matter and the second was learned here: the first
                // run of this matched five files, every one of them a doc comment SAYING the
                // command is gone — including this one, which had spelled its own needle. That is
                // `tools/residue-check.py`'s rule ("nothing in this file may spell what it looks
                // for") one level down, so the needle is built at run time from fragments.
                let argv_shape = format!("{q}secret{q}, {q}set{q}", q = '"');
                for line in production.lines() {
                    if line.trim_start().starts_with("//") {
                        continue;
                    }
                    if line.contains(&argv_shape) {
                        offenders.push(format!("{}: {}", path.display(), line.trim()));
                    }
                }
            }
        }
        assert!(
            read > 20 && control,
            "the scan read {read} files and {} find its own control, so it proves nothing",
            match control {
                true => "did",
                false => "did not",
            }
        );
        assert!(
            offenders.is_empty(),
            "the machine-global secret store is back, and with it two fleets on one host sharing \
             one token (docs/decisions/five-nouns-replace-the-primitives.md §13a): {}",
            offenders.join("; ")
        );
    }

    /// The token the private host below lets in. `skein-test-` so it is visibly no credential.
    const LET_IN: &str = "skein-test-private-token";

    /// Standard base64, for the one `Authorization: Basic` header the host below expects. There is
    /// no base64 crate in this tree, and the host has to compare what git sends with something.
    fn base64(bytes: &[u8]) -> String {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
            for i in 0..4 {
                out.push(match i <= chunk.len() {
                    true => ABC[(n >> (18 - 6 * i) & 63) as usize] as char,
                    false => '=',
                });
            }
        }
        out
    }

    /// A private GitHub repository `acme/private`, on loopback: git's dumb-HTTP protocol served out
    /// of a bare repo, refusing every request that does not carry [`LET_IN`] with a 401 — which is
    /// what makes git ask its credential helper, exactly as it does against github.com.
    ///
    /// Reached through `https://github.com/acme/private.git`, because skein only ever offers a
    /// token to a remote it can key to a GitHub repository (`fleet_git`). A global git config
    /// rewrites that URL to this host, so git — and therefore skein's own helper — sees the real
    /// shape of the request, and nothing leaves the machine. System config is switched off so a
    /// helper configured on the machine running the tests cannot answer in skein's place.
    ///
    /// Both reach git through [`PrivateGitHub::add`], on the `git` that reaches the remote, and
    /// never through the process's environment: set there, every other test's `git` read this
    /// config, `insteadOf` and all, for as long as this one held it (SKEIN-1865).
    fn private_github(home: &Path, env: &mut crate::testutil::EnvPins) -> PrivateGitHub {
        use std::io::{Read as _, Write as _};
        let work = home.join("upstream-work");
        origin_repo(&work);
        let bare = home.join("upstream.git");
        git(
            home,
            &[
                "clone",
                "--bare",
                "-q",
                &work.to_string_lossy(),
                &bare.to_string_lossy(),
            ],
        );
        git(&bare, &["update-server-info"]);
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected = format!(
            "Basic {}",
            base64(format!("x-access-token:{LET_IN}").as_bytes())
        );
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut asked = Vec::new();
                let mut buf = [0u8; 4096];
                while !asked.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => asked.extend_from_slice(&buf[..n]),
                    }
                }
                let asked = String::from_utf8_lossy(&asked).to_string();
                let path = asked.split_whitespace().nth(1).unwrap_or("/").to_string();
                let authorised = asked.lines().any(|l| {
                    l.to_ascii_lowercase().starts_with("authorization:")
                        && l[14..].trim() == expected
                });
                let rel = path
                    .split('?')
                    .next()
                    .unwrap_or("")
                    .trim_start_matches("/acme/private.git/");
                let file = bare.join(rel);
                let body = match (authorised, rel.contains("..")) {
                    (true, false) => fs::read(&file).ok(),
                    _ => None,
                };
                let head = match (authorised, &body) {
                    (false, _) => "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\n".to_string(),
                    (true, None) => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n".to_string(),
                    (true, Some(b)) => format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n", b.len()),
                };
                let _ = stream.write_all(format!("{head}Connection: close\r\n\r\n").as_bytes());
                if let Some(b) = body {
                    let _ = stream.write_all(&b);
                }
            }
        });
        let config = home.join("gitconfig");
        fs::write(
            &config,
            format!("[url \"http://127.0.0.1:{port}/\"]\n\tinsteadOf = https://github.com/\n"),
        )
        .unwrap();
        // A pasted token is asked what else it can push to before it is saved
        // (`gitgate::reach_beyond`). Nothing listens here, so that asks nobody, and the test that
        // wants GitHub to answer points this at its own stub.
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        env.set("NO_PROXY", "127.0.0.1")
            .set("no_proxy", "127.0.0.1");
        for proxy in [
            "http_proxy",
            "https_proxy",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "all_proxy",
        ] {
            env.unset(proxy);
        }
        PrivateGitHub { config }
    }

    /// The repository [`private_github`] serves, and the git config that reaches it.
    struct PrivateGitHub {
        config: PathBuf,
    }

    impl PrivateGitHub {
        /// `add_repo_with_token` of `https://github.com/acme/private.git`, with this stub's config
        /// handed to the `git` that reaches it, and no system config.
        fn add(&self, id: Option<&str>, token: AddToken) -> Result<Repo, String> {
            add_repo_with_token_with(
                "https://github.com/acme/private.git",
                id,
                token,
                &[
                    ("GIT_CONFIG_GLOBAL", &self.config),
                    ("GIT_CONFIG_SYSTEM", Path::new("/dev/null")),
                ],
            )
        }
    }

    /// Every file under `github-pats/`, which is where a token would be if one had been saved.
    fn stored_token_files(home: &Path) -> usize {
        fs::read_dir(home.join("private/github-pats"))
            .map(|d| d.count())
            .unwrap_or(0)
    }

    /// **A private repository is added with the token pasted for it, and only a token that reached
    /// it is saved** (SKEIN-1231).
    ///
    /// The owner's report: adding a private repo from the cockpit failed every time. The dialog
    /// stored its token only after the add returned, so the clone went out with no credential, was
    /// refused, and took the token down with it.
    ///
    /// What fails each assertion, planted and watched:
    ///   * the clone not given the pasted token (`clone_mirror` passing `None` to
    ///     `fleet_git_at_add` — the old state, where the token was stored only after the clone)
    ///     fails "the refusal does not say whose token was refused": skein reports sending nothing,
    ///     because the pasted token never reached git;
    ///   * the credential written before the clone rather than after fails "a token GitHub turned
    ///     down was saved";
    ///   * `git_refusal` without its add branch fails "the refusal does not name the next step".
    #[test]
    fn a_private_repo_is_added_with_the_token_pasted_for_it_and_no_other_is_saved() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);
        let github = private_github(&home, &mut env);

        // No token: refused, and told what to do on the screen they are on.
        let why = github
            .add(Some("private"), AddToken::None)
            .expect_err("a private repository was cloned with no token");
        assert!(
            why.contains(
                "Give one of your identities a fine-grained token that covers acme/private, with \
                 Contents read and write, under Settings → GitHub identities, and add it again."
            ),
            "the refusal does not name the next step: {why}"
        );
        assert!(load_repos().is_empty(), "a failed add was registered");

        // A token the repository does not let in: refused, and nothing of it kept anywhere.
        let wrong = "skein-test-token-for-some-other-repo";
        let why = github
            .add(Some("private"), AddToken::Paste(wrong))
            .expect_err("a token the repository refuses was accepted");
        assert!(
            why.contains("turned down the token you pasted") && why.contains("nothing was saved"),
            "the refusal does not say whose token was refused: {why}"
        );
        assert!(
            !why.contains(wrong),
            "the refusal carries the token's bytes: {why}"
        );
        assert!(
            crate::gitgate::write_credentials().is_empty() && stored_token_files(&home) == 0,
            "a token GitHub turned down was saved"
        );
        assert!(load_repos().is_empty(), "a failed add was registered");

        // The retry, over what the two failures left behind (`repos/private/` with its store and
        // the mirror lock): the add works, with the token the person pasted.
        let repo = github
            .add(Some("private"), AddToken::Paste(LET_IN))
            .unwrap_or_else(|why| panic!("the pasted token was not the one the clone used: {why}"));
        assert_eq!(repo.id, "private");
        assert!(mirror_is_made(&mirror_path("private")));
        assert_eq!(
            load_repos().len(),
            1,
            "the add worked and was not registered"
        );
        let (credential, token) = crate::gitgate::credential_for("acme/private")
            .expect("the token that cloned the repo was not saved for it");
        assert_eq!(
            (
                credential.id.as_str(),
                credential.repos.as_slice(),
                token.expose()
            ),
            (
                "acme-private",
                ["acme/private".to_string()].as_slice(),
                LET_IN
            ),
            "saved under another id or repository than the card would use, or not the pasted token"
        );
    }

    /// **A repo removed and added again is not a way round the check** (SKEIN-1231).
    ///
    /// `remove_repo` leaves the mirror on disk, so the add that follows runs no clone — and a token
    /// saved then would never have been shown to the remote. Deleting the `reach_at_add` call in
    /// `add_repo_with_token` is the change that fails "saved without reaching the remote".
    #[test]
    fn a_token_pasted_over_a_mirror_already_on_disk_is_still_shown_to_the_remote() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);
        let github = private_github(&home, &mut env);

        github
            .add(Some("private"), AddToken::Paste(LET_IN))
            .unwrap();
        remove_repo("private").unwrap();
        crate::gitgate::remove_write_credential("acme-private").unwrap();
        assert!(
            mirror_is_made(&mirror_path("private")),
            "the fixture needs the mirror kept"
        );

        let wrong = "skein-test-token-for-some-other-repo";
        let why = github
            .add(Some("private"), AddToken::Paste(wrong))
            .expect_err("a token saved without reaching the remote");
        assert!(why.contains("turned down the token you pasted"), "{why}");
        assert!(
            !why.contains(wrong),
            "the refusal carries the token's bytes: {why}"
        );
        assert!(
            crate::gitgate::write_credentials().is_empty() && stored_token_files(&home) == 0,
            "a token saved without reaching the remote"
        );
        assert!(load_repos().is_empty());
    }

    /// **A token for a remote that is not on GitHub is refused before anything is written**: it has
    /// no GitHub repository to be filed under. Deleting the `slug_from_url` refusal fails the first
    /// assertion, with the clone's error where this one should be.
    #[test]
    fn a_token_for_a_remote_not_on_github_is_refused_before_anything_is_written() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let why = add_repo_with_token(
            "https://127.0.0.1:1/thing.git",
            Some("thing"),
            AddToken::Paste("skein-test-t"),
        )
        .expect_err("a token for a non-GitHub remote was taken");
        assert!(
            why.contains("is not a GitHub repository") && why.contains("Choose no token"),
            "{why}"
        );
        assert!(
            !home.join("repos/thing").exists() && stored_token_files(&home) == 0,
            "a refused add wrote something"
        );
    }

    /// A GitHub API on loopback answering every request with `body` — where a share's push check
    /// goes, so no token leaves the machine.
    fn github_answering(body: &'static str) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: \
                         {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    /// **A repo added with the token another repo has shares that token, and leaves it safely**
    /// (SKEIN-1231, the owner's "Allow sharing, with a warning").
    ///
    /// `acme/first`'s token is the one the private host lets in. Sharing it with `acme/private`:
    ///   * when GitHub says it cannot push there, is refused before anything is cloned or saved —
    ///     dropping the `shareable_token` call from `add_repo_with_token` (cloning with the stored
    ///     token unchecked) fails "shared although GitHub said it cannot push";
    ///   * when it can, clones with it and adds `acme/private` to that one entry — saving through
    ///     `store_repo_token` instead (a copy) fails "a share must be one entry and one file";
    ///   * removing the repo afterwards takes only its coverage — `remove_repo` without its
    ///     `release_shared_coverage` fails "the removed repo still has the shared token", and one
    ///     that forgot the whole credential fails "acme/first lost its token".
    #[test]
    fn a_repo_added_with_another_repos_token_shares_it_and_leaves_it_safely() {
        let _g = env_lock();
        let _hold = crate::github::HoldClear::new();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);
        let github = private_github(&home, &mut env);
        let first = crate::gitgate::store_repo_token("acme/first", LET_IN).unwrap();

        env.set(
            "SKEIN_GITHUB_API",
            github_answering(r#"{"permissions":{"push":false}}"#),
        );
        let why = github
            .add(Some("private"), AddToken::Credential(&first))
            .expect_err("shared although GitHub said it cannot push");
        if !crate::testutil::pinned_refusal(
            &why,
            &["the token acme/first uses cannot push to acme/private"],
            &[crate::testutil::NO_CURL],
            "a token GitHub says cannot push is not shared at add",
        ) {
            return;
        }
        assert!(
            !why.contains(LET_IN),
            "the refusal carries the token: {why}"
        );
        assert!(
            !mirror_is_made(&mirror_path("private")) && load_repos().is_empty(),
            "a refused share cloned or registered the repo"
        );
        assert!(crate::gitgate::credential_for("acme/private").is_none());

        env.set(
            "SKEIN_GITHUB_API",
            github_answering(r#"{"permissions":{"push":true}}"#),
        );
        github
            .add(Some("private"), AddToken::Credential(&first))
            .unwrap_or_else(|why| panic!("the shared token did not add the repo: {why}"));
        let (c, token) = crate::gitgate::credential_for("acme/private")
            .expect("the repo was added and does not have the shared token");
        let listed = crate::gitgate::write_credentials();
        assert_eq!(
            (
                c.id.as_str(),
                token.expose(),
                listed.len(),
                stored_token_files(&home)
            ),
            (first.as_str(), LET_IN, 1, 1),
            "a share must be one entry and one file"
        );
        assert!(c.shared && c.repos == ["acme/first", "acme/private"]);
        // Recorded under the identity holding the token it was added with (SKEIN-1599). What fails
        // it: `add_repo_with_token` not setting `Repo::identity` from the saved credential.
        let recorded = load_repos().into_iter().find(|r| r.id == "private");
        assert_eq!(
            recorded.and_then(|r| r.identity),
            crate::gitgate::identity_of_credential(&first),
            "the repo was not recorded under its token's identity"
        );
        assert!(crate::gitgate::identity_of_credential(&first).is_some());

        remove_repo("private").unwrap();
        assert!(
            crate::gitgate::credential_for("acme/private").is_none(),
            "the removed repo still has the shared token"
        );
        let (_, token) =
            crate::gitgate::credential_for("acme/first").expect("acme/first lost its token");
        assert_eq!(token.expose(), LET_IN);
        assert_eq!(stored_token_files(&home), 1);
    }

    /// **A repository added with no token is given the one identity that reaches it, and when two
    /// do it is given neither and the owner is asked** (SKEIN-1638).
    ///
    /// Each identity here holds a token ticked for `acme/private` that the private host lets in, so
    /// the clone works and the reach is a tick. What fails it: `add_repo_with_token` not asking
    /// `gitgate::choose_identity` (the first add has no identity); choosing the first that reaches
    /// (the second add is given one); not keeping who reached it (`identity_questions` is empty).
    #[test]
    fn a_repo_added_without_a_token_is_given_the_identity_that_reaches_it_or_the_owner_is_asked() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);
        let github = private_github(&home, &mut env);
        let identities = |which: &[(&str, &str)]| {
            fs::create_dir_all(home.join("private/github-pats")).unwrap();
            let file = crate::gitgate::Identities {
                identities: which
                    .iter()
                    .map(|(id, name)| {
                        let token = format!("{id}-tok");
                        crate::secret::write(
                            &home.join("private/github-pats").join(&token),
                            &crate::secret::Secret::new(LET_IN),
                        )
                        .unwrap();
                        crate::gitgate::Identity {
                            id: id.to_string(),
                            name: name.to_string(),
                            credentials: vec![crate::gitgate::WriteCredential {
                                id: token.clone(),
                                label: token,
                                repos: vec!["acme/private".into()],
                                ..Default::default()
                            }],
                            ..Default::default()
                        }
                    })
                    .collect(),
            };
            fs::write(
                crate::state::home::identities(&home),
                serde_json::to_string(&file).unwrap(),
            )
            .unwrap();
        };

        identities(&[("work", "Work")]);
        let repo = github
            .add(Some("private"), AddToken::None)
            .unwrap_or_else(|why| panic!("the add failed: {why}"));
        assert_eq!(repo.identity.as_deref(), Some("work"), "{repo:?}");
        assert_eq!(load_repos()[0].identity.as_deref(), Some("work"));

        // Forgotten, and added again when two identities reach it.
        save_repos(&[]).unwrap();
        identities(&[("work", "Work"), ("home", "Home")]);
        let repo = github
            .add(Some("private"), AddToken::None)
            .unwrap_or_else(|why| panic!("the add failed: {why}"));
        assert_eq!(repo.identity, None, "one of two was chosen: {repo:?}");
        assert_eq!(repo.identity_candidates, ["work", "home"]);
        let asked = crate::gitgate::identity_questions();
        assert!(
            asked.len() == 1
                && asked[0].contains("Work and Home")
                && asked[0].contains("acme/private"),
            "{asked:?}"
        );
    }
}

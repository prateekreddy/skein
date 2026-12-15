//! What may be registered as a repo's upstream, where a repo pushes to, the id a source
//! derives, and the heads-up a push path earns.

use super::*;

/// May this string be **registered** as a repo's upstream?
///
/// A narrower question than [`is_git_url`], and deliberately a separate function rather than a
/// tightening of it: `is_git_url` also answers "what does this mirror fetch from" about repos
/// already on disk ([`repo_origin_url`], [`clone_mirror`]), and narrowing it there would change how
/// an existing fleet reads itself. This one is only ever asked about a string a person or an HTTP
/// body just handed us, which is the only place a new answer can arrive.
///
/// **A scheme is required, where `is_git_url` also accepts anything ending in `.git`.** That suffix
/// is a filename convention, not a transport, and two things get in through it:
///
/// * `ext::sh -c '…' .git`, which git runs as a shell command. Blocked by git's own protocol
///   allow-list at its default setting — and only there: with `protocol.ext.allow = always` in the
///   host's git config, the exact argv this module builds executed the command. Measured on git
///   2.53.0, not reasoned. A default in somebody else's program is not skein's boundary.
/// * `/home/you/private.git`, a path — which the refusal in [`add_repo`] says in as many words is
///   not a remote, while `is_git_url` was letting it through. Reproduced against a running server:
///   a bare repo outside `~/.skein` was cloned into the fleet's volume, where every box of that
///   repo can read it.
///
/// A leading `-` is refused for the third reason: `source` reaches `git clone` as an argument, and
/// argv has no way to tell an option from a value that begins with one.
///
/// **An SSH address is refused too, and in its own words** (SKEIN-1671, owner 2026-12-11): skein
/// speaks only HTTPS to git hosts (`docs/decisions/https-only.md`). The sentence is made here and
/// nowhere else, so `skein add`, the add dialog of either page and a one-time copy all say the same
/// thing; what a caller words for itself is only [`Unregistrable::NotARemote`], because what to give
/// instead of a path depends on where it was typed.
pub(crate) fn registrable_source(source: &str) -> Result<(), Unregistrable> {
    let source = source.trim();
    if source.starts_with('-') {
        return Err(Unregistrable::NotARemote);
    }
    if source.starts_with("https://") || source.starts_with("http://") {
        return Ok(());
    }
    if source.starts_with("ssh://") || (source.starts_with("git@") && source.contains(':')) {
        return Err(Unregistrable::Ssh(ssh_refusal(source)));
    }
    Err(Unregistrable::NotARemote)
}

/// Why [`registrable_source`] said no.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unregistrable {
    /// An SSH address, and the sentence that refuses it, which every add path shows as it is.
    Ssh(String),
    /// Not a remote at all: a path, an option, a scheme skein does not clone. The caller says it.
    NotARemote,
}

/// The refusal of an SSH address: what skein speaks instead, and the address to give.
fn ssh_refusal(source: &str) -> String {
    match github_https_of_ssh(source) {
        Some(https) => format!(
            "{source} is an SSH address, and skein speaks only HTTPS to git hosts: it fetches and \
             its boxes push with the repository's token, which only travels over HTTPS. Use \
             {https} instead."
        ),
        None => format!(
            "{source} is an SSH address, and skein speaks only HTTPS to git hosts, so a remote \
             not on GitHub must be given by its https:// address too{}.",
            match ssh_to_https(source) {
                Some(guess) => format!(" (on most hosts, {guess})"),
                None => String::new(),
            }
        ),
    }
}

/// `https://github.com/owner/name.git` for a GitHub SSH address (`git@github.com:owner/name`,
/// `ssh://git@github.com/owner/name`, with or without `.git`), or `None` for anything else.
///
/// The host is checked here rather than left to [`crate::gitgate::slug_from_url`], which also
/// reads `host/name` off a host with no dot in it as a bare `owner/name`.
pub(crate) fn github_https_of_ssh(url: &str) -> Option<String> {
    let url = url.trim();
    if !is_ssh_url(url) || !host_of(url).is_some_and(|h| h.eq_ignore_ascii_case("github.com")) {
        return None;
    }
    crate::gitgate::slug_from_url(url).map(|slug| format!("https://github.com/{slug}.git"))
}

/// Does this string name a git remote at all?
///
/// The broad question, asked about repos already on disk — what a mirror fetches from, what a box
/// pushes to. [`registrable_source`] is the narrow one asked of a string somebody has just typed,
/// and the difference between them is written out there.
pub(crate) fn is_git_url(source: &str) -> bool {
    source.starts_with("http://")
        || source.starts_with("https://")
        || source.starts_with("git@")
        || source.starts_with("ssh://")
        || source.ends_with(".git")
}

/// Is this an SSH git remote (`git@host:…` / `ssh://…`)? skein speaks only HTTPS to git hosts, so
/// this is asked to refuse one ([`registrable_source`]), to move one ([`migrate_ssh_sources`]) and
/// to say what is true of one a repo still has ([`remote_warning`]); nothing fetches or pushes
/// over it.
pub(crate) fn is_ssh_url(s: &str) -> bool {
    s.starts_with("git@") || s.starts_with("ssh://")
}

/// Where this repo lives **upstream** — the repository a box pushes to.
///
/// `source` first, because [`add_repo`] refuses anything that is not a remote, so for every repo
/// registered since that refusal it is the answer.
///
/// The mirror's `origin` is the fallback, and it is there for the entries that predate the refusal:
/// a `repos.json` written when a local path could still be registered has a path in `source`, and
/// that repo's mirror has since been repointed at the remote it really fetches from. Taken **only
/// when it is a git URL**, so a mirror still pointing at a checkout answers `None` rather than
/// telling a box to push into a path on the host — which is the whole distinction this function
/// exists to keep.
///
/// **`None` is not a quiet degradation, which is why the order matters** (SKEIN-468). It used to
/// ask the checkout *first*, which was right on a host and wrong in the fleet, where the checkout
/// is the one thing that is never there: `git -C <missing dir>` exits 128 and this returned `None`.
/// [`crate::fleet::clone_script`] emits no `git remote set-url origin` for an empty upstream, so
/// the box's `origin` stayed the bare mirror — which does not even refuse a push, it accepts it
/// into a repository nobody pulls from — and [`crate::gitgate::repo_slug`] found no slug, so that
/// box got no write token either. Four of nine repos on a live fleet were in exactly that state.
pub fn repo_origin_url(repo: &Repo) -> Option<String> {
    // A repo that lives only on this machine pushes to its master copy, and that is answered from
    // skein's record and never from a repository's config: every box of the repo can write the
    // master copy's, and an `origin` added there must not become where the repo's boxes push or
    // what token they get. A path, so no caller that asks for a GitHub slug finds one in it.
    if repo.machine_only {
        return Some(master_path(&repo.id).to_string_lossy().into_owned());
    }
    if is_git_url(&repo.source) {
        return Some(repo.source.trim().to_string());
    }
    let mirror = mirror_path(&repo.id);
    // Read, never made: this is a question about a repo, and a caller asking it has not asked for a
    // 300-second clone. A repo with no mirror yet simply has no second answer.
    if mirror_is_made(&mirror) {
        if let Some(url) =
            remote_origin_url(&mirror.to_string_lossy()).filter(|url| is_git_url(url))
        {
            return Some(url);
        }
    }
    // There was a third source here — the user's own checkout — and it is gone with local-path
    // repos. The two above are the whole answer now, and both are things skein owns.
    None
}

/// The `origin` URL of the git directory at `dir`, if any. Works on a bare mirror and on a checkout.
pub(crate) fn remote_origin_url(work: &str) -> Option<String> {
    let mut command = Command::new("git");
    command.args(["-C", work, "remote", "get-url", "origin"]);
    let out = bounded_output(&mut command, "git remote", Duration::from_secs(5)).ok()?;
    if !out.status.success() {
        return None;
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!url.is_empty()).then_some(url)
}

/// The `origin` URL **as written in** the git directory at `dir`, with no `insteadOf` applied.
///
/// [`remote_origin_url`] asks `git remote get-url`, which answers with every `insteadOf` rewrite of
/// the config it reads already applied, so a mirror whose `origin` is an SSH address reads as
/// HTTPS on a machine whose gitconfig rewrites it. The move to HTTPS has to see what is stored.
pub(crate) fn origin_as_configured(dir: &Path) -> Option<String> {
    origin_as_configured_with(dir, &[])
}

/// [`origin_as_configured`], with `git_env` added to the environment of the `git` it asks.
/// Production passes nothing; see [`migrate_ssh_sources_with`].
fn origin_as_configured_with(dir: &Path, git_env: &[(&str, &Path)]) -> Option<String> {
    let mut command = Command::new("git");
    command
        .envs(git_env.iter().copied())
        .arg("-C")
        .arg(dir)
        .args(["config", "--local", "--get", "remote.origin.url"]);
    let out = bounded_output(&mut command, "git config", Duration::from_secs(5)).ok()?;
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !url.is_empty()).then_some(url)
}

/// A heads-up about a managed repo's push path, surfaced by `skein add` + the cockpit so it's known
/// up-front (not an error). Two cases warn: a repo with **no `origin` remote** — a box can't push or
/// open a PR until one exists; and an **SSH `origin`**, which only a repo registered before skein
/// spoke only HTTPS can still have (SKEIN-1708). A box pushes over HTTPS with the repo's token, and
/// its own agent socket is covered (SKEIN-1643), so `ssh-add` is never the fix: a GitHub one
/// is fetched and pushed at its https address all the same, and skein neither fetches any other nor
/// sets up a way for a box to push it.
/// `None` for an HTTPS origin (the no-setup happy path; a URL clone always lands here).
pub fn remote_warning(repo: &Repo) -> Option<String> {
    // Where the advice is typed matters, so it names the place a person can actually change: the
    // mirror, which is on the volume and reachable from wherever skein runs.
    //
    // It used to name a repo's recorded checkout instead, and a checkout that is not *there* was
    // neither case (SKEIN-472): it read as "no origin" and told the reader to run
    // `git remote add origin` in a directory the fleet cannot open — advice that cannot be
    // followed, and which hid the one place that can be.
    // Nothing to warn about for a repo that lives only on this machine: it has no remote on
    // purpose, and its boxes push to its master copy.
    if repo.machine_only {
        return None;
    }
    let where_to_fix = mirror_path(&repo.id).to_string_lossy().into_owned();
    let work = &where_to_fix;
    let Some(url) = repo_origin_url(repo) else {
        return Some(format!(
            "this repo has no `origin` remote — a box can't push or open a PR until one exists. Add it on the host:  git -C {work} remote add origin <url>  (HTTPS needs no setup)."
        ));
    };
    if !is_ssh_url(&url) {
        return None;
    }
    // The address skein and its boxes use instead: fleet-side git and every box's gitconfig
    // rewrite a GitHub SSH address to this one, so the repo's token is what reaches it.
    let id = &repo.id;
    Some(match github_https_of_ssh(&url) {
        Some(https) => format!(
            "origin is an SSH address ({url}). skein speaks only HTTPS to git hosts, so this repo is \
             fetched and its boxes push at {https}, with the repo's token; there is nothing to set \
             up, and `ssh-add` changes nothing."
        ),
        None => format!(
            "origin is an SSH address ({url}) on a host that is not GitHub, and skein speaks only \
             HTTPS to git hosts, so skein does not fetch it and sets up no way for a box to push it. \
             Add {id} again by its https:// address, pasted as the Git URL in Add a repo."
        ),
    })
}

/// Best-effort `git@github.com:org/repo.git` / `ssh://git@host/org/repo.git` → `https://host/org/repo.git`.
/// Returns `None` for shapes we don't recognise (caller just omits the suggestion).
pub(crate) fn ssh_to_https(url: &str) -> Option<String> {
    if let Some(rest) = url.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        return Some(format!("https://{host}/{path}"));
    }
    if let Some(rest) = url.strip_prefix("ssh://") {
        let rest = rest.strip_prefix("git@").unwrap_or(rest);
        return Some(format!("https://{rest}"));
    }
    None
}

/// What [`migrate_ssh_sources`] did: the repos it moved to HTTPS, and the ones it could not.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SshMove {
    /// `id → https address`, one per repo moved.
    pub moved: Vec<String>,
    /// Repos with an SSH address that is not GitHub's, which nothing can carry over.
    pub left: Vec<SshLeft>,
}

/// A repo [`migrate_ssh_sources`] could not move, and what it was registered as when it tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshLeft {
    pub id: String,
    /// `source` as `repos.json` held it. The health line clears once it changes, which is what
    /// adding the repo again by its https address does.
    pub source: String,
    /// The SSH address itself: `source`, or the mirror's `origin` for an entry registered by path.
    pub url: String,
}

/// **The move to HTTPS of every repo registered by an SSH address** (SKEIN-1671), run once at each
/// server start, beside the move to identities.
///
/// skein speaks only HTTPS to git hosts (`docs/decisions/https-only.md`), and a repo registered
/// before that has `git@github.com:o/n` or `ssh://git@github.com/o/n` in `repos.json` and on its
/// mirror's `origin`. Both are rewritten to `https://github.com/o/n.git`, so the mirror is fetched
/// with the repo's token. A no-op once nothing is left to move, which is what makes running it at
/// every start the same as running it once.
///
/// An SSH address on another host cannot be carried over: skein has no credential for it over
/// HTTPS and cannot tell whether that host serves the same repository there. The record is left as
/// it is, nothing fetches it any more (fleet-side git refuses the ssh transport), and it is
/// returned in [`SshMove::left`] for the `repairs` check to put in front of the owner.
///
/// Box checkouts are not touched: their origin stays whatever it was cloned with, and every box's
/// gitconfig already rewrites a GitHub SSH address to HTTPS (`src/box-session.sh`, `insteadOf`).
pub fn migrate_ssh_sources() -> Result<SshMove, String> {
    migrate_ssh_sources_with(&[])
}

/// [`migrate_ssh_sources`], with `git_env` added to the environment of every `git` it runs on a
/// mirror. Production passes nothing. A test passes the git config it owns there, on the `git` it
/// means, rather than setting it for the whole process, where every other test's `git` would read
/// it too (SKEIN-1865).
fn migrate_ssh_sources_with(git_env: &[(&str, &Path)]) -> Result<SshMove, String> {
    let mut done = update_repos(|repos| {
        let mut done = SshMove::default();
        for r in repos
            .iter_mut()
            .filter(|r| !r.machine_only && is_ssh_url(r.source.trim()))
        {
            let url = r.source.trim().to_string();
            match github_https_of_ssh(&url) {
                Some(https) => {
                    done.moved.push(format!("{} → {https}", r.id));
                    r.source = https;
                }
                None => done.left.push(SshLeft {
                    id: r.id.clone(),
                    source: r.source.clone(),
                    url,
                }),
            }
        }
        Ok(done)
    })?;
    // Then each mirror's `origin`, which is what a fetch actually reads: the `source` just rewritten,
    // and an entry registered by path whose mirror was pointed at an SSH remote.
    for r in load_repos().iter().filter(|r| !r.machine_only) {
        let mirror = mirror_path(&r.id);
        if !mirror_is_made(&mirror) {
            continue;
        }
        let Some(origin) = origin_as_configured_with(&mirror, git_env).filter(|u| is_ssh_url(u))
        else {
            continue;
        };
        match github_https_of_ssh(&origin) {
            Some(https) => {
                let mut set = Command::new("git");
                set.envs(git_env.iter().copied())
                    .arg("-C")
                    .arg(&mirror)
                    .args(["remote", "set-url", "origin", &https]);
                let out = bounded_output(&mut set, "git remote set-url", Duration::from_secs(10))?;
                if !out.status.success() {
                    return Err(format!(
                        "pointing {}'s mirror at {https}: {}",
                        r.id,
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
                let line = format!("{} → {https}", r.id);
                if !done.moved.contains(&line) {
                    done.moved.push(line);
                }
            }
            None if !done.left.iter().any(|l| l.id == r.id) => done.left.push(SshLeft {
                id: r.id.clone(),
                source: r.source.clone(),
                url: origin,
            }),
            None => {}
        }
    }
    Ok(done)
}

/// Derive a repo id from a source: the last path/URL component, minus a trailing `.git`.
pub(crate) fn repo_id_from_source(source: &str) -> String {
    let last = source
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or(source);
    last.strip_suffix(".git").unwrap_or(last).to_string()
}

/// Why an id was refused, in words that fit the id that was actually refused.
///
/// Its own function so the sentence can be tested; [`add_repo`] is the only caller and reaching it
/// means mirroring a remote, which is not a thing a unit test should need to do to check wording.
///
/// **A leading dot is the case the general sentence cannot explain.** That sentence lists the
/// permitted characters and `.` is one of them, so a reader refused for `.github` would go looking
/// for a character that is not the problem. And `.github` is not a strange thing to type: it is a
/// convention GitHub itself defines, and [`repo_id_from_source`] takes the last path segment.
///
/// The refusal belongs at the id rather than at the box because [`box_name`] is
/// `<repo-id>-<slug(branch)>` — a dotted id mints a dotted box name in the FLEET ROOT, where
/// `.skein` is, and where everything that tells a box from the substrate drops a dotted entry
/// (SKEIN-742). Refusing it later would mean refusing it after the mirror had been cloned.
pub(super) fn repo_id_refusal(id: &str) -> String {
    let why = match id.starts_with('.') {
        true => {
            "a repo id starting with a dot would name boxes starting with a dot, and skein \
             cannot tell those apart from its own substrate directory. Pass `--id <name>` to \
             choose one"
        }
        false => {
            "a repo id is a directory name, so it may hold only letters, digits, `.`, `_` and \
             `-`, and may not begin with `-`"
        }
    };
    format!("{id:?} cannot be a repo id: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `.github` is an ordinary repository name, and the id derived from it is refused — with a
    /// sentence that says why, because the character-class sentence would not.
    ///
    /// This case is reachable without anybody doing anything strange: `org/.github` is a
    /// convention GitHub itself defines. [`repo_id_from_source`] takes the last path segment, so
    /// the id it mints is `.github`, and [`box_name`] would then mint `.github-main` — a box in
    /// the fleet root beginning with a dot, which is what `util::valid_name` refuses since
    /// SKEIN-742 and what everything telling a box from the substrate drops.
    ///
    /// **What would make this fail**: deriving the refusal from the character class alone, which
    /// is what it did before — that sentence lists `.` as permitted and would leave the reader
    /// looking for a character that is not the problem.
    #[test]
    fn a_dot_github_repo_is_refused_by_a_sentence_that_names_the_reason() {
        let id = repo_id_from_source("https://github.com/acme/.github.git");
        assert_eq!(id, ".github", "the id GitHub's own convention mints");
        assert!(
            !crate::util::valid_name(&id),
            "if this is accepted, `box_name` mints `.github-main` in the fleet root and the \
             substrate filters swallow it"
        );
        let said = repo_id_refusal(&id);
        assert!(
            said.contains("`--id <name>`"),
            "the refusal does not say how to get past it: {said}"
        );
        assert!(
            !said.contains("may hold only letters"),
            "the refusal fell back to the character-class sentence, which lists `.` as \
             permitted — so it names a cause that is not the cause: {said}"
        );
        // And the general sentence is still what an actually-illegal character gets.
        assert!(
            repo_id_refusal("a b").contains("may hold only letters"),
            "a space is a character-class problem and should be told so"
        );
    }

    #[test]
    fn repo_id_and_url_detection() {
        assert_eq!(
            repo_id_from_source("https://github.com/acme/gadget-demo.git"),
            "gadget-demo"
        );
        assert_eq!(
            repo_id_from_source("git@github.com:org/My-Repo.git"),
            "My-Repo"
        );
        assert_eq!(repo_id_from_source("/Users/you/work/thing/"), "thing");
        assert!(is_git_url("https://github.com/x/y.git"));
        assert!(is_git_url("git@github.com:x/y.git"));
        assert!(is_git_url("ssh://git@host/x.git"));
        assert!(!is_git_url("/Users/you/work/thing"));
    }

    /// **What may be registered as an upstream, and what a `.git` suffix is not.**
    ///
    /// [`is_git_url`] answers "does this look like a git URL" and is asked about repos already on
    /// disk; [`registrable_source`] answers "may a request put this in `repos.json`", which is a
    /// question about a string somebody just typed. The two differ on the `.git` suffix, and the
    /// difference is the whole point of the second function existing.
    ///
    /// Both halves are here. The refusals prove nothing on their own — a gate that refused
    /// everything would satisfy them — so the shapes skein actually clones are asserted accepted:
    /// HTTPS and HTTP, and nothing else since skein stopped speaking SSH (SKEIN-1671).
    #[test]
    fn only_a_real_remote_may_be_registered_as_a_repos_upstream() {
        for good in [
            "https://github.com/x/y.git",
            "http://internal.example/x/y.git",
            "https://github.com/x/y",
        ] {
            assert_eq!(
                registrable_source(good),
                Ok(()),
                "{good} is a remote skein clones"
            );
        }
        let not_a_remote = |s: &str| registrable_source(s) == Err(Unregistrable::NotARemote);

        // `ext::` is git's shell-command transport. Its default protocol policy refuses it, which
        // is git's decision and not skein's — with `protocol.ext.allow = always` in the host's git
        // config, the argv `clone_mirror` builds ran the command (git 2.53.0, measured).
        assert!(not_a_remote("ext::sh -c touch% /tmp/x% #.git"));
        // A path is not a remote — the refusal in `add_repo` says so in as many words, and this is
        // what makes that true. `is_git_url` accepted it, and the API cloned a bare repo from
        // outside `~/.skein` into the fleet's volume.
        assert!(not_a_remote("/home/agent/private.git"));
        assert!(not_a_remote("../../elsewhere.git"));
        // Anything argv would read as an option, whatever follows it.
        assert!(not_a_remote("--upload-pack=touch /tmp/x"));
        assert!(not_a_remote("-uwhatever https://github.com/x/y.git"));
        // `git@` without a host separator is not the scp-like form; it is a filename.
        assert!(not_a_remote("git@thing.git"));
    }

    /// **An SSH address is refused in a sentence that names the https one to give instead**
    /// (SKEIN-1671), and a GitHub one is named exactly.
    ///
    /// What would make this fail: `registrable_source` accepting `ssh://` or `git@host:` again,
    /// reporting it as [`Unregistrable::NotARemote`] (each add path would then word it as a path),
    /// the GitHub sentence losing the https address, or the other host's sentence claiming one.
    #[test]
    fn an_ssh_address_is_refused_with_the_https_one_to_use() {
        let ssh = |s: &str| match registrable_source(s) {
            Err(Unregistrable::Ssh(why)) => why,
            other => panic!("{s} was not refused as an SSH address: {other:?}"),
        };
        for github in [
            "git@github.com:acme/thing.git",
            "git@github.com:acme/thing",
            "ssh://git@github.com/acme/thing",
            "ssh://git@github.com/acme/thing.git",
        ] {
            let why = ssh(github);
            assert!(
                why.contains("skein speaks only HTTPS")
                    && why.contains("Use https://github.com/acme/thing.git instead"),
                "{why}"
            );
        }
        let why = ssh("ssh://git@gitlab.example.com/acme/tools.git");
        assert!(
            why.contains("a remote not on GitHub must be given by its https:// address")
                && !why.contains("github.com"),
            "{why}"
        );
        assert!(ssh("git@gitlab.example.com:acme/tools.git").contains("https://"));
        // GitHub's host is checked, not guessed from the slug parser, which reads a dotless host as
        // an owner.
        assert_eq!(github_https_of_ssh("ssh://git@host/x.git"), None);
        assert_eq!(
            github_https_of_ssh("https://github.com/acme/thing.git"),
            None
        );
    }

    /// **What `skein add` and the add dialog say about an SSH origin is what is true since
    /// SKEIN-1643** (SKEIN-1708): a box's own agent socket is covered, so `ssh-add` is never the
    /// fix. A GitHub one is fetched and pushed at its https address with the repo's token; skein
    /// neither fetches any other nor sets up a way to push it, and the way out is to add it again
    /// by https.
    ///
    /// What would make this fail: the old sentence about the forwarded agent coming back, or the
    /// two cases being told the same thing.
    #[test]
    fn an_ssh_origin_is_told_what_is_true_now() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let repo = |id: &str, source: &str| -> Repo {
            serde_json::from_value(serde_json::json!({
                "id": id, "source": source, "store": home.join("s").to_string_lossy(),
            }))
            .unwrap()
        };
        // Each sentence in full, so a word changed in either is a word somebody chose to change.
        assert_eq!(
            remote_warning(&repo("thing", "git@github.com:acme/thing.git")).unwrap(),
            "origin is an SSH address (git@github.com:acme/thing.git). skein speaks only HTTPS to \
             git hosts, so this repo is fetched and its boxes push at \
             https://github.com/acme/thing.git, with the repo's token; there is nothing to set up, \
             and `ssh-add` changes nothing."
        );
        let said =
            remote_warning(&repo("tools", "ssh://git@gitlab.example.com/acme/tools")).unwrap();
        assert_eq!(
            said,
            "origin is an SSH address (ssh://git@gitlab.example.com/acme/tools) on a host that is \
             not GitHub, and skein speaks only HTTPS to git hosts, so skein does not fetch it and \
             sets up no way for a box to push it. Add tools again by its https:// address, pasted \
             as the Git URL in Add a repo."
        );
        for said in [
            remote_warning(&repo("thing", "git@github.com:acme/thing.git")).unwrap(),
            said,
        ] {
            assert!(
                !said.contains("forwarded SSH agent") && !said.contains("run `ssh-add`"),
                "{said}"
            );
        }
        assert_eq!(
            remote_warning(&repo("web", "https://github.com/acme/web.git")),
            None
        );
    }

    /// **A `repos.json` holding SSH addresses is moved to HTTPS once, at start** (SKEIN-1671).
    ///
    /// Real git, a real `repos.json` and real mirrors: a GitHub repo registered by its SSH address
    /// with a mirror whose `origin` is that address, a repo registered by path whose mirror points at
    /// GitHub over SSH, and a repo on another host. The first two are moved in the record and on the
    /// mirror; the third is left, and said; a second run finds nothing to do.
    ///
    /// What would make this fail: the record not rewritten, the mirror's `origin` not rewritten
    /// (a fetch would still read the SSH address), a path entry's mirror missed, the other host
    /// rewritten to a guess, a second run moving something again, or the stored `origin` read with
    /// `insteadOf` applied (`remote get-url` in [`origin_as_configured_with`]): that reads the path
    /// entry's mirror as HTTPS already, and "old" goes missing from what was moved.
    #[test]
    fn a_repos_json_holding_ssh_addresses_is_moved_to_https_once() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        // A machine whose own config rewrites GitHub's SSH addresses to HTTPS, as a box's does:
        // `get-url` would answer HTTPS there whatever is stored. Handed to the `git` the migration
        // runs, never set for the process, where every other test's `git` would read it too
        // (SKEIN-1865).
        let gitconfig = home.join("gitconfig");
        fs::write(
            &gitconfig,
            "[url \"https://github.com/\"]\n\tinsteadOf = git@github.com:\n\t\
             insteadOf = ssh://git@github.com/\n",
        )
        .unwrap();
        let git_env: &[(&str, &Path)] = &[
            ("GIT_CONFIG_GLOBAL", &gitconfig),
            ("GIT_CONFIG_SYSTEM", Path::new("/dev/null")),
        ];
        let mirror_with_origin = |id: &str, origin: &str| {
            let mirror = mirror_path(id);
            fs::create_dir_all(&mirror).unwrap();
            crate::repos::testkit::git(&mirror, &["init", "--bare", "-q"]);
            crate::repos::testkit::git(&mirror, &["remote", "add", "origin", origin]);
        };
        let store = home.join("s").to_string_lossy().into_owned();
        let path = home.join("old-checkout").to_string_lossy().into_owned();
        fs::write(
            crate::state::home::repos(&home),
            serde_json::to_string(&serde_json::json!([
                { "id": "thing", "source": "git@github.com:acme/thing.git", "store": store },
                { "id": "old", "source": path, "store": store },
                { "id": "tools", "source": "ssh://git@gitlab.example.com/acme/tools", "store": store },
                { "id": "web", "source": "https://github.com/acme/web.git", "store": store },
            ]))
            .unwrap(),
        )
        .unwrap();
        mirror_with_origin("thing", "git@github.com:acme/thing.git");
        mirror_with_origin("old", "ssh://git@github.com/acme/old");

        let done = migrate_ssh_sources_with(git_env).unwrap();
        assert_eq!(
            done.moved,
            vec![
                "thing → https://github.com/acme/thing.git".to_string(),
                "old → https://github.com/acme/old.git".to_string(),
            ]
        );
        assert_eq!(
            done.left,
            vec![SshLeft {
                id: "tools".into(),
                source: "ssh://git@gitlab.example.com/acme/tools".into(),
                url: "ssh://git@gitlab.example.com/acme/tools".into(),
            }]
        );
        let sources: Vec<(String, String)> =
            load_repos().into_iter().map(|r| (r.id, r.source)).collect();
        assert!(sources.contains(&("thing".into(), "https://github.com/acme/thing.git".into())));
        assert!(
            sources.contains(&("old".into(), path.clone())),
            "a path entry's record is its own"
        );
        assert!(sources.contains(&(
            "tools".into(),
            "ssh://git@gitlab.example.com/acme/tools".into()
        )));
        for (id, https) in [
            ("thing", "https://github.com/acme/thing.git"),
            ("old", "https://github.com/acme/old.git"),
        ] {
            assert_eq!(
                origin_as_configured(&mirror_path(id)).as_deref(),
                Some(https),
                "{id}'s mirror still fetches from its SSH address"
            );
        }

        let again = migrate_ssh_sources_with(git_env).unwrap();
        assert!(again.moved.is_empty(), "moved twice: {again:?}");
        assert_eq!(
            again.left.len(),
            1,
            "the other host is said at every start until re-added"
        );
    }

    #[test]
    fn ssh_url_detection_and_https_conversion() {
        assert!(is_ssh_url("git@github.com:org/repo.git"));
        assert!(is_ssh_url("ssh://git@github.com/org/repo.git"));
        assert!(!is_ssh_url("https://github.com/org/repo.git"));
        assert_eq!(
            ssh_to_https("git@github.com:org/repo.git").as_deref(),
            Some("https://github.com/org/repo.git")
        );
        assert_eq!(
            ssh_to_https("ssh://git@gitlab.com/org/repo.git").as_deref(),
            Some("https://gitlab.com/org/repo.git")
        );
        assert_eq!(host_of("git@github.com:org/repo.git"), Some("github.com"));
        assert_eq!(
            host_of("ssh://git@gitlab.com/org/repo.git"),
            Some("gitlab.com")
        );
    }
}

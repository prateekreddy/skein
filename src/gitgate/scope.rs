//! Which repository a box writes, what credential it holds, and the scoping state the health line
//! reports.

use super::*;

// Every box is scoped to its own repository's identity. There was a switch here — a fleet default
// (`scope_git_to_repo`) and a per-box override (`declared/<box>/git-scope`) — and with it off a box
// kept the sandbox proxy, the account-wide `GH_TOKEN` and the forwarded ssh-agent. The owner removed
// it on 2026-12-10 (SKEIN-1643): a box of a repository with no GitHub identity gets no GitHub access
// at all until the owner chooses one, and the Inbox asks ([`identity_questions`]).

/// Is this a box of a repo that lives only on this machine (`Repo::machine_only`) that has no
/// GitHub identity to act as: none given on its page, or one skein no longer has? Such a box is
/// given no GitHub token, of any kind, by any path. One given an identity acts as it
/// ([`box_own_identity`], SKEIN-1605).
pub(super) fn box_lives_only_here_with_no_identity(box_name: &str) -> bool {
    crate::repos::repo_for_box(box_name).is_some_and(|r| r.machine_only)
        && !matches!(box_own_identity(box_name), RepoIdentity::Assigned(_))
}

/// The GitHub repository a managed repo maps to, as `owner/name` — the one answer to that question.
///
/// `repo.source` settles it, because [`crate::repos::add_repo`] refuses anything that is not a
/// remote. The fallback through [`crate::repos::repo_origin_url`] is for entries that predate that
/// refusal: a repo registered from a local path has a filesystem path in `source`, which
/// [`slug_from_url`] rejects on purpose, and its remote survives on its mirror's `origin`.
///
/// That fallback is not a nicety. Being registered by path said nothing about whether a repo had a
/// GitHub remote — skein's own was registered that way and its origin is
/// `git@github.com:owner/name` — so reading only `source` called a perfectly ordinary GitHub repo
/// "not GitHub", and since the launcher unsets the account `GH_TOKEN` and covers the ssh-agent for
/// *every* box, a repo that got no token of its own was left with no way to push at all.
///
/// `None` only for a repo with no GitHub identity anywhere — no URL, no origin — which genuinely has
/// nowhere to push.
pub fn repo_slug(repo: &crate::repos::Repo) -> Option<String> {
    slug_from_url(&repo.source).or_else(|| {
        crate::repos::repo_origin_url(repo)
            .as_deref()
            .and_then(slug_from_url)
    })
}

/// The repository a box may write, as `owner/name` — or empty when skein does not know one.
///
/// Empty is not "everything": [`crate::fleet::session_script`] passes it through to the launcher,
/// which places no own-repo token when it is empty, so an unknown repo is a box with no write
/// credential of its own. That is the right failure for a repo with no GitHub remote — see
/// [`repo_slug`] for why an older entry holding a local path is not the same thing.
pub fn box_repo_slug(box_name: &str) -> String {
    crate::repos::repo_for_box(box_name)
        .and_then(|r| repo_slug(&r))
        .unwrap_or_default()
}

/// What scoping is actually doing, as this module understands it.
///
/// A value rather than a rendered string, because three callers want the same answer in different
/// shapes: the health report as a check, `skein doctor` as a line, and the cockpit as a panel state.
/// Deriving it in each of them meant every caller reaching into `app_credentials`,
/// `write_credentials`, `credential_has_token` and the config to re-infer what this module already
/// knows — and drifting apart the first time a state was added. Adding one now is a variant here
/// and a match arm there.
#[derive(Debug, Clone, PartialEq)]
pub enum ScopeStatus {
    /// Nothing set up to issue a token. Every fresh install — "not yet", never "broken".
    NotConfigured,
    /// Something was configured, and it cannot issue a token. The only failure state.
    Unusable { why: String, refused: Vec<String> },
    /// In force. `app` is empty when only stored per-repo tokens are in use.
    Active { app: String, tokens: usize },
}

/// Which credential a box actually receives — the answer to "can boxes push at all".
///
/// Every box is scoped, so a box holds a credential of its own or nothing: the account-wide token a
/// box used to keep when scoping was off, or not yet served, went with the switch (SKEIN-1643).
#[derive(Debug, Clone, PartialEq)]
pub enum BoxCredential {
    /// Nothing is set up to issue one, so skein places no GitHub credential in a box at all. (What
    /// a box can reach over the network regardless is not this enum's subject — SKEIN-548.)
    None,
    /// Per-box scoped tokens. `app` is empty when only stored per-repo tokens are in use.
    Scoped { app: String, tokens: usize },
}

impl BoxCredential {
    /// One phrase naming the credential, for a checklist row or a doctor line. Empty for `None`, so
    /// a caller can treat "" as "nothing chosen" without matching.
    pub fn label(&self) -> String {
        match self {
            BoxCredential::None => String::new(),
            BoxCredential::Scoped { app, tokens } => {
                let mut parts = Vec::new();
                if !app.is_empty() {
                    parts.push(format!("App {app}"));
                }
                match tokens {
                    0 => {}
                    1 => parts.push("1 repository token".into()),
                    n => parts.push(format!("{n} repository tokens")),
                }
                // An App whose id is blank is still an App — `app_credentials()` succeeded, so
                // something must be said rather than an empty string that reads as "nothing chosen".
                match parts.is_empty() {
                    true => "a GitHub App".into(),
                    false => parts.join(" · "),
                }
            }
        }
    }
}

/// What a box gets, without calling GitHub: its scoped tokens when [`scope_status`] is in force, and
/// nothing in every other state.
pub fn box_credential() -> BoxCredential {
    match scope_status() {
        ScopeStatus::Active { app, tokens } => BoxCredential::Scoped { app, tokens },
        _ => BoxCredential::None,
    }
}

/// Diagnose scoping without calling GitHub.
///
/// Deliberately offline: this is polled by the health path, and a network round trip per poll would
/// make a slow morning look like a broken fleet. Proving a credential really mints is an explicit
/// act, not a background one.
pub fn scope_status() -> ScopeStatus {
    let config = crate::config::load_config();
    let stored = write_credentials();
    let usable = stored
        .iter()
        .filter(|c| c.problem().is_none() && credential_has_token(&c.id))
        .count();
    let refused: Vec<String> = stored
        .iter()
        .filter_map(|c| c.problem().map(|w| format!("{}: {w}", c.id)))
        .collect();
    let app = app_credentials();

    if app.is_ok() || usable > 0 {
        return ScopeStatus::Active {
            app: match app.is_ok() {
                true => config.github_app_id.trim().to_string(),
                false => String::new(),
            },
            tokens: usable,
        };
    }
    // Nothing usable. Whether that is "not set up" or "broken" turns on whether anyone tried.
    let attempted = !config.github_app_id.trim().is_empty() || !stored.is_empty();
    match attempted {
        false => ScopeStatus::NotConfigured,
        true => ScopeStatus::Unusable {
            why: app.err().unwrap_or_else(|| "no usable credential".into()),
            refused,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitgate::testkit::*;

    /// A git repo at `dir` whose `origin` is `remote` (or none, when empty).
    fn clone_with_origin(dir: &std::path::Path, remote: &str) {
        std::fs::create_dir_all(dir).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap()
        };
        git(&["init", "-q"]);
        if !remote.is_empty() {
            git(&["remote", "add", "origin", remote]);
        }
    }

    /// A `Repo` through serde, so the fields this test does not care about keep their real defaults
    /// rather than a second set maintained here.
    fn repo_at(id: &str, source: &str, work: &std::path::Path) -> crate::repos::Repo {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "source": source,
            "work": work.to_string_lossy(),
            "store": "",
        }))
        .unwrap()
    }

    /// The slug is read from the repo's remote, in either spelling GitHub accepts.
    ///
    /// This used to pin a different bug: reading only `repo.source` called an adopted-in-place repo
    /// "not GitHub", so the launcher placed no token while *also* unsetting the account `GH_TOKEN`
    /// and covering the ssh-agent — leaving the repo nothing to push with at all. Adoption is gone
    /// and `source` is always a remote, so what is left to hold is that both URL forms resolve: an
    /// SSH remote is not a repository skein may decline to recognise.
    #[test]
    fn the_slug_comes_from_the_repos_remote_in_either_url_form() {
        for source in [
            "git@github.com:acme/skein.git",
            "https://github.com/acme/skein.git",
        ] {
            let home = crate::testutil::tempdir();
            let work = (home.as_ref() as &std::path::Path).join("code/skein");
            clone_with_origin(&work, source);
            let repo = repo_at("skein", source, &work);
            assert_eq!(
                repo_slug(&repo).as_deref(),
                Some("acme/skein"),
                "no slug means no own-repo write token, so the box is given no way to push: {source}"
            );
        }
    }

    #[test]
    fn a_repo_with_no_remote_anywhere_has_nowhere_to_push() {
        // The one case the old behaviour got right, and it must stay right: no URL and no origin is
        // genuinely no GitHub identity, so no token is the honest answer rather than a missing one.
        //
        // Pinned through `fresh_home`, because a repo with no source sends `repo_slug` down
        // `repos::mirror_path`, which resolves `config::skein_home` — refused rather than answered
        // in a test since SKEIN-626. It only ever passed because a neighbour in this process had
        // left `$SKEIN_HOME` set; alone it looked for the mirror under the owner's real `~/.skein`.
        let (_lock, home, _env) = fresh_home();
        let work = (home.as_ref() as &std::path::Path).join("code/scratch");
        clone_with_origin(&work, "");
        assert_eq!(
            repo_slug(&repo_at("scratch", &work.to_string_lossy(), &work)),
            None
        );
        // Nor does a non-GitHub origin invent one — there is no App installation to mint against.
        let other = (home.as_ref() as &std::path::Path).join("code/elsewhere");
        clone_with_origin(&other, "git@gitlab.com:a/b.git");
        assert_eq!(
            repo_slug(&repo_at("elsewhere", &other.to_string_lossy(), &other)),
            None
        );
    }

    #[test]
    fn a_url_added_repo_never_consults_the_clone() {
        // `source` wins, so a clone whose origin was re-pointed by hand cannot quietly move which
        // repository the fleet mints tokens for.
        let home = crate::testutil::tempdir();
        let work = (home.as_ref() as &std::path::Path).join("code/thing");
        clone_with_origin(&work, "git@github.com:someone-else/elsewhere.git");
        let repo = repo_at("thing", "git@github.com:acme/thing.git", &work);
        assert_eq!(repo_slug(&repo).as_deref(), Some("acme/thing"));
    }

    /// What a box actually holds: nothing until a credential can serve it, then its own tokens.
    #[test]
    fn a_box_holds_what_was_chosen_and_nothing_when_nothing_was() {
        let (_lock, _home, _env) = fresh_home();
        // A fresh fleet: nothing to serve a box, so it holds no credential skein placed.
        assert_eq!(box_credential(), BoxCredential::None);
        assert_eq!(
            box_credential().label(),
            "",
            "nothing chosen has nothing to name"
        );

        // A stored token now serves the box's own repository, so that is what a box gets.
        set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        set_credential_token("mine", "skein-test-pat-XYZ").unwrap();
        assert_eq!(
            box_credential(),
            BoxCredential::Scoped {
                app: String::new(),
                tokens: 1
            }
        );
        assert_eq!(box_credential().label(), "1 repository token");
    }

    #[test]
    fn a_fresh_install_reads_as_not_set_up_rather_than_broken() {
        // The distinction the whole enum exists for. Without it every new user's first screen
        // carries a red banner about a feature they have never heard of — which is exactly the
        // permanent-failure bug the registry check was just fixed for. Red is earned by *trying*.
        let (_lock, _home, _env) = fresh_home();
        assert_eq!(scope_status(), ScopeStatus::NotConfigured);
    }

    #[test]
    fn a_credential_that_was_configured_and_cannot_work_is_a_failure() {
        let (_lock, _home, _env) = fresh_home();
        // Stored, named a repo, and never given a token: someone tried and stopped half way.
        set_write_credential("half", "", &["a/one".into()]).unwrap();
        match scope_status() {
            ScopeStatus::Unusable { refused, .. } => {
                assert!(
                    refused.is_empty(),
                    "a half-finished credential is not a refused one"
                )
            }
            other => panic!("a configured-but-unusable fleet must report a failure: {other:?}"),
        }
    }

    #[test]
    fn a_stored_token_alone_is_enough_to_be_active_with_no_app_at_all() {
        let (_lock, _home, _env) = fresh_home();
        set_write_credential("solo", "", &["a/one".into()]).unwrap();
        set_credential_token("solo", "skein-test-t").unwrap();
        assert_eq!(
            scope_status(),
            ScopeStatus::Active {
                app: String::new(),
                tokens: 1
            },
            "someone using only their own tokens is configured, not half-configured"
        );
    }
}

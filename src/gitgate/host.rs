//! The host's own GitHub credential, and how long each credential skein holds has left.
//!
//! Which credential a call about one repository runs on is [`credential_for_repo`]'s; this file is
//! the host's login beside it — `$GH_TOKEN`, the read token, a stored token, `gh` — and the
//! expiry reading `crate::health` turns into the token line (SKEIN-928).

use super::*;

/// The host's own GitHub credential: the one a call that is about **no** repository would run on,
/// which the reports that describe the host's own login name ([`host_token_source`]) and whose
/// expiry [`credential_lives`] reads.
///
/// `$GH_TOKEN`, the read token, any stored repository token, then `gh`. Any token belonging to a
/// user can answer `/user`, so here — and only here — a repository token filed for some other
/// repository is a fair answer (SKEIN-953 is that same fallback reaching calls that DO name a
/// repository, which now ask [`credential_for_repo`] instead).
///
/// **Nothing but the `gh` answer is remembered** (SKEIN-1177). Every other credential is looked up
/// again on each call, because nothing in production would clear a remembered one: a token replaced
/// or forgotten in Settings would go on being used until a restart, and the "replace it under
/// Settings" advice (SKEIN-1172) would do nothing.
///
/// An App is deliberately absent from this list. An installation token authenticates an
/// installation, not a person, so it is not the host's login.
fn host_credential() -> (GhToken, Option<crate::secret::Secret>) {
    if let Some(token) = crate::gitgate::environment_token() {
        return (GhToken::Environment, Some(token));
    }
    if let Some(pat) = crate::gitgate::read_pat() {
        return (GhToken::ReadToken, Some(pat));
    }
    if let Some(pat) = crate::gitgate::any_user_pat() {
        return (GhToken::WritePat, Some(pat));
    }
    // Last, and last for a reason rather than by accident: asking `gh` can unlock a keyring, and
    // every source above costs nothing.
    match crate::gitgate::gh_login() {
        Some(token) => (GhToken::GhCli, Some(token)),
        None => (GhToken::None, None),
    }
}

/// Which credential a call about `slug` would run on, for the places that report it.
pub fn repo_token_source(slug: &str, need: Need) -> GhToken {
    credential_for_repo(slug, need).0
}

/// Which credential the host's repository-less calls run on, for the places that report it.
pub fn host_token_source() -> GhToken {
    host_credential().0
}

/// Whether `why` is GitHub's 401: the credential itself was refused.
fn unauthorized(why: &str) -> bool {
    crate::github::answered_status(why) == Some(401)
}

// ---------- how long each credential has left (SKEIN-928) ----------
//
// The fleet's GitHub credential has an expiry date and nothing in skein could see it. When it
// passes, every API call and every `git push` from every box fails at once, and it does not look
// like an expiry — it looks like an auth bug, which is a day spent before anybody thinks to check a
// date. Only the owner can renew it: it is regenerated on github.com and re-set from the host. So
// skein's whole job here is to see it coming early enough to be acted on, and to say what to do
// rather than only what is wrong.
//
// **The resolution lives here because the credential does.** [`host_credential`] already knows
// which of four sources skein's GitHub calls are running on; asking that question a second time in
// `health` would be two answers to one question, which is the shape SKEIN-547 is about.

/// What GitHub says about how long one credential has left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Life {
    /// GitHub answered and named a date: the date as GitHub spelled it, and whole days from now to
    /// it — **negative once it is past**, which is a state a reader has to be able to say out loud.
    Expires { when: String, days: i64 },
    /// GitHub answered and named no expiry at all. A personal access token with no expiry date is
    /// a real and supported thing, and it is the one answer here that needs nothing from anybody.
    Endless,
    /// GitHub did not answer the question, and this is why.
    ///
    /// **Never folded into [`Life::Endless`]**, and that distinction is what the whole check turns
    /// on. Measured from a box on 2026-09-20 with `Authorization: token skein-test-garbage`:
    /// `HTTP/2 401`, and **no** `github-authentication-token-expiration` header at all. So "the
    /// header was not there" is what a dead credential looks like as well as what an endless one
    /// looks like, and a reader that takes the absence for good news reports the worst state in the
    /// fleet as the healthiest.
    Unanswered(String),
}

/// One credential skein holds, where it came from, and what GitHub said about it.
///
/// The recipe for replacing it is deliberately NOT here: it differs by source, it names the fleet
/// sandbox, and it is a sentence shown to a person — all of which belong to the reporting layer,
/// the way [`crate::health`] already owns the wording for `gitgate`'s scope states rather than
/// `gitgate` owning it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialLife {
    pub source: GhToken,
    /// What to call it in a sentence — `$GH_TOKEN`, or the label and repository its owner gave it.
    pub label: String,
    /// The stored credential's id for a [`GhToken::WritePat`], so the repositories reading with it
    /// can be named ([`refused_repos`]); empty for the other sources, which are one each.
    pub id: String,
    /// The repositories a stored token is ticked for: the ones whose boxes lose it when it
    /// expires, which is who the warning names (SKEIN-1669). Empty for the other sources, which
    /// every repository without a token of its own falls back to.
    pub repos: Vec<String>,
    pub life: Life,
}

impl Life {
    /// **GitHub refused the credential itself** — the 401 a dead, revoked or mistyped token gets
    /// (SKEIN-1277). Still an [`Life::Unanswered`] as far as its expiry goes, because there is no
    /// expiry to read; but unlike a timeout it says something certain about everything that runs
    /// on that credential, which is that none of it works.
    pub fn refused(&self) -> bool {
        matches!(self, Life::Unanswered(why) if unauthorized(why))
    }
}

/// Which of `slugs` read with a credential GitHub refused in `lives` — the repositories with no
/// working credential, for the health line that says so (SKEIN-1277).
///
/// "Read with" is [`credential_for_repo`]'s answer, the same one every call about the repository
/// takes: its own stored token first, then `$GH_TOKEN`, the read token, `gh`. A repository whose
/// stored token is fine is not named because `$GH_TOKEN` is refused — it never reaches it.
pub fn refused_repos(lives: &[CredentialLife], slugs: &[String]) -> Vec<String> {
    let refused: Vec<&CredentialLife> = lives.iter().filter(|c| c.life.refused()).collect();
    if refused.is_empty() {
        return Vec::new();
    }
    slugs
        .iter()
        .filter(|slug| {
            let source = credential_for_repo(slug, Need::Read).0;
            let id = match source {
                GhToken::WritePat => crate::gitgate::credential_for(slug)
                    .map(|(c, _)| c.id)
                    .unwrap_or_default(),
                _ => String::new(),
            };
            refused.iter().any(|c| c.source == source && c.id == id)
        })
        .cloned()
        .collect()
}

/// Whole days from `now` to the date GitHub put in `github-authentication-token-expiration`.
///
/// GitHub's spelling is `2026-10-15 13:19:49 UTC` (measured on this fleet 2026-09-15, SKEIN-928).
/// `None` for anything this cannot read, which the caller turns into [`Life::Unanswered`] rather
/// than into a pass — an expiry skein failed to parse is not an expiry skein has cleared.
///
/// **Floor division, not truncation.** A whole-day count that rounds toward zero answers `0` for
/// a credential that died four hours ago and `0` for one that dies in four hours; `div_euclid`
/// gives `-1` and `0`, and only one of those two sentences is true.
pub fn days_until(when: &str, now: chrono::DateTime<chrono::Utc>) -> Option<i64> {
    let text = when.trim();
    let text = text.strip_suffix("UTC").unwrap_or(text).trim();
    let at = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").ok()?;
    Some((at.and_utc() - now).num_seconds().div_euclid(86_400))
}

/// Ask GitHub about one credential. Separate from [`credential_lives`] so that the mapping from an
/// answer to a [`Life`] is written once rather than once per source.
fn life_of(token: &crate::secret::Secret, now: chrono::DateTime<chrono::Utc>) -> Life {
    match crate::github::token_expiry(token) {
        Err(why) => Life::Unanswered(why),
        Ok(None) => Life::Endless,
        Ok(Some(when)) => match days_until(&when, now) {
            Some(days) => Life::Expires { when, days },
            None => Life::Unanswered(format!(
                "GitHub named an expiry skein could not read: {when:?}"
            )),
        },
    }
}

/// Every GitHub credential skein holds, asked how long it has left.
///
/// **One network call per credential, so nothing polled may call this directly** — see
/// [`crate::health::token_expiry_health`], which is where the gate is.
///
/// The host credential comes first because it is the one skein's own calls run on, and it is
/// skipped when it resolved to a stored write PAT: that token is listed below under its own name,
/// and one credential reported twice under two names reads as two problems.
pub fn credential_lives(now: chrono::DateTime<chrono::Utc>) -> Vec<CredentialLife> {
    let mut out = Vec::new();
    let (source, held) = host_credential();
    if let Some(token) = held {
        if source != GhToken::WritePat {
            out.push(CredentialLife {
                source,
                label: source.label().to_string(),
                id: String::new(),
                repos: Vec::new(),
                life: life_of(&token, now),
            });
        }
    }
    // The stored per-repo tokens — `~/.skein/private/github-pats/<id>`, described by `identities.json`.
    // Reached through `credential_for` because that is the accessor `gitgate` publishes and the
    // same one that decides which token a box is handed; deduplicated by the id it answers with, so
    // one token filed against two repositories is one row rather than two.
    let mut seen = std::collections::BTreeSet::new();
    for stored in crate::gitgate::write_credentials() {
        if stored.problem().is_some() {
            continue;
        }
        let Some((found, token)) = crate::gitgate::credential_for(stored.repo()) else {
            continue;
        };
        if !seen.insert(found.id.clone()) {
            continue;
        }
        // Every repository on it: a token shared from the add dialog is one row that names them all
        // (SKEIN-1231).
        let repo = found.repos.join(", ");
        // A label that is only the repository's own name (the one a token added from a repo card
        // was given) is said once, not as "acme/api (acme/api)".
        let named = found.label.trim();
        let label = match named.is_empty() || named.eq_ignore_ascii_case(&repo) {
            true => repo,
            false => format!("{named} ({repo})"),
        };
        out.push(CredentialLife {
            source: GhToken::WritePat,
            label,
            id: found.id.clone(),
            repos: found.repos.clone(),
            life: life_of(&token, now),
        });
    }
    // And whatever a registered repository falls back to that the host's own choice passed over
    // (SKEIN-1920). The host prefers any stored token to `gh`, but a repository with no token of its
    // own reads with `$GH_TOKEN`, the read token or `gh` ([`credential_for_repo`]) — so while any
    // token was stored, a `gh` login GitHub refused was never asked about here, and the repositories
    // reading with it failed 401 with no line naming the credential. Asked once per credential, not
    // per repository; a stored token is listed above under its own name.
    //
    // None while the repo list cannot be read: what the host itself holds is above.
    for slug in crate::repos::load_repos()
        .unwrap_or_default()
        .iter()
        .filter_map(crate::gitgate::repo_slug)
    {
        let (source, token) = credential_for_repo(&slug, Need::Read);
        let Some(token) = token else { continue };
        if source == GhToken::WritePat || out.iter().any(|c| c.source == source) {
            continue;
        }
        out.push(CredentialLife {
            source,
            label: source.label().to_string(),
            id: String::new(),
            repos: Vec::new(),
            life: life_of(&token, now),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A home with no credential from the machine running the test: no `$GH_TOKEN`, no
    /// `$GITHUB_TOKEN`, and a `gh` first on `$PATH` that has no login. Without this, a machine with
    /// either would answer the "nothing else" half of every test below with its owner's real token.
    /// `gh` writes a line to `gh-asked` each time it is asked; `login` is what it prints, or `None`
    /// for a `gh` that is installed and logged out.
    fn host_with_gh(
        home: &std::path::Path,
        login: Option<&str>,
    ) -> (crate::testutil::EnvPins, std::path::PathBuf) {
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home)
            .unset("GH_TOKEN")
            .unset("GITHUB_TOKEN");
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = home.join("gh-asked");
        let answer = match login {
            Some(login) => format!("echo {login}"),
            None => "exit 1".to_string(),
        };
        crate::testutil::write_executable(bin.join("gh"), format!(
                "#!/bin/sh\n[ \"$1 $2\" = \"auth token\" ] || exit 1\necho asked >> '{}'\n{answer}\n",
                log.display()
            ));
        let path = std::env::var("PATH").unwrap_or_default();
        env.set("PATH", format!("{}:{path}", bin.display()));
        crate::gitgate::forget_gh_login();
        (env, log)
    }

    fn asked(log: &std::path::Path) -> usize {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// Store a token for exactly one repository, the way a repo card does.
    fn store_token_for(slug: &str, token: &str) {
        let id = slug.replace('/', "-");
        crate::gitgate::set_write_credential(&id, slug, &[slug.to_string()]).unwrap();
        crate::gitgate::set_credential_token(&id, token).unwrap();
    }

    /// The token `credential_for_repo` hands a call about `slug`, as text.
    fn sent_for(slug: &str, need: Need) -> Option<String> {
        credential_for_repo(slug, need)
            .1
            .map(|t| t.expose().to_string())
    }

    /// The host's own credential, as text.
    fn host_sends() -> Option<String> {
        host_credential().1.map(|t| t.expose().to_string())
    }

    /// **GitHub's expiry date, counted the way a person would count it** (SKEIN-928).
    ///
    /// The header's spelling is `2026-10-15 13:19:49 UTC`, measured on this fleet on 2026-09-15.
    /// Two things have to hold for the line built on it to be true: the format parses at all, and a
    /// date that is already past comes back negative.
    ///
    /// Counterfactuals, named before the assertions: swapping `div_euclid(86_400)` for a
    /// whole-day count that rounds toward zero makes `four hours past its date must not read as
    /// still alive` fail, because it answers `0` for both sides of the date. Dropping the
    /// `strip_suffix("UTC")` makes `parses GitHub's own spelling` fail, since `%S` does not eat a
    /// trailing zone name. Returning `Some(0)` instead of `None` for an unparseable value would
    /// make `an expiry skein cannot read is not an expiry skein has cleared` fail — and that one is
    /// the dangerous direction, since a `Some` is what the caller turns into a countdown.
    #[test]
    fn an_expiry_date_is_counted_forwards_and_backwards() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-09-20T13:19:49Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(
            days_until("2026-10-15 13:19:49 UTC", now),
            Some(25),
            "parses GitHub's own spelling, and counts whole days to it"
        );
        assert_eq!(
            days_until("2026-09-20 09:19:49 UTC", now),
            Some(-1),
            "four hours past its date must not read as still alive"
        );
        assert_eq!(
            days_until("2026-09-21 09:19:49 UTC", now),
            Some(0),
            "under a day left is zero days left, not one"
        );
        assert_eq!(
            days_until("whenever", now),
            None,
            "an expiry skein cannot read is not an expiry skein has cleared"
        );
    }

    /// **The host's own `gh` login is a credential the user already gave skein, and it is tried
    /// last.**
    ///
    /// It once was not, and the contradiction was visible in one `skein doctor`: `gh secret seeded`
    /// and `boxes push with this account's gh token` three lines above `github token none`. And it
    /// is LAST, because asking `gh` can unlock a system keyring, so anything already stored has to
    /// win.
    ///
    /// What makes this fail: `host_credential` ending in `(GhToken::None, None)` instead of asking
    /// `gh_login()` (`the host has a gh login`); or asking `gh` before the read token (`the gh CLI
    /// was asked while a stored token was sitting right there`).
    #[test]
    fn the_hosts_gh_login_is_the_last_credential_tried_and_it_is_tried() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let (_env, _log) = host_with_gh(home.as_ref(), Some("skein-test-gh-cli-login"));

        // Nothing stored anywhere: the state a fleet is in when it has only ever been set up with
        // `gh auth login`, which is the commonest way there is.
        assert_eq!(
            host_token_source(),
            GhToken::GhCli,
            "the host has a gh login and skein reports no credential"
        );
        assert_eq!(host_sends().as_deref(), Some("skein-test-gh-cli-login"));

        crate::gitgate::set_read_pat("skein-test-pat-read").unwrap();
        crate::gitgate::forget_gh_login();
        assert_eq!(
            host_token_source(),
            GhToken::ReadToken,
            "the gh CLI was asked while a stored token was sitting right there"
        );
        assert_eq!(host_sends().as_deref(), Some("skein-test-pat-read"));

        crate::gitgate::set_read_pat("").unwrap();
        crate::gitgate::forget_gh_login();
    }

    /// **A refused `gh` login that a repository falls back to is named, once, while a token is
    /// stored** (SKEIN-1920). The live shape: a stored token for one repository makes it the host's
    /// credential, so the `gh` login every other repository reads with was never asked about, and
    /// their CI read 401 with nothing saying which credential GitHub refused.
    ///
    /// What fails it: dropping the fall-back loop from [`credential_lives`] (no `gh` reading, and
    /// `b/two` and `b/three` missing from the refused repositories); listing it per repository (two
    /// `gh` readings for the two repositories that fall back to it); a stored token whose label is
    /// its repository's name said twice over, "a/one (a/one)".
    #[test]
    fn a_refused_gh_login_a_repository_falls_back_to_is_named_once_while_a_token_is_stored() {
        let _g = crate::testutil::env_lock();
        let _hold = crate::github::HoldClear::new();
        let home = crate::testutil::tempdir();
        let root: &std::path::Path = home.as_ref();
        let (mut env, _log) = host_with_gh(root, Some("skein-test-gh-cli-login"));
        let api = crate::testutil::FakeGithub::start(vec![(
            "/user".into(),
            401,
            r#"{"message":"Bad credentials"}"#.into(),
            String::new(),
        )]);
        env.set("SKEIN_GITHUB_API", &api.url)
            .set("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(root));
        store_token_for("a/one", "skein-test-pat-one");
        let repo = |id: &str, slug: &str| crate::repos::Repo {
            id: id.into(),
            source: format!("https://github.com/{slug}.git"),
            ..Default::default()
        };
        crate::repos::save_repos(&[
            repo("one", "a/one"),
            repo("two", "b/two"),
            repo("three", "b/three"),
        ])
        .unwrap();
        assert_eq!(
            host_token_source(),
            GhToken::WritePat,
            "the fixture's host credential is not the stored token, so this proves nothing"
        );

        let lives = credential_lives(chrono::Utc::now());
        let gh: Vec<&CredentialLife> = lives
            .iter()
            .filter(|c| c.source == GhToken::GhCli)
            .collect();
        assert_eq!(gh.len(), 1, "the gh login, once: {lives:?}");
        assert!(gh[0].life.refused(), "{lives:?}");
        let slugs: Vec<String> = ["a/one", "b/two", "b/three"].map(String::from).to_vec();
        assert_eq!(refused_repos(&lives, &slugs), slugs);
        // The stored token's label is its repository's own name, so it is said once: the page's
        // expiry row once read "a/one (a/one)".
        let pat = lives.iter().find(|c| c.source == GhToken::WritePat);
        assert_eq!(pat.map(|c| c.label.as_str()), Some("a/one"), "{lives:?}");
        crate::gitgate::forget_gh_login();
    }

    /// **A token added in Settings is found without restarting the server** (SKEIN-1177) — the
    /// first-run path, on a host whose `gh` is installed and logged out.
    ///
    /// What makes this fail: remembering the first answer, miss included, for the life of the
    /// process — the source then still says `None` with the token sitting in
    /// `$SKEIN_HOME/private/github-read-token`. And the other way: dropping the `gh` memo
    /// (`gitgate::gh_login`) makes the log three lines instead of one, a subprocess and a possible
    /// keyring prompt per call on a host with no credential.
    #[test]
    fn a_token_stored_after_the_first_look_is_found_without_a_restart() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let (_env, log) = host_with_gh(home.as_ref(), None);

        assert_eq!(
            host_token_source(),
            GhToken::None,
            "the fixture host already has a credential, so the rest of this proves nothing"
        );
        let _ = host_token_source();
        let _ = host_sends();
        assert_eq!(
            asked(&log),
            1,
            "gh is being re-asked on every call, which is a subprocess per GitHub request"
        );

        // The person now does what the cockpit told them to do. Nothing restarts.
        crate::gitgate::set_read_pat("skein-test-pat-read").unwrap();
        assert_eq!(
            host_token_source(),
            GhToken::ReadToken,
            "the token was added in Settings and skein still says there is none"
        );
        assert_eq!(
            host_sends().as_deref(),
            Some("skein-test-pat-read"),
            "the source moved but the credential did not"
        );

        crate::gitgate::set_read_pat("").unwrap();
        crate::gitgate::forget_gh_login();
    }

    /// **The host's login is the credential you already gave it, in this order**: `$GH_TOKEN`,
    /// then the read token, then any stored repository token.
    ///
    /// What makes this fail: dropping the `any_user_pat` step (`a stored repository token is the
    /// host's login`), or moving the environment below the read token (`the environment wins`).
    #[test]
    fn the_host_reads_github_with_the_credential_you_already_gave_it() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let (mut env, _log) = host_with_gh(home.as_ref(), None);

        crate::gitgate::set_write_credential("mine", "mine", &["me/repo".into()]).unwrap();
        crate::gitgate::set_credential_token("mine", "skein-test-pat-write").unwrap();
        assert_eq!(
            (host_token_source(), host_sends().as_deref()),
            (GhToken::WritePat, Some("skein-test-pat-write")),
            "a stored repository token is the host's login when nothing else is"
        );

        crate::gitgate::set_read_pat("skein-test-pat-read").unwrap();
        assert_eq!(
            (host_token_source(), host_sends().as_deref()),
            (GhToken::ReadToken, Some("skein-test-pat-read")),
            "the read token outranks a stored repository token"
        );

        env.set("GH_TOKEN", "skein-test-gho-exported");
        assert_eq!(
            (host_token_source(), host_sends().as_deref()),
            (GhToken::Environment, Some("skein-test-gho-exported")),
            "the environment wins, for headless and CI"
        );

        crate::gitgate::set_read_pat("").unwrap();
        crate::gitgate::forget_gh_login();
    }

    /// **Two repositories, two stored tokens: each is reached with its own** (SKEIN-953, the
    /// owner's decision of 2026-09-27).
    ///
    /// `acme/one`'s token is FIRST in the file, which is the live shape of the bug: every host call
    /// took the first stored token whatever repository it was about, and GitHub answers a
    /// fine-grained PAT outside its scope with a 401.
    ///
    /// What makes this fail: `credential_for_repo` taking "any stored token" for its first step
    /// instead of the one filed under `slug` — `acme/two` then gets `skein-test-one`.
    #[test]
    fn each_repository_is_reached_with_its_own_token() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let (_env, _log) = host_with_gh(home.as_ref(), None);
        store_token_for("acme/one", "skein-test-one");
        store_token_for("acme/two", "skein-test-two");

        for need in [Need::Read, Need::Write] {
            assert_eq!(
                sent_for("acme/one", need).as_deref(),
                Some("skein-test-one")
            );
            assert_eq!(
                sent_for("acme/two", need).as_deref(),
                Some("skein-test-two"),
                "acme/two was handed another repository's token for {need:?}"
            );
        }
        crate::gitgate::forget_gh_login();
    }

    /// **The read token never reaches a write** (SKEIN-1176).
    ///
    /// The read side is asserted too, and that is what stops this passing for nothing: the read
    /// token IS handed to a read, so its absence on a write is the resolver's choice.
    ///
    /// What makes this fail: dropping `need == Need::Read` from the read-token step of
    /// `credential_for_repo` — the write is then handed the read token.
    #[test]
    fn the_read_token_never_reaches_a_write() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let (_env, _log) = host_with_gh(home.as_ref(), None);
        crate::gitgate::set_read_pat("skein-test-read-only").unwrap();

        assert_eq!(
            sent_for("acme/one", Need::Read).as_deref(),
            Some("skein-test-read-only"),
            "a read was not handed the read token, so nothing below proves anything"
        );
        assert_eq!(
            credential_for_repo("acme/one", Need::Write).0,
            GhToken::None,
            "a write was handed the read token"
        );
        crate::gitgate::set_read_pat("").unwrap();
        crate::gitgate::forget_gh_login();
    }

    /// **A token replaced on disk is the one the very next call is handed** (SKEIN-1177) — no
    /// restart, and nothing forgets anything in between.
    ///
    /// What makes this fail: remembering a found credential for the life of the process.
    #[test]
    fn a_token_replaced_on_disk_is_used_by_the_next_call_without_a_restart() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let (_env, _log) = host_with_gh(home.as_ref(), None);

        store_token_for("acme/one", "skein-test-before");
        assert_eq!(
            sent_for("acme/one", Need::Write).as_deref(),
            Some("skein-test-before")
        );
        crate::gitgate::set_credential_token("acme-one", "skein-test-after").unwrap();
        assert_eq!(
            sent_for("acme/one", Need::Write).as_deref(),
            Some("skein-test-after"),
            "the replaced repository token was not the one handed next"
        );

        crate::gitgate::remove_write_credential("acme-one").unwrap();
        crate::gitgate::set_read_pat("skein-test-read-before").unwrap();
        assert_eq!(host_sends().as_deref(), Some("skein-test-read-before"));
        crate::gitgate::set_read_pat("skein-test-read-after").unwrap();
        assert_eq!(
            host_sends().as_deref(),
            Some("skein-test-read-after"),
            "the replaced read token was not the one handed next"
        );
        crate::gitgate::set_read_pat("").unwrap();
        crate::gitgate::forget_gh_login();
    }

    /// **`$GH_TOKEN` ranks below a repository's own token, and above everything else** (the
    /// owner's decision of 2026-09-27, survey Q2).
    ///
    /// What makes this fail: the environment step moved above the stored one — `acme/one` then
    /// gets `skein-test-env`. Dropping the environment step instead hands `acme/two` the read token.
    #[test]
    fn gh_token_ranks_below_a_repositorys_own_token() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let (mut env, _log) = host_with_gh(home.as_ref(), None);
        env.set("GH_TOKEN", "skein-test-env");
        store_token_for("acme/one", "skein-test-one");
        crate::gitgate::set_read_pat("skein-test-read-only").unwrap();

        assert_eq!(
            sent_for("acme/one", Need::Read).as_deref(),
            Some("skein-test-one"),
            "a repository's own token outranks $GH_TOKEN"
        );
        assert_eq!(
            sent_for("acme/two", Need::Read).as_deref(),
            Some("skein-test-env"),
            "a repository with no token of its own is read with $GH_TOKEN, ahead of the read token"
        );
        assert_eq!(
            repo_token_source("acme/one", Need::Write),
            GhToken::WritePat
        );
        assert_eq!(
            repo_token_source("acme/two", Need::Write),
            GhToken::Environment
        );
        crate::gitgate::set_read_pat("").unwrap();
        crate::gitgate::forget_gh_login();
    }

    /// **The last step of the order: with nothing else, the host's `gh` login reads AND writes**
    /// (the owner's decision of 2026-09-27), and `gh` is asked once however many calls follow.
    ///
    /// What makes this fail: `credential_for_repo` ending in `(GhToken::None, None)` instead of
    /// asking `gh_login()` (`a read with only the gh login`); or dropping the memo, which asks `gh`
    /// on every call (`gh is asked once across calls`).
    #[test]
    fn with_only_a_gh_login_a_repository_is_read_and_written_with_it_and_gh_is_asked_once() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let (_env, log) = host_with_gh(home.as_ref(), Some("skein-test-gh-login"));

        assert_eq!(
            sent_for("acme/one", Need::Read).as_deref(),
            Some("skein-test-gh-login"),
            "a read with only the gh login was handed nothing"
        );
        assert_eq!(
            sent_for("acme/one", Need::Write).as_deref(),
            Some("skein-test-gh-login"),
            "a write with only the gh login was handed nothing"
        );
        let _ = sent_for("acme/one", Need::Read);
        assert_eq!(repo_token_source("acme/one", Need::Read), GhToken::GhCli);
        assert_eq!(repo_token_source("acme/one", Need::Write), GhToken::GhCli);
        assert_eq!(asked(&log), 1, "gh is asked once across calls");
        crate::gitgate::forget_gh_login();
    }
}

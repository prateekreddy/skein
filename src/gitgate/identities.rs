//! GitHub identities: who skein acts as on GitHub, each with its own committer and credentials,
//! and each credential with the repositories it may be used for (SKEIN-1599, the owner's decision
//! D of 2026-12-09: "several GitHub identities, entirely separate").
//!
//! **One file, `identities.json`, and no secret in it.** An identity is an id, a name, the GitHub
//! login it answers as when skein could ask, a commit name and email, and a list of credentials. A
//! credential is a [`WriteCredential`]: its kind (a GitHub App, a fine-grained token, a classic
//! token), the repositories it is ticked for, and what GitHub was last measured to let it reach
//! beyond them. Its token stays where it always was, keyed by the credential id: `github-pats/<id>`
//! for a write token, `github-read-token` for the read token. The App's id and key path stay in
//! `config.json`, which [`mint_token`] reads; the App credential here says which identity the App
//! belongs to, not how to sign for it.
//!
//! **Before this file existed there was `github-pats.json`**, a flat list of write tokens, each
//! covering one repository unless it had been shared. [`migrate_identities`] turns that, the read
//! token and the App into identities once, at server start, keeping every secret file where it is
//! and keeping `github-pats.json` beside the new file, unread, until the owner has seen the update
//! work. Until it has run, the same conversion is made in memory on every read and without asking
//! GitHub anything ([`load_identities`]), so a process that reads credentials before the server has
//! migrated sees what it always saw; and a write before that point migrates first, so nothing
//! stored in `github-pats.json` is lost by writing the new file.
//!
//! Which credential a box is given for a repository is chosen by the repository's identity
//! ([`repo_identity`], SKEIN-1600): only that identity's credentials, the App first when it owns
//! the App, its token ticked for the repository as the fallback ([`mint_token_from`]). A
//! repository in no identity keeps the order it always had: the first token ticked for it, then
//! the App.

use super::*;

/// The id of the credential that stands for the GitHub App in the identity it belongs to. No
/// dash, so no repository's own credential id ([`repo_credential_id`]) can be it.
pub const APP_CREDENTIAL_ID: &str = "app";

/// The id of the credential that stands for the read-only token (`github-read-token`). No dash,
/// for the same reason.
pub const READ_CREDENTIAL_ID: &str = "read";

/// What a credential is. Absent from a `github-pats.json` entry, which reads as a fine-grained
/// token until the migration has looked at the token itself ([`token_kind`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    /// The GitHub App this fleet mints installation tokens with.
    App,
    /// A fine-grained personal access token: GitHub scopes it to the repositories chosen on
    /// GitHub, which may be more than are ticked here.
    #[default]
    FineGrained,
    /// A classic token: it reaches every repository the account can push to.
    Classic,
}

/// What a token is, from the token itself and what GitHub said about it. A classic token is one
/// that starts `ghp_` or `gho_`, or one GitHub answered with OAuth scopes ([`Reach::all`]); the
/// older 40-character classic tokens have no prefix, so the second half is the only way to know.
pub fn token_kind(token: &Secret, reaches_all: bool) -> CredentialKind {
    let classic = ["ghp_", "gho_"]
        .iter()
        .any(|p| token.expose().starts_with(p));
    match classic || reaches_all {
        true => CredentialKind::Classic,
        false => CredentialKind::FineGrained,
    }
}

/// One GitHub identity: a person's account as skein acts for it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    /// Lowercase letters, digits and dashes, like a credential id.
    pub id: String,
    /// What the owner calls it, for the cockpit.
    #[serde(default)]
    pub name: String,
    /// The GitHub login its credentials answered as when skein asked ("who am I"), or empty when
    /// it could not ask. Not a secret, and not enforced: GitHub enforces what each token reaches.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub login: String,
    /// The commit name and email its boxes commit as. Empty means the fleet's own committer, as
    /// before identities existed (`fleet::box_identity`).
    #[serde(default)]
    pub commit_name: String,
    #[serde(default)]
    pub commit_email: String,
    /// Its credentials, in the order [`credential_for`] tries them.
    #[serde(default)]
    pub credentials: Vec<WriteCredential>,
}

/// The whole of `identities.json`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Identities {
    #[serde(default)]
    pub identities: Vec<Identity>,
}

impl Identities {
    /// The identity that holds credential `id`, if any does.
    pub fn holding(&self, credential: &str) -> Option<&Identity> {
        self.identities
            .iter()
            .find(|i| i.credentials.iter().any(|c| c.id == credential))
    }
}

pub(super) fn identities_path() -> std::path::PathBuf {
    crate::config::skein_home().join("identities.json")
}

/// The file identities replaced. Read only by the migration, and kept.
pub(super) fn legacy_credentials_path() -> std::path::PathBuf {
    crate::config::skein_home().join("github-pats.json")
}

/// Is this credential a token skein hands to boxes for the repositories ticked on it: not the App,
/// whose tokens are minted, and not the read token, which is placed for reading only.
pub(super) fn is_write_token(c: &WriteCredential) -> bool {
    c.kind != CredentialKind::App && !c.reads_only
}

/// Fields that are derived rather than stored, put right on everything read.
fn settle(c: &mut WriteCredential) {
    // `shared` was the one way to more than one repository; with ticks it says only that there
    // are several, which the cockpit's sentences about a token used by several repos still read.
    c.shared = c.repos.len() > 1;
    if c.reaches_all && c.kind == CredentialKind::FineGrained {
        c.kind = CredentialKind::Classic;
    }
}

/// Every identity, read fresh.
///
/// `identities.json` once it exists. Before it does, what [`migrate_identities`] would make of
/// `github-pats.json`, the read token and the App without asking GitHub anything — so everything
/// in one identity — in memory only. An unreadable file is an error, never "no identities": the
/// callers that list credentials say so once and hand out nothing, and the writers refuse.
pub fn load_identities() -> Result<Identities, String> {
    match crate::util::read_json_or_why::<Identities>(&identities_path())? {
        Some(found) => Ok(found),
        None => from_legacy(&mut |_| None, None),
    }
}

/// Read-modify-write `identities.json` under its lock, migrating first (offline) if it does not
/// exist yet, so a write never drops what only `github-pats.json` held.
pub(super) fn update_identities<R>(
    f: impl FnOnce(&mut Identities) -> Result<R, String>,
) -> Result<R, String> {
    let path = identities_path();
    crate::util::update_json(&path, |ids: &mut Identities| {
        if !path.exists() {
            *ids = from_legacy(&mut |_| None, None)?;
        }
        f(ids)
    })
}

/// Every write token across every identity, in order, with the derived fields settled.
pub(super) fn flat_write_tokens(ids: &Identities) -> Vec<WriteCredential> {
    ids.identities
        .iter()
        .flat_map(|i| i.credentials.iter())
        .filter(|c| is_write_token(c))
        .cloned()
        .map(|mut c| {
            settle(&mut c);
            c
        })
        .collect()
}

/// [`update_identities`] for the code that thinks in write tokens: `f` is handed every write token
/// as one list, as `github-pats.json` was, and what it leaves is put back where each came from. A
/// token that is new goes to the identity of the repository it is ticked for, when that repository
/// has one; else to the first identity; else to a new one.
pub(super) fn update_credentials<R>(
    f: impl FnOnce(&mut Vec<WriteCredential>) -> Result<R, String>,
) -> Result<R, String> {
    update_identities(|ids| {
        let mut flat = flat_write_tokens(ids);
        let out = f(&mut flat)?;
        put_back(ids, flat, None);
        Ok(out)
    })
}

/// [`update_credentials`] for a write to token `credential` that names the identity it is for: the
/// identities page adds a token to the identity the owner has open (SKEIN-1668), which may be one
/// no repository uses yet. New, the token is filed there. Already stored under another identity,
/// the write is refused before `f` runs: one token answering for two accounts is what identities
/// exist to prevent.
/// The refusal of an identity id skein holds no identity by, and where the ones it holds are
/// listed (SKEIN-752). A page that read the list before an identity was removed sends the old id,
/// so the next step is to read the list again.
pub(crate) fn identity_gone(id: &str) -> String {
    format!(
        "there is no identity {id:?} any more: Settings → GitHub identities lists the ones skein \
         has"
    )
}

pub(super) fn update_credentials_under<R>(
    identity: &str,
    credential: &str,
    f: impl FnOnce(&mut Vec<WriteCredential>) -> Result<R, String>,
) -> Result<R, String> {
    update_identities(|ids| {
        let Some(home) = ids.identities.iter().position(|i| i.id == identity) else {
            return Err(identity_gone(identity));
        };
        if let Some(held) = ids.holding(credential).filter(|i| i.id != identity) {
            return Err(format!(
                "the token {credential} belongs to {}, and a token belongs to one identity. \
                 Give this one another name",
                identity_named(held)
            ));
        }
        let mut flat = flat_write_tokens(ids);
        let out = f(&mut flat)?;
        put_back(ids, flat, Some(home));
        Ok(out)
    })
}

/// Put the write tokens back where each came from. One that is new goes to `home` when the caller
/// named an identity for it, and otherwise where [`home_for`] says.
fn put_back(ids: &mut Identities, flat: Vec<WriteCredential>, home: Option<usize>) {
    let owner: Vec<(String, usize)> = ids
        .identities
        .iter()
        .enumerate()
        .flat_map(|(n, i)| {
            i.credentials
                .iter()
                .filter(|c| is_write_token(c))
                .map(move |c| (c.id.clone(), n))
        })
        .collect();
    for i in ids.identities.iter_mut() {
        i.credentials.retain(|c| !is_write_token(c));
    }
    for mut c in flat {
        settle(&mut c);
        let n = match owner.iter().find(|(id, _)| *id == c.id) {
            Some((_, n)) => *n,
            None => match home {
                Some(n) => n,
                None => home_for(ids, &c),
            },
        };
        ids.identities[n].credentials.push(c);
    }
}

/// Where a new credential goes: the identity its first ticked repository is recorded under, else
/// the first identity, else a new one.
fn home_for(ids: &mut Identities, c: &WriteCredential) -> usize {
    let recorded = c.repos.first().and_then(|slug| {
        crate::repos::load_repos()
            .into_iter()
            .find(|r| repo_slug(r).is_some_and(|s| same_repo(&s, slug)))
            .and_then(|r| r.identity)
    });
    if let Some(n) = recorded.and_then(|id| ids.identities.iter().position(|i| i.id == id)) {
        return n;
    }
    if ids.identities.is_empty() {
        ids.identities.push(new_identity(&[], None));
    }
    0
}

/// An identity for `login`, or the one for credentials whose login skein could not ask, with an
/// id none of `taken` has, and no committer yet: a box falls back to this host's git config
/// (`fleet::box_identity`) until one is set.
fn new_identity(taken: &[Identity], login: Option<&str>) -> Identity {
    let (base, name) = match login.map(str::trim).filter(|l| !l.is_empty()) {
        Some(login) => match repo_credential_id(login) {
            id if id.is_empty() => ("github".to_string(), login.to_string()),
            id => (id, login.to_string()),
        },
        None => ("github".to_string(), "GitHub".to_string()),
    };
    let id = std::iter::once(base.clone())
        .chain((2..).map(|n| format!("{base}-{n}")))
        .find(|id| !taken.iter().any(|i| i.id == *id))
        .unwrap_or(base);
    Identity {
        id,
        name,
        login: login.map(str::trim).unwrap_or_default().to_string(),
        commit_name: String::new(),
        commit_email: String::new(),
        credentials: Vec::new(),
    }
}

/// Identities made from what skein kept before they existed: `github-pats.json` and the tokens it
/// names, `github-read-token`, and the App in `config.json`. Reads secrets only to tell their kind
/// and to hand to `login_of`; writes nothing.
///
/// Every credential goes to the identity of the GitHub login it answers as — `login_of` for a
/// token, `app_owner` for the App — and those it could not ask about go together into one named
/// "GitHub". So a fleet with a personal and a work token gets two identities, and one whose
/// GitHub could not be reached gets one. A token that was shared keeps every repository it was
/// shared with as a tick. The fleet's committer is not read here: [`migrate_committer`], run at
/// the next step of the same start, gives it to every identity that has none.
pub(super) fn from_legacy(
    login_of: &mut dyn FnMut(&Secret) -> Option<String>,
    app_owner: Option<String>,
) -> Result<Identities, String> {
    let legacy: Vec<WriteCredential> =
        crate::util::read_json_or_why(&legacy_credentials_path())?.unwrap_or_default();
    let mut ids = Identities::default();
    let file = |ids: &mut Identities, login: Option<String>, c: WriteCredential| {
        let login = login.filter(|l| !l.trim().is_empty());
        let at = ids.identities.iter().position(|i| match &login {
            Some(l) => i.login.eq_ignore_ascii_case(l.trim()),
            None => i.login.is_empty(),
        });
        let n = match at {
            Some(n) => n,
            None => {
                let made = new_identity(&ids.identities, login.as_deref());
                ids.identities.push(made);
                ids.identities.len() - 1
            }
        };
        ids.identities[n].credentials.push(c);
    };
    for mut c in legacy {
        let token = crate::secret::read(&credential_token_path(&c.id))
            .ok()
            .flatten();
        c.kind = match &token {
            Some(t) => token_kind(t, c.reaches_all),
            None if c.reaches_all => CredentialKind::Classic,
            None => CredentialKind::FineGrained,
        };
        settle(&mut c);
        let login = token.as_ref().and_then(&mut *login_of);
        file(&mut ids, login, c);
    }
    if let Some(token) = read_pat() {
        let c = WriteCredential {
            id: READ_CREDENTIAL_ID.into(),
            label: "read-only token".into(),
            kind: token_kind(&token, false),
            reads_only: true,
            ..Default::default()
        };
        let login = login_of(&token);
        file(&mut ids, login, c);
    }
    let app_id = crate::config::load_config()
        .github_app_id
        .trim()
        .to_string();
    if !app_id.is_empty() {
        let c = WriteCredential {
            id: APP_CREDENTIAL_ID.into(),
            label: format!("GitHub App {app_id}"),
            kind: CredentialKind::App,
            ..Default::default()
        };
        file(&mut ids, app_owner, c);
    }
    Ok(ids)
}

/// The identity a repository was served by before identities existed: the one holding the first
/// write token ticked for it — the token a box of it was given — else the App's, when there is an
/// App, since that is what minted for it. `None` for a repository nothing covered.
fn identity_that_served(ids: &Identities, slug: &str) -> Option<String> {
    for i in &ids.identities {
        let has_token = i.credentials.iter().any(|c| {
            let mut c = c.clone();
            settle(&mut c);
            is_write_token(&c) && c.covers(slug)
        });
        if has_token {
            return Some(i.id.clone());
        }
    }
    ids.holding(APP_CREDENTIAL_ID).map(|i| i.id.clone())
}

/// **The one-time move to identities, run at server start** — a no-op answering `Ok(None)` once
/// `identities.json` exists, so it is safe to run on every start and twice in one.
///
/// Asks GitHub which login each stored token and the App answer as, so tokens of two accounts
/// become two identities; one it cannot ask about goes with the others it could not ask about.
/// Then each registered repository with no identity yet is given the one that served it
/// ([`identity_that_served`]), and only then is `identities.json` written: it is what says the move
/// is done, so a start interrupted before it does the whole move again, and the repositories
/// already given an identity keep it. Every secret file stays where it is, and `github-pats.json`
/// is left beside the new file, unread.
///
/// Returns what it did, in a sentence for the server's log, naming identities and repositories,
/// never a token.
pub fn migrate_identities() -> Result<Option<String>, String> {
    migrate_identities_with(&mut ask_login, app_owner())
}

/// [`migrate_identities`] with who-am-I answered by the caller, for the tests.
pub(super) fn migrate_identities_with(
    login_of: &mut dyn FnMut(&Secret) -> Option<String>,
    app_owner: Option<String>,
) -> Result<Option<String>, String> {
    if identities_path().exists() {
        return Ok(None);
    }
    let made = from_legacy(login_of, app_owner)?;
    let assigned = crate::repos::update_repos(|repos| {
        let mut assigned = Vec::new();
        for r in repos.iter_mut().filter(|r| r.identity.is_none()) {
            let Some(slug) = repo_slug(r) else { continue };
            if let Some(id) = identity_that_served(&made, &slug) {
                assigned.push(format!("{} → {id}", r.id));
                r.identity = Some(id);
            }
        }
        Ok(assigned)
    })?;
    let path = identities_path();
    let wrote = crate::util::update_json(&path, |ids: &mut Identities| {
        // Another process may have written it since the check above: what it wrote stands.
        if path.exists() {
            return Ok(false);
        }
        *ids = made.clone();
        Ok(true)
    })?;
    if !wrote {
        return Ok(None);
    }
    let names: Vec<String> = made
        .identities
        .iter()
        .map(|i| format!("{} ({} credential(s))", i.name, i.credentials.len()))
        .collect();
    Ok(Some(format!(
        "your GitHub credentials are now identities: {}{}. Every token stayed where it was, and \
         github-pats.json is kept beside identities.json",
        match names.is_empty() {
            true => "none yet".to_string(),
            false => names.join(", "),
        },
        match assigned.is_empty() {
            true => String::new(),
            false => format!("; repositories: {}", assigned.join(", ")),
        }
    )))
}

/// **The one-time move of the fleet's committer onto the identities, run at server start** — after
/// [`migrate_identities`], and a no-op answering `Ok(None)` once `config.json` no longer names one.
///
/// A `config.json` written before SKEIN-1735 carries `git_name` and `git_email`, the committer
/// every box used to commit as; `Config` has no field for them any more, because each identity
/// carries its own. So they are copied, trimmed, onto every identity whose committer is wholly
/// unset — one a person already set is theirs and is left alone — and then dropped from the
/// file, which is what says the move is done.
///
/// Waits while `identities.json` does not exist: dropping the keys then would lose the committer
/// with nothing to carry it, and the identities move is retried at every start until it lands.
pub fn migrate_committer() -> Result<Option<String>, String> {
    let raw: Option<serde_json::Value> =
        crate::util::read_json_or_why(&crate::config::config_json())?;
    let Some(raw) = raw else { return Ok(None) };
    let named = |key: &str| {
        raw.get(key)
            .map(|v| v.as_str().unwrap_or("").trim().to_string())
    };
    let (name, email) = (named("git_name"), named("git_email"));
    if name.is_none() && email.is_none() {
        return Ok(None);
    }
    if !identities_path().exists() {
        return Ok(None);
    }
    let (name, email) = (name.unwrap_or_default(), email.unwrap_or_default());
    let given = match name.is_empty() && email.is_empty() {
        true => Vec::new(),
        false => update_identities(|ids| {
            let mut given = Vec::new();
            for i in ids.identities.iter_mut() {
                if i.commit_name.trim().is_empty() && i.commit_email.trim().is_empty() {
                    i.commit_name = name.clone();
                    i.commit_email = email.clone();
                    given.push(i.name.clone());
                }
            }
            Ok(given)
        })?,
    };
    // A write through `Config`, which has neither field, is what drops them.
    crate::config::update_config(|_| Ok(()))?;
    Ok(Some(match given.is_empty() {
        true => "the fleet-wide committer in config.json was retired; every identity already \
                 had its own"
            .to_string(),
        false => format!(
            "the fleet-wide committer in config.json is now the committer of: {}",
            given.join(", ")
        ),
    }))
}

/// The login a token answers as, or `None` when GitHub could not be asked or would not say.
fn ask_login(token: &Secret) -> Option<String> {
    crate::github::get_json_within("/user", token, std::time::Duration::from_secs(15))
        .ok()?
        .get("login")?
        .as_str()
        .map(str::to_string)
}

/// The account the GitHub App belongs to, or `None` when there is no App or GitHub could not be
/// asked. An App authenticates as itself, not as a person, so this is its owner's login (`GET
/// /app`), which is the identity it was installed for.
fn app_owner() -> Option<String> {
    let (app_id, key_path) = app_credentials().ok()?;
    let jwt = sign_jwt(
        &jwt_claim(&app_id, chrono::Utc::now().timestamp()),
        &key_path,
    )
    .ok()?;
    crate::github::get_json_within("/app", &jwt, std::time::Duration::from_secs(15))
        .ok()?
        .pointer("/owner/login")?
        .as_str()
        .map(str::to_string)
}

/// Whose repository `slug` is, as its registry entry says (`Repo::identity`).
#[derive(Debug, Clone, PartialEq)]
pub enum RepoIdentity {
    /// No registered repository has this slug, or none of those that do has been given an
    /// identity. On the host every credential is a candidate, in the order the file holds them, as
    /// before identities existed; a box of such a repository is given nothing (SKEIN-1643).
    Unassigned,
    /// The identity the owner assigned. Only its credentials are candidates.
    Assigned(Identity),
    /// An identity is recorded, but `identities.json` holds none with that id (removed, or the file
    /// hand-edited). Nothing is a candidate: acting with another identity's credential is exactly
    /// what the assignment rules out.
    Unknown(String),
}

impl RepoIdentity {
    /// Does this identity hold the GitHub App, so that the App is tried before its tokens
    /// (SKEIN-1600)? Never for an unassigned repository, whose order stays token first.
    pub fn owns_app(&self) -> bool {
        match self {
            RepoIdentity::Assigned(i) => i.credentials.iter().any(|c| c.id == APP_CREDENTIAL_ID),
            _ => false,
        }
    }

    /// How a sentence names it: the owner's name for it, else its id.
    pub fn named(&self) -> String {
        match self {
            RepoIdentity::Unassigned => String::new(),
            RepoIdentity::Assigned(i) if !i.name.trim().is_empty() => i.name.trim().to_string(),
            RepoIdentity::Assigned(i) => i.id.clone(),
            RepoIdentity::Unknown(id) => id.clone(),
        }
    }
}

/// The identity repository `slug` belongs to, read fresh: the first registered repository with
/// this slug that has one. An unreadable `identities.json` answers [`RepoIdentity::Unassigned`],
/// because every caller then reads the credentials too, and [`write_credentials`] already says
/// once that the file is unreadable and hands out nothing.
pub fn repo_identity(slug: &str) -> RepoIdentity {
    recorded_identity(
        crate::repos::load_repos()
            .into_iter()
            .filter(|r| repo_slug(r).is_some_and(|s| same_repo(&s, slug)))
            .find_map(|r| r.identity),
    )
}

/// **The identity box `box_name` acts as**, from its own repository (SKEIN-1605): a GitHub
/// repository's by its slug ([`repo_identity`]), and one that lives only on this machine by its
/// own record, which is the owner's choice on its page since it has no slug for an identity to
/// reach. Whether a machine-only repo's identity is for reading only is [`box_reads_only`]'s.
pub fn box_own_identity(box_name: &str) -> RepoIdentity {
    match crate::repos::repo_for_box(box_name) {
        Some(r) if r.machine_only => recorded_identity(r.identity),
        _ => repo_identity(&box_repo_slug(box_name)),
    }
}

/// Is box `box_name` of a repo that lives only on this machine and was given its identity for
/// reading only (`Repo::identity_reads_only`)? Such a box holds the identity's read tokens and
/// commits as it, and is given write access to nothing ([`grant_identity`]).
pub fn box_reads_only(box_name: &str) -> bool {
    crate::repos::repo_for_box(box_name)
        .is_some_and(|r| r.machine_only && r.identity_reads_only && r.identity.is_some())
}

/// An identity id as a repository's record holds it, looked up in `identities.json`.
fn recorded_identity(recorded: Option<String>) -> RepoIdentity {
    let Some(id) = recorded.filter(|id| !id.trim().is_empty()) else {
        return RepoIdentity::Unassigned;
    };
    match load_identities() {
        Ok(ids) => match ids.identities.into_iter().find(|i| i.id == id) {
            Some(found) => RepoIdentity::Assigned(found),
            None => RepoIdentity::Unknown(id),
        },
        Err(_) => RepoIdentity::Unassigned,
    }
}

/// What a box may read GitHub with beyond its write tokens, chosen by its own repository's
/// identity (SKEIN-1601; one-identity.md: "a box acts as one identity only").
///
/// The fleet holds two read credentials, and each belongs to one identity: the GitHub App's
/// installation read tokens to the identity holding [`APP_CREDENTIAL_ID`], the read-only token to
/// the one holding [`READ_CREDENTIAL_ID`]. A box is given those its identity holds and no other,
/// so a box of a work repository cannot read the personal account's private repositories through
/// the personal App. The identity's own write tokens are not placed as read tokens: a token goes
/// to a box only for a repository ticked on it, and only for the box's own repository or a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxReads {
    /// The App's per-owner read tokens (`read/<owner>`).
    pub app: bool,
    /// The read-only token (`read/_any`).
    pub read_token: bool,
}

/// [`BoxReads`] for `box_name`, read fresh. A box whose repository is in no identity, or in one
/// skein no longer has, gets neither: the owner removed the fleet-wide reads such a box used to keep
/// on 2026-12-10 (SKEIN-1643), and the Inbox asks which identity it belongs to
/// ([`identity_questions`]).
pub fn box_reads(box_name: &str) -> BoxReads {
    match box_own_identity(box_name) {
        RepoIdentity::Assigned(i) => BoxReads {
            app: i.credentials.iter().any(|c| c.id == APP_CREDENTIAL_ID),
            read_token: i.credentials.iter().any(|c| c.id == READ_CREDENTIAL_ID),
        },
        RepoIdentity::Unassigned | RepoIdentity::Unknown(_) => BoxReads {
            app: false,
            read_token: false,
        },
    }
}

/// Who a box commits as by its repository's identity: that identity's commit name and email, each
/// empty when the identity sets none or the repository has no identity (SKEIN-1601). The box's own
/// choice outranks it and the fleet's default stands in for an empty one (`fleet::box_identity`).
pub fn identity_committer(box_name: &str) -> (String, String) {
    match box_own_identity(box_name) {
        RepoIdentity::Assigned(i) => (
            i.commit_name.trim().to_string(),
            i.commit_email.trim().to_string(),
        ),
        _ => (String::new(), String::new()),
    }
}

/// The write tokens that may be handed out for `slug`, in order: those ticked for it, with no
/// problem, **of the repository's own identity** when it has one (SKEIN-1600; one-identity.md:
/// "a call about a repository of identity A never carries a credential of identity B"), and of
/// every identity when it has none. Whether a token file is behind each is the caller's to ask.
pub(super) fn tokens_ticked_for(slug: &str, whose: &RepoIdentity) -> Vec<WriteCredential> {
    let pool = match whose {
        RepoIdentity::Unassigned => write_credentials(),
        RepoIdentity::Assigned(i) => flat_write_tokens(&Identities {
            identities: vec![i.clone()],
        }),
        RepoIdentity::Unknown(_) => Vec::new(),
    };
    pool.into_iter().filter(|c| c.covers(slug)).collect()
}

// ───────────────────────────── choosing one for a repository added with none ─────────────────────────────

/// What [`choose_identity`] found for a repository added with no identity (SKEIN-1638; the owner's
/// decision D of 2026-12-09: "a repo's identity is picked automatically from which identity can
/// reach it; asked only when two can").
#[derive(Debug, Clone, PartialEq)]
pub enum IdentityChoice {
    /// Exactly one identity reaches it, and every other was asked and does not: this one, by id.
    One(String),
    /// More than one reaches it, by id. skein does not choose; the owner is asked
    /// ([`identity_questions`]), and `why` is the question.
    Several { ids: Vec<String>, why: String },
    /// No choice could be made — none reaches it, or GitHub could not be asked about one that
    /// might — and why, in a sentence.
    Undecided(String),
}

/// How a sentence names an identity: the owner's name for it, else its id.
fn identity_named(i: &Identity) -> String {
    match i.name.trim() {
        "" => i.id.clone(),
        name => name.to_string(),
    }
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// **Can identity `i` reach `slug`?** — so that it may act for it. `Ok(true)` when one of its
/// credentials reaches it: a write token ticked for it, or one GitHub was last measured to let push
/// there ([`WriteCredential::reaches_more`]), asked first because they cost nothing; then the GitHub
/// App, when `i` holds it, installed on `slug`; then each of its write tokens asked of GitHub's push
/// endpoint, which is how a classic token, or a fine-grained one granted `slug` but never ticked
/// for it, is found. `Err` when nothing reached it and some question could not be asked, with why.
///
/// Push, not read: every identity can read a public repository, so reading would pick nobody.
fn identity_reaches(i: &Identity, slug: &str) -> Result<bool, String> {
    let mut tokens: Vec<WriteCredential> = i
        .credentials
        .iter()
        .filter(|c| is_write_token(c))
        .cloned()
        .collect();
    tokens.iter_mut().for_each(settle);
    if tokens
        .iter()
        .any(|c| c.covers(slug) || c.reaches_more.iter().any(|r| same_repo(r, slug)))
    {
        return Ok(true);
    }
    let mut unasked: Option<String> = None;
    if i.credentials.iter().any(|c| c.id == APP_CREDENTIAL_ID) {
        match app_installed_on(slug) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(why) => unasked = Some(format!("the GitHub App: {why}")),
        }
    }
    for c in &tokens {
        let Some(token) = crate::secret::read(&credential_token_path(&c.id))
            .ok()
            .flatten()
        else {
            continue;
        };
        match crate::github::can_push_by_git(slug, &token) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(why) => unasked = Some(format!("the token {}: {why}", c.label)),
        }
    }
    match unasked {
        Some(why) => Err(why),
        None => Ok(false),
    }
}

/// Where a repository's identity is chosen, as the notes [`choose_identity_with`] keeps end: the
/// GitHub identities page lists which identity each repo uses, with Change beside each. The health
/// row that asks says it once in its fix, and leaves the sentence holding this out of each question.
pub const CHOOSE_STEP: &str = "with Change beside it, under Settings → GitHub identities";

/// **Which identity a repository added with none belongs to** (SKEIN-1638): each identity's reach
/// is tried ([`identity_reaches`]); exactly one that reaches it, with every other asked, is the
/// answer; more than one is a question for the owner; none, or an answer GitHub could not give,
/// leaves it without one and says why. Makes network calls, and is asked once, at add.
pub fn choose_identity(slug: &str) -> IdentityChoice {
    let ids = match load_identities() {
        Ok(ids) => ids,
        Err(why) => {
            return IdentityChoice::Undecided(format!(
                "skein cannot read your GitHub identities ({why}), so {slug} was added with no \
                 identity"
            ))
        }
    };
    choose_identity_with(&ids, slug, &mut identity_reaches)
}

/// [`choose_identity`] over `ids`, with each identity's reach answered by `reaches`.
pub(super) fn choose_identity_with(
    ids: &Identities,
    slug: &str,
    reaches: &mut dyn FnMut(&Identity, &str) -> Result<bool, String>,
) -> IdentityChoice {
    if ids.identities.is_empty() {
        return IdentityChoice::Undecided(format!(
            "skein has no GitHub identity yet, so {slug} was added with no identity and its boxes \
             get no GitHub access. Add an identity, and a token or the GitHub App to it, under \
             Settings → GitHub identities"
        ));
    }
    let mut reached: Vec<&Identity> = Vec::new();
    let mut unasked: Vec<String> = Vec::new();
    for i in &ids.identities {
        match reaches(i, slug) {
            Ok(true) => reached.push(i),
            Ok(false) => {}
            Err(why) => unasked.push(format!("{} ({why})", identity_named(i))),
        }
    }
    let named: Vec<String> = reached.iter().map(|i| identity_named(i)).collect();
    match (reached.as_slice(), unasked.is_empty()) {
        ([only], true) => IdentityChoice::One(only.id.clone()),
        ([_, _, ..], _) => IdentityChoice::Several {
            ids: reached.iter().map(|i| i.id.clone()).collect(),
            why: format!(
                "{} can each reach {slug}, so skein did not choose which of them acts for it. \
                 Choose one {CHOOSE_STEP}",
                and_list(&named)
            ),
        },
        (_, false) => IdentityChoice::Undecided(format!(
            "{}skein could not ask GitHub whether {} can reach {slug}, so it was added with no \
             identity. Choose one {CHOOSE_STEP}",
            match named.as_slice() {
                [] => String::new(),
                some => format!("{} can reach {slug}, but ", and_list(some)),
            },
            and_list(&unasked)
        )),
        ([], true) => IdentityChoice::Undecided(format!(
            "none of your GitHub identities ({}) can reach {slug}: no token of theirs is ticked \
             for it or can push to it, and no GitHub App of theirs is installed on it. It was \
             added with no identity and its boxes get no GitHub access; tick a token for it or \
             install the App on it, under Settings → GitHub identities",
            and_list(
                &ids.identities
                    .iter()
                    .map(identity_named)
                    .collect::<Vec<_>>()
            )
        )),
    }
}

/// **The identity a repo moved here from another machine acts as here** (SKEIN-1751,
/// `docs/designs/move-a-repo.md` §5): chosen as adding a repo chooses one ([`choose_identity`]),
/// since the identity it had there is that machine's and never travels. Exactly one reaching it is
/// given to it; more than one, or none, leave it with none and the sentence its page and the Inbox
/// put to the owner (`identity_note`, [`identity_questions`]), and its boxes run with no GitHub
/// token until one is picked ([`set_repo_identity`]). A repo that lives only on that machine has
/// no GitHub side to reach, so it is left for its page's own choice (`set_local_identity`). Asks
/// GitHub, so the import calls it once, before the row is written.
pub fn identity_on_arrival(repo: &mut crate::repos::Repo) {
    forget_identity(repo);
    let Some(slug) = slug_from_url(&repo.source) else {
        return;
    };
    match load_identities() {
        Ok(ids) => arrive_with(repo, &slug, &ids, &mut identity_reaches),
        Err(why) => {
            repo.identity_note = format!(
                "skein cannot read your GitHub identities here ({why}), so none acts for {}. Pick \
                 one; until then its boxes cannot push.",
                repo.id
            )
        }
    }
}

/// What a repo's identity was on the machine it left, none of which holds here.
fn forget_identity(repo: &mut crate::repos::Repo) {
    repo.identity = None;
    repo.identity_candidates = Vec::new();
    repo.identity_reads_only = false;
    repo.identity_note = String::new();
}

/// [`identity_on_arrival`] over `ids`, with each identity's reach answered by `reaches`.
pub(super) fn arrive_with(
    repo: &mut crate::repos::Repo,
    slug: &str,
    ids: &Identities,
    reaches: &mut dyn FnMut(&Identity, &str) -> Result<bool, String>,
) {
    forget_identity(repo);
    // Which identities GitHub could not be asked about: "none reaches it" is said only when every
    // one was asked.
    let mut unasked: Vec<String> = Vec::new();
    let choice = choose_identity_with(ids, slug, &mut |i, s| {
        let answer = reaches(i, s);
        if answer.is_err() {
            unasked.push(identity_named(i));
        }
        answer
    });
    let id = repo.id.clone();
    let named = |of: &[String]| {
        and_list(
            &of.iter()
                .map(|c| {
                    ids.identities
                        .iter()
                        .find(|i| &i.id == c)
                        .map(identity_named)
                        .unwrap_or_else(|| c.clone())
                })
                .collect::<Vec<_>>(),
        )
    };
    match choice {
        IdentityChoice::One(chosen) => answer_identity(repo, &chosen),
        IdentityChoice::Several { ids: reached, .. } => {
            repo.identity_note = format!(
                "{} can each reach {id} here, so skein did not choose which of them acts for it. \
                 Pick one; until then its boxes cannot push.",
                named(&reached)
            );
            repo.identity_candidates = reached;
        }
        IdentityChoice::Undecided(_) if unasked.is_empty() => {
            repo.identity_note = format!(
                "No identity here can reach {id}. Pick one; until then its boxes cannot push."
            );
        }
        IdentityChoice::Undecided(_) => {
            repo.identity_note = format!(
                "skein could not ask GitHub whether {} can reach {id}, so no identity here acts \
                 for it. Pick one; until then its boxes cannot push.",
                and_list(&unasked)
            );
        }
    }
}

/// **Every repository waiting for the owner to say which identity it belongs to**: a GitHub
/// repository with none, whose boxes therefore get no GitHub access at all (SKEIN-1643) — each as
/// the question to put, for the Inbox's health row. The note kept at add says why it has none when
/// there is one; reached by more than one identity, the question names them. Reads `repos.json`
/// only; no network.
pub fn identity_questions() -> Vec<String> {
    crate::repos::load_repos()
        .into_iter()
        .filter(|r| r.identity.as_deref().is_none_or(|id| id.trim().is_empty()))
        .filter(|r| r.identity_candidates.len() > 1 || repo_slug(r).is_some())
        .map(
            |r| match (r.identity_note.trim(), r.identity_candidates.len() > 1) {
                ("", true) => format!(
                "{} can be reached by more than one of your GitHub identities ({}); choose which \
                 acts for it",
                r.id,
                r.identity_candidates.join(", ")
            ),
                ("", false) => format!(
                "{} has no GitHub identity, so its boxes have no GitHub access; choose which of \
                 your identities acts for it",
                r.id
            ),
                (note, _) => note.to_string(),
            },
        )
        .collect()
}

/// The identity holding stored credential `id`, if one does.
pub fn identity_of_credential(id: &str) -> Option<String> {
    load_identities().ok()?.holding(id).map(|i| i.id.clone())
}

/// Record registered repository `slug` under the identity holding credential `id` — what a repo
/// card's choice of token says about whose repository it is. Best effort: the token is already
/// saved and works whatever this record says, so a failure is logged, not returned.
pub(super) fn record_repo_identity(slug: &str, credential: &str) {
    let Some(identity) = identity_of_credential(credential) else {
        return;
    };
    let wrote = crate::repos::update_repos(|repos| {
        for r in repos
            .iter_mut()
            .filter(|r| repo_slug(r).is_some_and(|s| same_repo(&s, slug)))
        {
            answer_identity(r, &identity);
        }
        Ok(())
    });
    if let Err(why) = wrote {
        eprintln!("skein: could not record {slug} under identity {identity}: {why}");
    }
}

/// Write `identity` as the one that acts for `r`, which is also the answer to the Inbox's question
/// about it ([`identity_questions`]): chosen now, so who reached it and whatever skein said at add
/// about not choosing are no longer true. The one place this is written, for a token given to a
/// repo ([`record_repo_identity`]) and for the owner's own choice on the identities page
/// ([`set_repo_identity`]).
fn answer_identity(r: &mut crate::repos::Repo, identity: &str) {
    r.identity = Some(identity.to_string());
    r.identity_candidates.clear();
    r.identity_note.clear();
}

/// Move registered repository `repo_id` to identity `identity`: the owner's "Change" beside a repo
/// on the identities page (SKEIN-1668). Answers the repository as it is recorded now.
///
/// Refused for an identity that does not exist, since a repository recorded under one is given
/// nothing at all ([`RepoIdentity::Unknown`]). What follows is the caller's: the tokens in the
/// repo's boxes are re-placed from the new identity at the next refresh, and a box that is running
/// keeps committing as the identity it started under until it restarts
/// (`fleet::box_identity` is read when a box starts).
pub fn set_repo_identity(repo_id: &str, identity: &str) -> Result<crate::repos::Repo, String> {
    let identity = identity.trim();
    let known = load_identities()?
        .identities
        .iter()
        .any(|i| i.id == identity);
    if !known {
        return Err(format!(
            "{identity:?} is not one of your GitHub identities, so {repo_id} keeps the one it had. \
             Choose one Settings → GitHub identities lists"
        ));
    }
    crate::repos::update_repos(|repos| {
        let Some(r) = repos.iter_mut().find(|r| r.id == repo_id) else {
            return Err(crate::repos::no_such_repo(repo_id));
        };
        answer_identity(r, identity);
        Ok(r.clone())
    })
}

/// Give repo `repo_id`, which lives only on this machine, an identity of the owner's choice, or
/// none (SKEIN-1605, plan 2.8): its page's "GitHub identity". `identity` is the identity's id, or
/// empty for none; `reads_only` is whether it is for reading only. Either left out (`None`) keeps
/// what the record has, read and written under the registry's lock. Answers the repo as recorded.
///
/// Refused for a repo with a remote, whose identity is the one that reaches it
/// ([`set_repo_identity`]) and is never for reading only, and for an identity that does not exist.
/// None clears reading only with it. What follows is the caller's, as for [`set_repo_identity`]: the repo's
/// boxes' tokens are re-placed at the next refresh, and a running box commits as before until it
/// restarts.
pub fn set_local_identity(
    repo_id: &str,
    identity: Option<&str>,
    reads_only: Option<bool>,
) -> Result<crate::repos::Repo, String> {
    let known: Vec<String> = load_identities()?
        .identities
        .into_iter()
        .map(|i| i.id)
        .collect();
    crate::repos::update_repos(|repos| {
        let Some(r) = repos.iter_mut().find(|r| r.id == repo_id) else {
            return Err(crate::repos::no_such_repo(repo_id));
        };
        if !r.machine_only {
            return Err(format!(
                "{repo_id} is on GitHub, so it acts as the identity that reaches it, in full; only \
                 a repo that lives only on this machine is given an identity for reading only"
            ));
        }
        let identity = match identity.map(str::trim) {
            Some("") => None,
            Some(id) if !known.iter().any(|k| k == id) => {
                return Err(format!(
                    "{id:?} is not one of your GitHub identities, so {repo_id} keeps what it had. \
                     Choose one Settings → GitHub identities lists"
                ))
            }
            Some(id) => Some(id.to_string()),
            None => r.identity.clone(),
        };
        r.identity_reads_only = identity.is_some() && reads_only.unwrap_or(r.identity_reads_only);
        match &identity {
            Some(id) => answer_identity(r, id),
            None => r.identity = None,
        }
        Ok(r.clone())
    })
}

/// What the owner may change about an identity. A field left out is left as it is.
#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
pub struct IdentityEdit {
    /// The name it is listed under. Not its id: see [`edit_identity`].
    #[serde(default)]
    pub name: Option<String>,
    /// Who its repos' boxes commit as. Both empty is the fleet's own committer.
    #[serde(default)]
    pub commit_name: Option<String>,
    #[serde(default)]
    pub commit_email: Option<String>,
}

/// A name an identity may be listed under, trimmed: something to read, on one line, that no other
/// identity is already called. `except` is the identity being renamed, which may keep its own.
fn identity_name(ids: &Identities, name: &str, except: Option<&str>) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("give the identity a name, so you can tell it from the others".into());
    }
    if name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err("an identity's name is one line of at most 60 characters".into());
    }
    let taken = ids.identities.iter().any(|i| {
        Some(i.id.as_str()) != except
            && (identity_named(i).eq_ignore_ascii_case(name) || i.id.eq_ignore_ascii_case(name))
    });
    match taken {
        true => Err(format!(
            "you already have an identity called {name}; give this one another name"
        )),
        false => Ok(name.to_string()),
    }
}

/// A committer's name and email, trimmed, or why git could not use them. Both may be empty.
fn committer(name: &str, email: &str) -> Result<(String, String), String> {
    let (name, email) = (name.trim(), email.trim());
    let odd = |s: &str| s.chars().any(|c| c.is_control() || c == '<' || c == '>');
    if odd(name) || name.chars().count() > 100 {
        return Err(
            "a commit name is one line of at most 100 characters, without < or >".to_string(),
        );
    }
    let plain = !odd(email) && !email.chars().any(char::is_whitespace);
    if !email.is_empty() && !(plain && email.contains('@') && email.chars().count() <= 200) {
        return Err(format!("{email:?} is not an email address"));
    }
    Ok((name.to_string(), email.to_string()))
}

/// Make an identity that holds nothing yet: "Add an identity" on the identities page (SKEIN-1668).
///
/// Its id is derived from the name once and never changes ([`edit_identity`]). `commit_name` and
/// `commit_email` are who its repos' boxes commit as, and both empty means the fleet's own
/// committer.
pub fn create_identity(edit: &IdentityEdit) -> Result<Identity, String> {
    update_identities(|ids| {
        let name = identity_name(ids, edit.name.as_deref().unwrap_or_default(), None)?;
        let (commit_name, commit_email) = committer(
            edit.commit_name.as_deref().unwrap_or_default(),
            edit.commit_email.as_deref().unwrap_or_default(),
        )?;
        let base = match repo_credential_id(&name) {
            id if id.is_empty() => "github".to_string(),
            id => id,
        };
        let id = std::iter::once(base.clone())
            .chain((2..).map(|n| format!("{base}-{n}")))
            .find(|id| !ids.identities.iter().any(|i| i.id == *id))
            .unwrap_or(base);
        let made = Identity {
            id,
            name,
            commit_name,
            commit_email,
            ..Default::default()
        };
        ids.identities.push(made.clone());
        Ok(made)
    })
}

/// Rename identity `id` or change who it commits as: "Edit" on the identities page (SKEIN-1668).
///
/// **The id does not change, and that is what makes a rename safe.** Everything that belongs to an
/// identity is tied to its id or to a credential's: a repository records the identity's id, a
/// token is a file named for its credential, and what is placed in a box is named for the
/// repository. So a rename orphans none of them, and a running box does not see it at all. A
/// changed committer is read when a box starts (`fleet::box_identity`), so a running box commits
/// as before until it restarts.
pub fn edit_identity(id: &str, edit: &IdentityEdit) -> Result<Identity, String> {
    update_identities(|ids| {
        let name = match &edit.name {
            Some(name) => Some(identity_name(ids, name, Some(id))?),
            None => None,
        };
        let Some(i) = ids.identities.iter_mut().find(|i| i.id == id) else {
            return Err(identity_gone(id));
        };
        let (commit_name, commit_email) = committer(
            edit.commit_name.as_deref().unwrap_or(&i.commit_name),
            edit.commit_email.as_deref().unwrap_or(&i.commit_email),
        )?;
        if let Some(name) = name {
            i.name = name;
        }
        i.commit_name = commit_name;
        i.commit_email = commit_email;
        Ok(i.clone())
    })
}

/// Put the GitHub App under identity `id`: "Use the GitHub App" on the identities page
/// (SKEIN-1668). The App is one credential ([`APP_CREDENTIAL_ID`]) and belongs to one identity, so
/// it leaves whichever held it, and that identity's repos then push with their tokens alone.
///
/// Only the App already set up on this machine: its id is in the settings and its key beside them
/// ([`app_credentials`]). Making one on GitHub and installing it is done on GitHub.
pub fn set_app_identity(id: &str) -> Result<Identity, String> {
    let app_id = crate::config::load_config()
        .github_app_id
        .trim()
        .to_string();
    if app_id.is_empty() {
        return Err(
            "skein has no GitHub App set up yet. Make one on GitHub, put its numeric id in \
             the settings as the GitHub App ID and its private key at github-app.pem in skein's \
             home, then choose this again"
                .into(),
        );
    }
    update_identities(|ids| {
        if !ids.identities.iter().any(|i| i.id == id) {
            return Err(identity_gone(id));
        }
        let mut app = None;
        for i in ids.identities.iter_mut() {
            if let Some(at) = i.credentials.iter().position(|c| c.id == APP_CREDENTIAL_ID) {
                app = Some(i.credentials.remove(at));
            }
        }
        let app = app.unwrap_or_else(|| WriteCredential {
            id: APP_CREDENTIAL_ID.into(),
            label: format!("GitHub App {app_id}"),
            kind: CredentialKind::App,
            ..Default::default()
        });
        match ids.identities.iter_mut().find(|i| i.id == id) {
            Some(i) => {
                i.credentials.push(app);
                Ok(i.clone())
            }
            None => Err(identity_gone(id)),
        }
    })
}

/// Record that the read token is set, or that it is gone, in the identities — the token itself is
/// written by [`set_read_pat`]. Set, it joins the first identity unless one already holds it.
pub(super) fn note_read_token(set: bool) -> Result<(), String> {
    update_identities(|ids| {
        let held = ids.holding(READ_CREDENTIAL_ID).is_some();
        match (set, held) {
            (true, false) => {
                let kind = read_pat()
                    .map(|t| token_kind(&t, false))
                    .unwrap_or_default();
                if ids.identities.is_empty() {
                    ids.identities.push(new_identity(&[], None));
                }
                ids.identities[0].credentials.push(WriteCredential {
                    id: READ_CREDENTIAL_ID.into(),
                    label: "read-only token".into(),
                    kind,
                    reads_only: true,
                    ..Default::default()
                });
            }
            (false, true) => {
                for i in ids.identities.iter_mut() {
                    i.credentials.retain(|c| c.id != READ_CREDENTIAL_ID);
                }
            }
            _ => {}
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitgate::testkit::*;

    fn digest(path: &std::path::Path) -> Vec<u8> {
        std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// **The move to identities, from a fixture of the files a fleet keeps today.**
    ///
    /// `github-pats.json` holds a token shared between two repositories, one token for a work
    /// repository, and one whose GitHub cannot be asked; the read token and an App are set; the
    /// fleet has a committer, carried by [`migrate_committer`] as the server's start does; three
    /// repositories are registered. What each assertion would catch:
    ///
    /// * the grouping — two logins must make two identities, and the token GitHub could not be
    ///   asked about its own: filing every credential under one identity fails "personal and work
    ///   are one identity";
    /// * the share becoming ticks — dropping `repos` beyond the first fails "lost its ticks";
    /// * the repositories — skipping `identity_that_served` fails the `repo identity` assertion, and
    ///   giving an App-only repo nothing fails it for `apponly`;
    /// * every secret in place — a migration that moved or rewrote a token file, or rewrote
    ///   `github-pats.json`, fails "a secret moved";
    /// * safe twice — a second run that wrote again fails "the second run changed the file";
    /// * and the tokens still being handed out for their ticks afterwards, from the new file.
    #[test]
    fn todays_files_become_identities_keeping_every_secret_in_place() {
        let (_lock, home, mut env) = fresh_home();
        env.set("SKEIN_FLEET_ROOT", home.join("boxes"));
        let pats = home.join("private/github-pats");
        std::fs::create_dir_all(&pats).unwrap();
        std::fs::write(
            home.join("github-pats.json"),
            r#"[
              {"id":"me-one","label":"me/one","repos":["me/one","me/two"],"shared":true,"reaches_more":["me/other"]},
              {"id":"corp-svc","label":"corp/svc","repos":["corp/svc"],"reaches_all":true},
              {"id":"me-old","label":"me/old","repos":["me/old"]}
            ]"#,
        )
        .unwrap();
        for (id, token) in [
            ("me-one", "skein-test-personal"),
            ("corp-svc", "skein-test-work"),
            ("me-old", "skein-test-unasked"),
        ] {
            crate::secret::write(&pats.join(id), &Secret::new(token)).unwrap();
        }
        set_read_pat("skein-test-read").unwrap();
        let mut config = crate::config::load_config();
        config.github_app_id = "12345".into();
        crate::config::save_config(&config).unwrap();
        // The committer a config.json written before SKEIN-1735 carries, which `Config` no longer
        // has a field for.
        let mut raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(crate::config::config_json()).unwrap())
                .unwrap();
        raw["git_name"] = "Pat Person".into();
        raw["git_email"] = "pat@example.invalid".into();
        std::fs::write(crate::config::config_json(), raw.to_string()).unwrap();
        let repo = |id: &str, slug: &str| crate::repos::Repo {
            id: id.into(),
            source: format!("https://github.com/{slug}.git"),
            ..Default::default()
        };
        crate::repos::save_repos(&[
            repo("two", "me/two"),
            repo("svc", "corp/svc"),
            repo("apponly", "me/apponly"),
        ])
        .unwrap();
        // Remove the identities file the read token's note made, so this is today's fleet.
        let _ = std::fs::remove_file(home.join("identities.json"));

        let secrets = ["github-pats.json", "private/github-read-token"]
            .iter()
            .map(|f| home.join(f))
            .chain(
                ["me-one", "corp-svc", "me-old"]
                    .iter()
                    .map(|id| pats.join(id)),
            )
            .collect::<Vec<_>>();
        let before: Vec<Vec<u8>> = secrets.iter().map(|p| digest(p)).collect();

        let mut login_of = |t: &Secret| match t.expose() {
            "skein-test-personal" | "skein-test-read" => Some("Me".into()),
            "skein-test-work" => Some("corp-me".into()),
            _ => None,
        };
        let said = migrate_identities_with(&mut login_of, Some("me".into()))
            .unwrap()
            .expect("the first run did nothing");
        assert!(
            !said.contains("skein-test"),
            "the log line carries a token: {said}"
        );
        // And the next step of the same start, which is what carries the committer.
        migrate_committer()
            .unwrap()
            .expect("the committer was not moved");

        let ids = load_identities().unwrap();
        let shape: Vec<(String, Vec<String>)> = ids
            .identities
            .iter()
            .map(|i| {
                (
                    i.id.clone(),
                    i.credentials.iter().map(|c| c.id.clone()).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (
                    "me".to_string(),
                    vec!["me-one".into(), "read".into(), "app".into()]
                ),
                ("corp-me".to_string(), vec!["corp-svc".into()]),
                ("github".to_string(), vec!["me-old".into()]),
            ],
            "personal and work are one identity, or a credential went to the wrong one"
        );
        let me = &ids.identities[0];
        assert_eq!(
            (
                me.name.as_str(),
                me.commit_name.as_str(),
                me.commit_email.as_str()
            ),
            ("Me", "Pat Person", "pat@example.invalid"),
            "the fleet's committer did not become the identity's"
        );
        let cred = |id: &str| {
            ids.identities
                .iter()
                .flat_map(|i| i.credentials.iter())
                .find(|c| c.id == id)
                .unwrap()
                .clone()
        };
        assert_eq!(cred("me-one").repos, ["me/one", "me/two"], "lost its ticks");
        assert_eq!(
            (
                cred("corp-svc").kind,
                cred("corp-svc").reaches_all,
                cred("me-one").reaches_more.clone()
            ),
            (CredentialKind::Classic, true, vec!["me/other".to_string()]),
            "the kind or the measured reach was lost"
        );
        assert_eq!(cred("me-one").kind, CredentialKind::FineGrained);
        assert!(cred("read").reads_only && cred("app").kind == CredentialKind::App);

        let identity_of = |id: &str| {
            crate::repos::load_repos()
                .into_iter()
                .find(|r| r.id == id)
                .and_then(|r| r.identity)
        };
        for (repo, want) in [("two", "me"), ("svc", "corp-me"), ("apponly", "me")] {
            assert_eq!(
                identity_of(repo).as_deref(),
                Some(want),
                "repo identity: {repo}"
            );
        }

        let after: Vec<Vec<u8>> = secrets.iter().map(|p| digest(p)).collect();
        assert!(before == after, "a secret moved or was rewritten");

        let written = digest(&home.join("identities.json"));
        assert!(
            !String::from_utf8_lossy(&written).contains("skein-test"),
            "identities.json holds a token"
        );
        let mut asked_again = false;
        let again = migrate_identities_with(
            &mut |_| {
                asked_again = true;
                None
            },
            None,
        )
        .unwrap();
        assert!(again.is_none() && !asked_again);
        assert_eq!(
            digest(&home.join("identities.json")),
            written,
            "the second run changed the file"
        );

        // And the new file is what is read: each token for exactly its ticks.
        for (slug, id) in [
            ("me/one", "me-one"),
            ("me/two", "me-one"),
            ("corp/svc", "corp-svc"),
        ] {
            let (c, _) = credential_for(slug).unwrap_or_else(|| panic!("{slug} lost its token"));
            assert_eq!(c.id, id, "{slug}");
        }
        assert!(credential_for("me/other").is_none());
        assert!(
            write_credentials().iter().all(is_write_token),
            "the App or the read token is listed as a write token"
        );
    }

    /// **The fleet's committer moves onto the identities once, and leaves `config.json`.**
    ///
    /// What each assertion would catch: running before `identities.json` exists and dropping the
    /// keys anyway fails "dropped with nothing to carry it"; giving the committer to an identity a
    /// person already set fails "overwrote a committer somebody set"; skipping one with none fails
    /// "an identity with no committer"; leaving the keys in the file fails "still in config.json";
    /// and a second run that did anything fails "the second run".
    #[test]
    fn the_fleets_committer_moves_onto_identities_with_none_and_leaves_the_config() {
        let (_lock, home, mut env) = fresh_home();
        env.set("SKEIN_FLEET_ROOT", home.join("boxes"));
        let mut config = crate::config::load_config();
        config.github_app_id = "12345".into();
        crate::config::save_config(&config).unwrap();
        let mut raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(crate::config::config_json()).unwrap())
                .unwrap();
        raw["git_name"] = " Pat Person ".into();
        raw["git_email"] = "pat@example.invalid".into();
        std::fs::write(crate::config::config_json(), raw.to_string()).unwrap();
        let _ = std::fs::remove_file(identities_path());

        assert_eq!(migrate_committer().unwrap(), None);
        assert!(
            std::fs::read_to_string(crate::config::config_json())
                .unwrap()
                .contains("git_name"),
            "dropped with nothing to carry it"
        );

        let person = |id: &str, name: &str, email: &str| Identity {
            id: id.into(),
            name: id.into(),
            commit_name: name.into(),
            commit_email: email.into(),
            ..Default::default()
        };
        crate::util::update_json(&identities_path(), |ids: &mut Identities| {
            ids.identities = vec![
                person("bare", "", ""),
                person("set", "Someone Else", "else@example.invalid"),
            ];
            Ok(())
        })
        .unwrap();

        let said = migrate_committer().unwrap().expect("the move did nothing");
        assert!(said.contains("bare") && !said.contains("set"), "{said}");
        let ids = load_identities().unwrap();
        let committer = |id: &str| {
            let i = ids.identities.iter().find(|i| i.id == id).unwrap();
            (i.commit_name.clone(), i.commit_email.clone())
        };
        assert_eq!(
            committer("bare"),
            ("Pat Person".to_string(), "pat@example.invalid".to_string()),
            "an identity with no committer did not get the fleet's"
        );
        assert_eq!(
            committer("set"),
            (
                "Someone Else".to_string(),
                "else@example.invalid".to_string()
            ),
            "overwrote a committer somebody set"
        );
        let text = std::fs::read_to_string(crate::config::config_json()).unwrap();
        assert!(
            !text.contains("git_name") && !text.contains("git_email"),
            "still in config.json: {text}"
        );
        assert_eq!(
            crate::config::load_config().github_app_id,
            "12345",
            "the config's other settings were lost"
        );

        let written = std::fs::read(identities_path()).unwrap();
        assert_eq!(migrate_committer().unwrap(), None, "the second run");
        assert_eq!(
            std::fs::read(identities_path()).unwrap(),
            written,
            "the second run"
        );
    }

    /// **A token stored after the move goes to the identity of the repository it is for**, and
    /// one for a repository with none goes to the first identity. What fails it: `put_back` filing
    /// every new credential under the first identity — the work repository's token then lands in
    /// the personal identity.
    #[test]
    fn a_new_token_goes_to_the_identity_of_its_repository() {
        let (_lock, home, mut env) = fresh_home();
        env.set("SKEIN_FLEET_ROOT", home.join("boxes"));
        std::fs::write(
            home.join("identities.json"),
            r#"{"identities":[{"id":"me","name":"me"},{"id":"work","name":"work"}]}"#,
        )
        .unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "svc".into(),
            source: "https://github.com/corp/svc.git".into(),
            identity: Some("work".into()),
            ..Default::default()
        }])
        .unwrap();
        let work = store_repo_token("corp/svc", "skein-test-work").unwrap();
        let mine = store_repo_token("me/thing", "skein-test-mine").unwrap();
        assert_eq!(identity_of_credential(&work).as_deref(), Some("work"));
        assert_eq!(identity_of_credential(&mine).as_deref(), Some("me"));
    }

    /// **What each of a machine-only repo's three identity choices gives its box** (SKEIN-1605):
    /// none, nothing (as before); in full, the identity's read token, its committer and the write
    /// token of a repo of that identity it was granted, so it can push and open pull requests
    /// there; for reading only, the read token and the committer, the grant's token taken back and
    /// every write refused with the reason, which is what the Inbox shows beside the request.
    ///
    /// Planted and watched to fail it: `box_own_identity` without its machine-only arm (full gets
    /// no read token or committer), `refresh_tokens` serving grants when `box_reads_only` (the
    /// grant is tried, refused, and leaves a reason file), `local_grant_identity` without its reading-only arm (reading
    /// only's grant is not refused), and `set_local_identity` without its `machine_only` refusal.
    #[test]
    fn a_machine_only_repos_identity_gives_its_box_all_of_it_reading_only_or_nothing() {
        let (_lock, _home, mut env) = fresh_home();
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        let _warden = crate::testutil::no_warden();
        update_identities(|ids| {
            ids.identities = ["work", "bot"]
                .iter()
                .map(|id| Identity {
                    id: id.to_string(),
                    name: id.to_string(),
                    commit_name: format!("{id} committer"),
                    commit_email: format!("{id}@example.invalid"),
                    ..Default::default()
                })
                .collect();
            Ok(())
        })
        .unwrap();
        // The read token lands under the first identity, `work`.
        set_read_pat("skein-test-read").unwrap();
        set_write_credential_under(Some("work"), "work-pat", "work", &["acme/other".into()])
            .unwrap();
        set_credential_token("work-pat", "skein-test-pat").unwrap();
        set_write_credential_under(Some("bot"), "bot-pat", "bot", &["acme/bots".into()]).unwrap();
        set_credential_token("bot-pat", "skein-test-bot").unwrap();
        let github = |id: &str, slug: &str, identity: &str| crate::repos::Repo {
            id: id.into(),
            source: format!("https://github.com/{slug}.git"),
            identity: Some(identity.into()),
            ..Default::default()
        };
        crate::repos::save_repos(&[
            crate::repos::Repo {
                id: "notes".into(),
                machine_only: true,
                ..Default::default()
            },
            github("other", "acme/other", "work"),
            github("bots", "acme/bots", "bot"),
        ])
        .unwrap();
        crate::state::access::update_grants(&grants_path(), |all| {
            all.push(Grant {
                box_name: "notes-main".into(),
                repo: "acme/other".into(),
                granted: chrono::Utc::now().to_rfc3339(),
                expires: String::new(),
            });
            Ok(())
        })
        .unwrap();
        let held = || -> Vec<String> {
            refresh_tokens("notes-main");
            let dir = box_tokens_dir(&crate::util::Name::new("notes-main").unwrap());
            let mut found = Vec::new();
            for sub in [dir.clone(), dir.join("read")] {
                for entry in std::fs::read_dir(&sub).into_iter().flatten().flatten() {
                    if entry.path().is_file() {
                        found.push(entry.file_name().to_string_lossy().into_owned());
                    }
                }
            }
            found.sort();
            found
        };

        // None: nothing, and every grant refused.
        assert_eq!(held(), Vec::<String>::new(), "none: the box holds a token");
        assert_eq!(
            identity_committer("notes-main"),
            (String::new(), String::new())
        );
        let why = grant_refusal("notes-main", "acme/other").expect("none: a grant is served");
        assert!(why.contains("has no GitHub identity"), "{why}");

        // In full: as a GitHub repo's box of `work` would be, and still within `work`.
        let repo = set_local_identity("notes", Some("work"), Some(false)).unwrap();
        assert_eq!(
            (repo.identity.as_deref(), repo.identity_reads_only),
            (Some("work"), false)
        );
        assert_eq!(held(), ["_any", "acme%2Fother"], "in full");
        assert_eq!(
            identity_committer("notes-main"),
            ("work committer".into(), "work@example.invalid".into())
        );
        assert_eq!(grant_refusal("notes-main", "acme/other"), None);
        let why = grant_refusal("notes-main", "acme/bots").expect("another identity's repo");
        assert!(why.contains("stays within one identity"), "{why}");

        // For reading only: the read token and the committer; the grant's token is taken back.
        set_local_identity("notes", None, Some(true)).unwrap();
        assert_eq!(held(), ["_any"], "reading only");
        // Not served at all, rather than served and failed: a failed grant leaves the box a reason
        // the credential helper reads out with "ask the person to store a token", which no token
        // would fix here.
        assert!(
            !std::path::Path::new(&token_reason_file(
                &crate::util::Name::new("notes-main").unwrap(),
                "acme/other"
            ))
            .exists(),
            "reading only: the grant was tried and failed"
        );
        assert_eq!(identity_committer("notes-main").0, "work committer");
        let why = grant_refusal("notes-main", "acme/other").expect("reading only: a grant");
        assert!(
            why.contains("given work for reading only") && why.contains("in full on its page"),
            "{why}"
        );

        // None again clears reading only with the identity.
        let repo = set_local_identity("notes", Some(""), None).unwrap();
        assert_eq!((repo.identity, repo.identity_reads_only), (None, false));
        assert_eq!(held(), Vec::<String>::new(), "none again");

        // Refused, with nothing written: a repo on GitHub, and an identity that is not one.
        let why = set_local_identity("other", Some("work"), Some(true)).unwrap_err();
        assert!(
            why.contains("only a repo that lives only on this machine"),
            "{why}"
        );
        let why = set_local_identity("notes", Some("nobody"), None).unwrap_err();
        assert!(
            why.contains("not one of your GitHub identities")
                && why.contains("Settings → GitHub identities lists"),
            "{why}"
        );
        // And each refusal of something not there names where the ones there are listed.
        let why = set_local_identity("ghost", Some("work"), None).unwrap_err();
        assert!(
            why.contains("the rail lists the ones this machine holds"),
            "{why}"
        );
        let why = edit_identity("nobody", &IdentityEdit::default()).unwrap_err();
        assert!(
            why.contains("no identity \"nobody\"")
                && why.contains("Settings → GitHub identities lists"),
            "{why}"
        );
        let repos = crate::repos::load_repos();
        assert!(repos.iter().all(|r| !r.identity_reads_only), "{repos:?}");
        assert_eq!(repos[0].identity, None);
    }

    /// **A repo moved here is given the one identity here that reaches it, and otherwise the
    /// sentence its page asks with** (SKEIN-1751, `docs/designs/move-a-repo.md` §5 and its
    /// failure table). What fails it: keeping the identity it had on the machine it left
    /// (`there`); choosing the first of two that reach it; a note that does not say none here
    /// reaches it in the design's words; saying none reaches it when GitHub could not be asked
    /// about one; or asking about a repo that lives only on that machine, which its page asks
    /// about by its own rules.
    #[test]
    fn a_repo_moved_here_is_given_the_identity_here_that_reaches_it_or_is_asked() {
        let ids = Identities {
            identities: vec![
                Identity {
                    id: "me".into(),
                    name: "Personal".into(),
                    ..Default::default()
                },
                Identity {
                    id: "work".into(),
                    name: "Work".into(),
                    ..Default::default()
                },
            ],
        };
        let moved = || crate::repos::Repo {
            id: "synapse".into(),
            source: "https://github.com/acme/synapse.git".into(),
            identity: Some("there".into()),
            identity_note: "a note from there".into(),
            ..Default::default()
        };
        let arrive = |reach: &dyn Fn(&str) -> Result<bool, String>| {
            let mut repo = moved();
            arrive_with(&mut repo, "acme/synapse", &ids, &mut |i, _| reach(&i.id));
            repo
        };

        let one = arrive(&|id| Ok(id == "work"));
        assert_eq!(one.identity.as_deref(), Some("work"));
        assert_eq!(one.identity_note, "", "{one:?}");

        let two = arrive(&|_| Ok(true));
        assert_eq!(two.identity, None, "one of two was chosen: {two:?}");
        assert_eq!(two.identity_candidates, ["me", "work"]);
        assert!(
            two.identity_note
                .starts_with("Personal and Work can each reach synapse here"),
            "{}",
            two.identity_note
        );

        let none = arrive(&|_| Ok(false));
        assert_eq!(none.identity, None);
        assert_eq!(
            none.identity_note,
            "No identity here can reach synapse. Pick one; until then its boxes cannot push."
        );

        let unasked = arrive(&|id| match id {
            "me" => Err("GitHub did not answer".into()),
            _ => Ok(false),
        });
        assert_eq!(unasked.identity, None);
        assert!(
            unasked
                .identity_note
                .starts_with("skein could not ask GitHub whether Personal can reach synapse"),
            "said none reaches it while one was not asked: {}",
            unasked.identity_note
        );

        // A repo with no GitHub side: nothing asked, and nothing carried over from there.
        let mut local = crate::repos::Repo {
            source: String::new(),
            machine_only: true,
            ..moved()
        };
        identity_on_arrival(&mut local);
        assert_eq!((local.identity, local.identity_note), (None, String::new()));
    }
}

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
//! **Until the file exists**, the read token and the App set up in `config.json` are what skein
//! has: they are made into one identity in memory on every read ([`load_identities`]), and the
//! first write makes the file from them, so neither is lost by writing it. The server-start move
//! that filed them by the GitHub login each answers as went once every install had the file
//! (SKEIN-1513). The flat `github-pats.json` that came before
//! identities is not read: every install had moved off it when SKEIN-1513 cut its reader.
//!
//! Which credential a box is given for a repository is chosen by the repository's identity
//! ([`repo_identity`], SKEIN-1600): only that identity's credentials, the App first when it owns
//! the App, its token ticked for the repository as the fallback ([`mint_token_from`]). A
//! repository in no identity keeps the order it always had: the first token ticked for it, then
//! the App.

use super::*;
pub use crate::state::identities::{CredentialKind, Identities, Identity, WriteCredential};

/// The id of the credential that stands for the GitHub App in the identity it belongs to. No
/// dash, so no repository's own credential id ([`repo_credential_id`]) can be it.
pub const APP_CREDENTIAL_ID: &str = "app";

/// The id of the credential that stands for the read-only token (`github-read-token`). No dash,
/// for the same reason.
pub const READ_CREDENTIAL_ID: &str = "read";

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

impl Identities {
    /// The identity that holds credential `id`, if any does.
    pub fn holding(&self, credential: &str) -> Option<&Identity> {
        self.identities
            .iter()
            .find(|i| i.credentials.iter().any(|c| c.id == credential))
    }
}

/// Is this credential a token skein hands to boxes for the repositories ticked on it: not the App,
/// whose tokens are minted, and not the read token, which is placed for reading only.
pub(super) fn is_write_token(c: &WriteCredential) -> bool {
    c.kind != CredentialKind::App && !c.reads_only
}

/// Is this credential a token stored for reading the repositories ticked on it, and never to push:
/// what a grant for reading only is served with. Not [`READ_CREDENTIAL_ID`], which is ticked for
/// nothing and goes to every box of its identity.
pub(super) fn is_reading_token(c: &WriteCredential) -> bool {
    c.reads_only && c.kind != CredentialKind::App && c.id != READ_CREDENTIAL_ID
}

/// Is this credential a token kept in `github-pats/` and ticked for repositories, to push or to
/// read only?
fn is_stored_token(c: &WriteCredential) -> bool {
    is_write_token(c) || is_reading_token(c)
}

/// Fields that are derived rather than stored, put right on everything read.
fn settle(c: &mut WriteCredential) {
    // `shared` says only that a token is ticked for several repositories, which the cockpit's
    // sentences about a token used by several repos still read.
    c.shared = c.repos.len() > 1;
    if c.reaches_all && c.kind == CredentialKind::FineGrained {
        c.kind = CredentialKind::Classic;
    }
}

/// Every identity, read fresh.
///
/// `identities.json` once it exists. Before it does, the read token and the App in one identity,
/// in memory only ([`first_identities`]). An unreadable file is an error, a sentence naming the file,
/// never "no identities": the pages, health and doctor say it ([`identities_unread`]), what boxes
/// hold and what repositories record is left as it is ([`RepoIdentity::Unread`]), and the writers
/// refuse.
pub fn load_identities() -> Result<Identities, String> {
    match crate::state::identities::read(&crate::config::skein_home()) {
        Ok(Some(found)) => Ok(found),
        Ok(None) => first_identities(),
        Err(why) => Err(why),
    }
    .map_err(|why| format!("skein cannot read your GitHub identities ({why})"))
}

pub use crate::state::locks::Unread;

/// [`Unread`] while [`load_identities`] fails, and `None` when it reads, an empty list
/// included. The one place the pages, health and doctor say it from.
pub fn identities_unread() -> Option<Unread> {
    let why = load_identities().err()?;
    Some(Unread {
        says: format!(
            "{why}. Nothing about them has changed: skein leaves the file, and each repo's \
             identity, as they are"
        ),
        fix:
            "make that file readable by the user skein runs as (owned by it, mode 600), or if its \
              contents are damaged, repair them or put back a copy. skein reads it again by \
              itself, with no restart. Do not delete it: every repo would then need its identity \
              chosen again"
                .into(),
    })
}

/// Read-modify-write `identities.json` under its lock, making it first (offline) if it does not
/// exist yet, so a write never drops the read token or the App.
pub(super) fn update_identities<R>(
    f: impl FnOnce(&mut Identities) -> Result<R, String>,
) -> Result<R, String> {
    let done = crate::state::identities::update(&crate::config::skein_home(), first_identities, f);
    crate::reconcile::happened(crate::reconcile::Happened::Identities);
    done
}

/// Every write token across every identity, in order, with the derived fields settled.
pub(super) fn flat_write_tokens(ids: &Identities) -> Vec<WriteCredential> {
    let mut found = flat_stored_tokens(ids);
    found.retain(is_write_token);
    found
}

/// Every stored token ticked for repositories, across every identity, in order: those to push with
/// and those for reading only.
pub(super) fn flat_stored_tokens(ids: &Identities) -> Vec<WriteCredential> {
    ids.identities
        .iter()
        .flat_map(|i| i.credentials.iter())
        .filter(|c| is_stored_token(c))
        .cloned()
        .map(|mut c| {
            settle(&mut c);
            c
        })
        .collect()
}

/// [`update_identities`] for the code that thinks in stored tokens: `f` is handed every one, those
/// for reading only among them ([`WriteCredential::reads_only`]),
/// as one list, as `github-pats.json` was, and what it leaves is put back where each came from. A
/// token that is new goes to the identity of the repository it is ticked for, when that repository
/// has one; else to the first identity; else to a new one.
pub(super) fn update_credentials<R>(
    f: impl FnOnce(&mut Vec<WriteCredential>) -> Result<R, String>,
) -> Result<R, String> {
    update_identities(|ids| {
        let mut flat = flat_stored_tokens(ids);
        let out = f(&mut flat)?;
        put_back(ids, flat, None)?;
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
        let mut flat = flat_stored_tokens(ids);
        let out = f(&mut flat)?;
        put_back(ids, flat, Some(home))?;
        Ok(out)
    })
}

/// Put the stored tokens back where each came from. One that is new goes to `home` when the caller
/// named an identity for it, and otherwise where [`home_for`] says.
fn put_back(
    ids: &mut Identities,
    flat: Vec<WriteCredential>,
    home: Option<usize>,
) -> Result<(), String> {
    let owner: Vec<(String, usize)> = ids
        .identities
        .iter()
        .enumerate()
        .flat_map(|(n, i)| {
            i.credentials
                .iter()
                .filter(|c| is_stored_token(c))
                .map(move |c| (c.id.clone(), n))
        })
        .collect();
    for i in ids.identities.iter_mut() {
        i.credentials.retain(|c| !is_stored_token(c));
    }
    for mut c in flat {
        settle(&mut c);
        let n = match owner.iter().find(|(id, _)| *id == c.id) {
            Some((_, n)) => *n,
            None => match home {
                Some(n) => n,
                None => home_for(ids, &c)?,
            },
        };
        ids.identities[n].credentials.push(c);
    }
    Ok(())
}

/// Where a new credential goes: the identity its first ticked repository is recorded under, else
/// the first identity, else a new one. `Err` when the repo list cannot be read: a token filed under
/// the wrong identity would serve that one's boxes.
fn home_for(ids: &mut Identities, c: &WriteCredential) -> Result<usize, String> {
    let recorded = match c.repos.first() {
        None => None,
        Some(slug) => crate::repos::load_repos()?
            .into_iter()
            .find(|r| repo_slug(r).is_some_and(|s| same_repo(&s, slug)))
            .and_then(|r| r.identity),
    };
    if let Some(n) = recorded.and_then(|id| ids.identities.iter().position(|i| i.id == id)) {
        return Ok(n);
    }
    if ids.identities.is_empty() {
        ids.identities.push(new_identity(&[], None));
    }
    Ok(0)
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

/// Identities made from what skein keeps before they exist: `github-read-token` and the App in
/// `config.json`, together in one identity named "GitHub". Reads the token only to tell its kind;
/// writes nothing. An error when either is there and cannot be read: what [`update_identities`]
/// writes from this is the whole list, so one missing from it would be lost.
fn first_identities() -> Result<Identities, String> {
    let mut credentials = Vec::new();
    if let Some(token) = crate::secret::read(&read_pat_path())? {
        credentials.push(WriteCredential {
            id: READ_CREDENTIAL_ID.into(),
            label: "read-only token".into(),
            kind: token_kind(&token, false),
            reads_only: true,
            ..Default::default()
        });
    }
    let app_id = crate::state::settings::read(&crate::config::skein_home())?
        .unwrap_or_default()
        .github_app_id
        .trim()
        .to_string();
    if !app_id.is_empty() {
        credentials.push(WriteCredential {
            id: APP_CREDENTIAL_ID.into(),
            label: format!("GitHub App {app_id}"),
            kind: CredentialKind::App,
            ..Default::default()
        });
    }
    let mut ids = Identities::default();
    if !credentials.is_empty() {
        let mut one = new_identity(&[], None);
        one.credentials = credentials;
        ids.identities.push(one);
    }
    Ok(ids)
}

/// Whose repository `slug` is, as its registry entry says (`Repo::identity`).
#[derive(Debug, Clone, PartialEq)]
pub enum RepoIdentity {
    /// No registered repository has this slug, or none of those that do has been given an
    /// identity. On the host every credential is a candidate, in the order the file holds them, as
    /// before identities existed; a box of such a repository is given nothing (SKEIN-1643).
    Unassigned,
    /// The owner said no identity acts for it ([`crate::repos::Repo::no_identity`]). Nothing is a
    /// candidate, on the host or in a box, and nobody is asked.
    Declined,
    /// The identity the owner assigned. Only its credentials are candidates.
    Assigned(Identity),
    /// An identity is recorded, but `identities.json` holds none with that id (removed, or the file
    /// hand-edited). Nothing is a candidate: acting with another identity's credential is exactly
    /// what the assignment rules out.
    Unknown(String),
    /// An identity is recorded, and `identities.json` cannot be read, so whether skein still has it
    /// is not known: why, as a sentence. Nothing new is given out, and nothing a box holds is
    /// taken for it ([`refresh_tokens`]).
    Unread(String),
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
            RepoIdentity::Unassigned | RepoIdentity::Declined | RepoIdentity::Unread(_) => {
                String::new()
            }
            RepoIdentity::Assigned(i) if !i.name.trim().is_empty() => i.name.trim().to_string(),
            RepoIdentity::Assigned(i) => i.id.clone(),
            RepoIdentity::Unknown(id) => id.clone(),
        }
    }
}

/// The identity repository `slug` belongs to, read fresh: the first registered repository with
/// this slug that has one, else [`RepoIdentity::Declined`] when the owner said none acts for one of
/// them. An unreadable `identities.json` answers [`RepoIdentity::Unread`] for one that has an
/// identity recorded, and an unreadable repo list for every one.
pub fn repo_identity(slug: &str) -> RepoIdentity {
    let repos = match crate::repos::load_repos() {
        Ok(repos) => repos,
        Err(why) => return RepoIdentity::Unread(why),
    };
    let mut declined = false;
    let mut recorded = None;
    for r in repos {
        if repo_slug(&r).is_some_and(|s| same_repo(&s, slug)) {
            declined |= has_declined(&r);
            recorded = recorded.or(r.identity);
        }
    }
    match recorded_identity(recorded) {
        RepoIdentity::Unassigned if declined => RepoIdentity::Declined,
        found => found,
    }
}

/// Did the owner say no identity acts for `r`? An identity recorded beside it wins.
fn has_declined(r: &crate::repos::Repo) -> bool {
    r.no_identity && !r.machine_only && is_unset(&r.identity)
}

fn is_unset(identity: &Option<String>) -> bool {
    identity.as_deref().is_none_or(|id| id.trim().is_empty())
}

/// **The identity box `box_name` acts as**, from its own repository (SKEIN-1605): a GitHub
/// repository's by its slug ([`repo_identity`]), and one that lives only on this machine by its
/// own record, which is the owner's choice on its page since it has no slug for an identity to
/// reach. Whether a machine-only repo's identity is for reading only is [`box_reads_only`]'s.
pub fn box_own_identity(box_name: &str) -> RepoIdentity {
    match crate::repos::repo_for_box(box_name) {
        Err(why) => RepoIdentity::Unread(why),
        Ok(Some(r)) if r.machine_only => recorded_identity(r.identity),
        // By its own record, so another registration of the same repository lends it nothing.
        Ok(Some(r)) if has_declined(&r) => RepoIdentity::Declined,
        Ok(repo) => repo_identity(&repo.and_then(|r| repo_slug(&r)).unwrap_or_default()),
    }
}

/// Is box `box_name` of a repo that lives only on this machine and was given its identity for
/// reading only (`Repo::identity_reads_only`)? Such a box holds the identity's read tokens and
/// commits as it, and is given write access to nothing ([`grant_identity`]).
pub fn box_reads_only(box_name: &str) -> bool {
    crate::repos::repo_for_box(box_name)
        .ok()
        .flatten()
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
        Err(why) => RepoIdentity::Unread(why),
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
/// skein no longer has, gets neither (the owner's decision of 2026-12-10, SKEIN-1643): no read is
/// fleet-wide, and the Inbox asks which identity it belongs to
/// ([`identity_questions`]). Nor does one whose identity cannot be read, which keeps the read tokens
/// it was given ([`refresh_tokens`]).
pub fn box_reads(box_name: &str) -> BoxReads {
    match box_own_identity(box_name) {
        RepoIdentity::Assigned(i) => BoxReads {
            app: i.credentials.iter().any(|c| c.id == APP_CREDENTIAL_ID),
            read_token: i.credentials.iter().any(|c| c.id == READ_CREDENTIAL_ID),
        },
        RepoIdentity::Unassigned
        | RepoIdentity::Declined
        | RepoIdentity::Unknown(_)
        | RepoIdentity::Unread(_) => BoxReads {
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
        RepoIdentity::Declined | RepoIdentity::Unknown(_) | RepoIdentity::Unread(_) => Vec::new(),
    };
    let mut ticked: Vec<WriteCredential> = pool.into_iter().filter(|c| c.covers(slug)).collect();
    // The token the owner chose for the repo goes first (`Repo::token`); the rest keep their order.
    if let Some(chosen) = repo_token(slug) {
        if let Some(at) = ticked.iter().position(|c| c.id == chosen) {
            let it = ticked.remove(at);
            ticked.insert(0, it);
        }
    }
    ticked
}

/// The token the owner chose for the repository `slug` pushes with (`Repo::token`), if any. None
/// while the repo list cannot be read, when no token is handed out for it ([`RepoIdentity::Unread`]).
fn repo_token(slug: &str) -> Option<String> {
    crate::repos::load_repos()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| repo_slug(r).is_some_and(|s| same_repo(&s, slug)))
        .find_map(|r| r.token)
        .filter(|t| !t.trim().is_empty())
}

/// Choose which of its identity's tokens `repo` pushes with, on its record (`Repo::token`, SKEIN-1988): `token` is a credential id, or empty to go back to the first one
/// ticked. Refused for a token that is not one of the repo's identity's tokens ticked for it,
/// since choosing allows nothing: ticking is how a token is allowed for a repo. What follows is the
/// caller's, as for [`put_repo_identity`]: the repo's boxes are given the token at the next refresh.
pub fn put_repo_token(
    repo: &mut crate::repos::Repo,
    ids: &Result<Identities, String>,
    token: &str,
) -> Result<(), String> {
    let token = token.trim();
    if !token.is_empty() {
        let ids = ids.as_ref().map_err(String::clone)?;
        let slug = repo_slug(repo).unwrap_or_default();
        let whose = ids
            .identities
            .iter()
            .find(|i| Some(&i.id) == repo.identity.as_ref());
        let allowed = whose.is_some_and(|i| {
            flat_write_tokens(&Identities {
                identities: vec![i.clone()],
            })
            .iter()
            .any(|c| c.id == token && c.covers(&slug))
        });
        if !allowed {
            let id = &repo.id;
            return Err(format!(
                "{token} is not a token of {id}'s identity that is allowed for it, so {id} keeps \
                 the token it had. Tick {id} on it first"
            ));
        }
    }
    repo.token = (!token.is_empty()).then(|| token.to_string());
    Ok(())
}

/// [`put_repo_token`] on the record of repo `repo_id`.
#[cfg(test)]
pub fn set_repo_token(repo_id: &str, token: &str) -> Result<crate::repos::Repo, String> {
    let ids = load_identities();
    crate::repos::update_repo(repo_id, |r| put_repo_token(r, &ids, token))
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
/// GitHub identities page's table of repos has an Identity column beside each. The health row that
/// asks says it once in its fix, and leaves the sentence holding this out of each question.
pub const CHOOSE_STEP: &str =
    "in the Identity column beside it, under Settings → GitHub identities";

/// **Which identity a repository added with none belongs to** (SKEIN-1638): each identity's reach
/// is tried ([`identity_reaches`]); exactly one that reaches it, with every other asked, is the
/// answer; more than one is a question for the owner; none, or an answer GitHub could not give,
/// leaves it without one and says why. Makes network calls, and is asked once, at add.
pub fn choose_identity(slug: &str) -> IdentityChoice {
    let ids = match load_identities() {
        Ok(ids) => ids,
        Err(why) => {
            return IdentityChoice::Undecided(format!(
                "when {slug} was added, {why}, so it was added with no identity. Choose one \
                 {CHOOSE_STEP}"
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
/// token until one is picked ([`put_repo_identity`]). A repo that lives only on that machine has
/// no GitHub side to reach, so it is left for its page's own choice (`put_local_identity`). One the
/// owner said no identity acts for ([`crate::repos::Repo::no_identity`]) keeps that here: it names
/// nothing of the other machine's. Asks GitHub, so the import calls it once, before the row is
/// written.
pub fn identity_on_arrival(repo: &mut crate::repos::Repo) {
    let declined = has_declined(repo);
    forget_identity(repo);
    if declined {
        repo.no_identity = true;
        return;
    }
    let Some(slug) = slug_from_url(&repo.source) else {
        return;
    };
    match load_identities() {
        Ok(ids) => arrive_with(repo, &slug, &ids, &mut identity_reaches),
        Err(why) => {
            repo.identity_note =
                format!("when it arrived here, {why}, so none acts for {}.", repo.id)
        }
    }
}

/// What a repo's identity was on the machine it left, none of which holds here.
fn forget_identity(repo: &mut crate::repos::Repo) {
    repo.identity = None;
    repo.no_identity = false;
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
                "{} can each reach {id} here, so skein did not choose which of them acts for it.",
                named(&reached)
            );
            repo.identity_candidates = reached;
        }
        IdentityChoice::Undecided(_) if unasked.is_empty() => {
            repo.identity_note = format!("No identity here can reach {id}.");
        }
        IdentityChoice::Undecided(_) => {
            repo.identity_note = format!(
                "skein could not ask GitHub whether {} can reach {id}, so no identity here acts \
                 for it.",
                and_list(&unasked)
            );
        }
    }
}

/// **Every repository waiting for the owner to say which identity it belongs to**: a GitHub
/// repository with none, whose boxes therefore get no GitHub access at all (SKEIN-1643) — each as
/// the question to put, for its Inbox row and the health report. The note kept at add says why it
/// has none when there is one; reached by more than one identity, the question names them. One the
/// owner said no identity acts for is not waiting. Reads `repos.json` only; no network. While that
/// cannot be read nothing is asked, and health says so.
pub fn identity_questions() -> Vec<IdentityQuestion> {
    crate::repos::load_repos()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| is_unset(&r.identity) && !has_declined(r))
        .filter(|r| r.identity_candidates.len() > 1 || repo_slug(r).is_some())
        .map(|r| {
            let says = match (r.identity_note.trim(), r.identity_candidates.len() > 1) {
                ("", true) => format!(
                    "{} can be reached by more than one of your GitHub identities ({}); choose \
                     which acts for it",
                    r.id,
                    r.identity_candidates.join(", ")
                ),
                ("", false) => format!("No GitHub identity is chosen for {}", r.id),
                (note, _) => note.to_string(),
            };
            IdentityQuestion { repo: r.id, says }
        })
        .collect()
}

/// A repository waiting for its identity ([`identity_questions`]): its id, and the question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityQuestion {
    pub repo: String,
    pub says: String,
}

/// Every repository recorded under an identity skein no longer has, as `(repo, identity)`: its
/// boxes are given nothing ([`RepoIdentity::Unknown`]) until another is chosen. Empty when the
/// identities or the repo list cannot be read: then nobody knows, and that is what is said
/// ([`identities_unread`], and health's line on the repo list).
pub fn identities_gone() -> Vec<(String, String)> {
    let recorded: Vec<(String, String)> = crate::repos::load_repos()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| !is_unset(&r.identity))
        .filter_map(|r| r.identity.map(|i| (r.id, i)))
        .collect();
    if recorded.is_empty() {
        return recorded;
    }
    let Ok(ids) = load_identities() else {
        return Vec::new();
    };
    recorded
        .into_iter()
        .filter(|(_, identity)| !ids.identities.iter().any(|i| i.id == *identity))
        .collect()
}

/// The identity holding stored credential `id`, if one does.
pub fn identity_of_credential(id: &str) -> Option<String> {
    load_identities().ok()?.holding(id).map(|i| i.id.clone())
}

/// Record registered repository `slug` under the identity holding credential `id` — what a repo
/// card's choice of token says about whose repository it is. Best effort: the token is already
/// saved and works whatever this record says, so a failure is logged, not returned. A repository
/// the owner said no identity acts for stays so: storing a token for it does not take that back.
pub(super) fn record_repo_identity(slug: &str, credential: &str) {
    let Some(identity) = identity_of_credential(credential) else {
        return;
    };
    let wrote = crate::repos::update_repos(|repos| {
        for r in repos
            .iter_mut()
            .filter(|r| repo_slug(r).is_some_and(|s| same_repo(&s, slug)) && !has_declined(r))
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
/// about not choosing are no longer true, nor that none acts for it. For a token given to a repo
/// ([`record_repo_identity`]) and for the owner's own choice ([`put_repo_identity`]).
fn answer_identity(r: &mut crate::repos::Repo, identity: &str) {
    // The token chosen was one of the identity it had.
    if r.identity.as_deref() != Some(identity) {
        r.token = None;
    }
    r.identity = Some(identity.to_string());
    r.no_identity = false;
    r.identity_candidates.clear();
    r.identity_note.clear();
}

/// Record that no identity acts for `r`, which answers the question about it as an identity does.
fn decline_identity(r: &mut crate::repos::Repo) {
    forget_identity(r);
    r.token = None;
    r.no_identity = true;
}

/// Move `repo` to identity `identity`, on its record, or, for an empty one, record that
/// no identity acts for it (SKEIN-2031): the owner's choice on the identities page (SKEIN-1668), on
/// the repo's page and on its Inbox row. Each replaces the other.
///
/// Refused for an identity that does not exist, since a repository recorded under one is given
/// nothing at all ([`RepoIdentity::Unknown`]). What follows is the caller's: the tokens in the
/// repo's boxes are re-placed from the new identity at the next refresh, and a box that is running
/// keeps committing as the identity it started under until it restarts
/// (`fleet::box_identity` is read when a box starts).
pub fn put_repo_identity(
    repo: &mut crate::repos::Repo,
    ids: &Result<Identities, String>,
    identity: &str,
) -> Result<(), String> {
    let identity = identity.trim();
    // None needs no identity read, so it can be chosen when they cannot be.
    if identity.is_empty() {
        decline_identity(repo);
        return Ok(());
    }
    let ids = ids.as_ref().map_err(String::clone)?;
    if !ids.identities.iter().any(|i| i.id == identity) {
        return Err(format!(
            "{identity:?} is not one of your GitHub identities, so {} keeps the one it had. \
             Choose one Settings → GitHub identities lists",
            repo.id
        ));
    }
    answer_identity(repo, identity);
    Ok(())
}

/// [`put_repo_identity`] on the record of repo `repo_id`.
#[cfg(test)]
pub fn set_repo_identity(repo_id: &str, identity: &str) -> Result<crate::repos::Repo, String> {
    let ids = load_identities();
    crate::repos::update_repo(repo_id, |r| put_repo_identity(r, &ids, identity))
}

/// Give `repo`, which lives only on this machine, an identity of the owner's choice, or
/// none (SKEIN-1605, plan 2.8): its page's "GitHub identity". `identity` is the identity's id, or
/// empty for none; `reads_only` is whether it is for reading only. Either left out (`None`) keeps
/// what the record has.
///
/// Refused for a repo with a remote, whose identity is the one that reaches it
/// ([`put_repo_identity`]) and is never for reading only, and for an identity that does not exist.
/// None clears reading only with it. What follows is the caller's, as for [`put_repo_identity`]:
/// the repo's boxes' tokens are re-placed at the next refresh, and a running box keeps the
/// committer it started with until it restarts.
pub fn put_local_identity(
    repo: &mut crate::repos::Repo,
    ids: &Result<Identities, String>,
    identity: Option<&str>,
    reads_only: Option<bool>,
) -> Result<(), String> {
    let ids = ids.as_ref().map_err(String::clone)?;
    let repo_id = &repo.id;
    if !repo.machine_only {
        return Err(format!(
            "{repo_id} is on GitHub, so it acts as the identity that reaches it, in full; only \
             a repo that lives only on this machine is given an identity for reading only"
        ));
    }
    let identity = match identity.map(str::trim) {
        Some("") => None,
        Some(id) if !ids.identities.iter().any(|i| i.id == id) => {
            return Err(format!(
                "{id:?} is not one of your GitHub identities, so {repo_id} keeps what it had. \
                 Choose one Settings → GitHub identities lists"
            ))
        }
        Some(id) => Some(id.to_string()),
        None => repo.identity.clone(),
    };
    repo.identity_reads_only = identity.is_some() && reads_only.unwrap_or(repo.identity_reads_only);
    match &identity {
        Some(id) => answer_identity(repo, id),
        None => repo.identity = None,
    }
    Ok(())
}

/// [`put_local_identity`] on the record of repo `repo_id`.
#[cfg(test)]
pub fn set_local_identity(
    repo_id: &str,
    identity: Option<&str>,
    reads_only: Option<bool>,
) -> Result<crate::repos::Repo, String> {
    let ids = load_identities();
    crate::repos::update_repo(repo_id, |r| {
        put_local_identity(r, &ids, identity, reads_only)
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
/// changed committer is read when a box starts (`fleet::box_identity`), so a running box keeps the
/// committer it started with until it restarts.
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

    /// **Before `identities.json` exists, the read token and the App are one identity, and the
    /// first write keeps both.** A fleet has the read token and the App in `config.json` before it
    /// has the file; reading shows them without writing it, and storing a token makes it with them
    /// in it. What fails it: [`first_identities`] leaving either out (the read shows one credential
    /// or none), or [`update_identities`] starting the new file empty (the token stored is then
    /// the only credential the file holds).
    #[test]
    fn before_the_file_the_read_token_and_the_app_are_one_identity_and_a_write_keeps_them() {
        let (_lock, home, mut env) = fresh_home();
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        set_read_pat("skein-test-read").unwrap();
        let mut config = crate::config::load_config();
        config.github_app_id = "12345".into();
        crate::config::save_config(&config).unwrap();
        // The read token's note wrote the file; take it away, so this is a fleet before one.
        let file = crate::state::home::identities(&home);
        std::fs::remove_file(&file).unwrap();

        let shape = || -> Vec<Vec<String>> {
            load_identities()
                .unwrap()
                .identities
                .iter()
                .map(|i| i.credentials.iter().map(|c| c.id.clone()).collect())
                .collect()
        };
        assert_eq!(
            shape(),
            [vec![
                READ_CREDENTIAL_ID.to_string(),
                APP_CREDENTIAL_ID.into()
            ]],
            "the read token and the App are not one identity before the file exists"
        );
        assert!(!file.exists(), "reading wrote identities.json");

        let stored = store_repo_token("me/thing", "skein-test-mine").unwrap();
        assert_eq!(
            shape(),
            [vec![
                READ_CREDENTIAL_ID.to_string(),
                APP_CREDENTIAL_ID.into(),
                stored
            ]],
            "the first write dropped the read token or the App"
        );
    }

    /// **A token stored after the move goes to the identity of the repository it is for**, and
    /// one for a repository with none goes to the first identity. What fails it: `put_back` filing
    /// every new credential under the first identity — the work repository's token then lands in
    /// the personal identity.
    #[test]
    fn a_new_token_goes_to_the_identity_of_its_repository() {
        let (_lock, home, mut env) = fresh_home();
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        std::fs::write(
            crate::state::home::identities(&home),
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

    /// **The token a repo pushes with is the one the owner chose among those allowed for it, and
    /// choosing unticks nothing** (SKEIN-1988). Two tokens of one identity are ticked for a repo;
    /// with none chosen the first ticked is handed out, with the second chosen the second is, and
    /// both stay ticked. Choosing a token not ticked for the repo is refused, and moving the repo
    /// to another identity forgets the choice.
    ///
    /// What fails it: `tokens_ticked_for` ignoring `Repo::token` (the first token is still handed
    /// out), `set_repo_token` without its allow check (the unticked token is recorded), and
    /// `answer_identity` keeping the choice across a move.
    #[test]
    fn a_repo_pushes_with_the_token_chosen_among_those_allowed_for_it() {
        let (_lock, home, mut env) = fresh_home();
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        std::fs::write(
            crate::state::home::identities(&home),
            r#"{"identities":[{"id":"work","name":"work"},{"id":"lab","name":"lab"}]}"#,
        )
        .unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "svc".into(),
            source: "https://github.com/corp/svc.git".into(),
            identity: Some("work".into()),
            ..Default::default()
        }])
        .unwrap();
        let ticks = |list: &[&str]| -> Vec<String> { list.iter().map(|s| s.to_string()).collect() };
        for (id, token) in [("a-pat", "skein-test-a"), ("b-pat", "skein-test-b")] {
            crate::gitgate::set_write_credential_under(Some("work"), id, id, &ticks(&["corp/svc"]))
                .unwrap();
            crate::gitgate::set_credential_token(id, token).unwrap();
        }
        crate::gitgate::set_write_credential_under(
            Some("work"),
            "c-pat",
            "c-pat",
            &ticks(&["corp/other"]),
        )
        .unwrap();
        let handed = || crate::gitgate::credential_for("corp/svc").map(|(c, _)| c.id);
        assert_eq!(
            handed().as_deref(),
            Some("a-pat"),
            "none chosen: the first ticked"
        );

        let repo = set_repo_token("svc", "b-pat").unwrap();
        assert_eq!(repo.token.as_deref(), Some("b-pat"));
        assert_eq!(handed().as_deref(), Some("b-pat"), "the one chosen");
        let a = crate::gitgate::write_credentials()
            .into_iter()
            .find(|c| c.id == "a-pat")
            .unwrap();
        assert!(a.covers("corp/svc"), "choosing b-pat unticked a-pat");

        let why = set_repo_token("svc", "c-pat").unwrap_err();
        assert!(why.contains("Tick svc on it first"), "{why}");
        assert_eq!(
            handed().as_deref(),
            Some("b-pat"),
            "a refused choice changed the token"
        );

        let moved = set_repo_identity("svc", "lab").unwrap();
        assert_eq!(
            moved.token, None,
            "the choice outlived the identity it was made under"
        );
    }

    /// **A repo not chosen for, set to no identity and given one are three states** (SKEIN-2031). A
    /// box whose repo is waiting is refused its token with the reason, and the owner is asked. Set
    /// to no identity, the token it held goes, a refresh has nothing to say however often it runs,
    /// nobody is asked, "Test credentials" does not report it, and the box's ask for write access is
    /// refused as it is read, with where that is changed. Storing a token for the repo does not take
    /// the choice back; choosing an identity does.
    ///
    /// What fails it: `box_goes_without_identity` without its `Declined` arm (the refresh says the
    /// refusal every time), `identity_questions` without `has_declined` (it is asked about),
    /// `record_repo_identity` without it (the stored token assigns an identity), `judge` taking the
    /// ask, `tokens_ticked_for` serving a declined repo (a credential is handed out for it), or
    /// `answer_identity` leaving `no_identity` set.
    #[test]
    fn no_identity_on_purpose_is_quiet_and_only_the_owners_choice_ends_it() {
        let (_lock, home, mut env) = fresh_home();
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1").set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let _warden = crate::testutil::no_warden();
        update_identities(|ids| {
            ids.identities = vec![Identity {
                id: "work".into(),
                name: "Work".into(),
                commit_name: "work committer".into(),
                ..Default::default()
            }];
            Ok(())
        })
        .unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            ..Default::default()
        }])
        .unwrap();
        set_write_credential_under(Some("work"), "work-pat", "work", &["acme/web".into()]).unwrap();
        set_credential_token("work-pat", "skein-test-pat").unwrap();
        let name = crate::util::Name::new("web-main").unwrap();
        let token = std::path::PathBuf::from(token_file(&name, "acme/web"));
        let ask = |id: &str| -> crate::outbox::Envelope {
            let text = serde_json::json!({
                "schema": 1, "id": id, "kind": "write", "at": "2026-12-22T06:00:00Z",
                "body": { "repo": "acme/other", "reason": "a fix" },
            });
            crate::outbox::read_envelope(id, &text.to_string()).unwrap()
        };

        // Not chosen: asked about, and the refresh says why the box has no token.
        assert_eq!(identity_questions().len(), 1);
        let said = refresh_tokens("web-main");
        assert!(
            said.iter().any(|p| p.contains("has no GitHub identity")),
            "{said:?}"
        );
        assert!(judge("web-main", &ask("w-0000aaaa")).is_ok());

        // Chosen: the box is given the identity's token.
        set_repo_identity("web", "work").unwrap();
        refresh_tokens("web-main");
        assert!(token.exists(), "the chosen identity's token is not placed");

        // None, on purpose.
        let repo = set_repo_identity("web", "").unwrap();
        assert!(repo.no_identity && repo.identity.is_none(), "{repo:?}");
        for _ in 0..2 {
            assert_eq!(refresh_tokens("web-main"), Vec::<String>::new());
        }
        assert!(!token.exists(), "a box set to no identity keeps a token");
        assert_eq!(identity_questions(), Vec::new());
        // A repo that is not on GitHub is not one GitHub said a box may push to (SKEIN-2140).
        crate::repos::update_repos(|all| {
            all.push(crate::repos::Repo {
                id: "notes".into(),
                source: "/srv/notes".into(),
                ..Default::default()
            });
            Ok::<_, String>(())
        })
        .unwrap();
        let checked = probe_credentials().unwrap();
        assert!(checked.is_empty(), "{checked:?}");
        assert!(credential_for("acme/web").is_none());
        assert_eq!(identity_committer("web-main").0, "");
        let refusal = grant_refusal_parts("web-main", "acme/other").unwrap();
        assert_eq!(refusal.by, "declined");
        assert!(
            refusal.says.contains("is set to No identity"),
            "{refusal:?}"
        );
        let why = judge("web-main", &ask("w-0000bbbb")).unwrap_err().why;
        assert!(
            why.contains("acme/web is set to No identity")
                && why.contains("under Settings → GitHub identities"),
            "{why}"
        );

        // What git says in the box is that this is the owner's choice, and it survives a refresh.
        let note = crate::state::access::no_identity_path(token.parent().unwrap());
        let told = || std::fs::read_to_string(&note).unwrap_or_default();
        assert!(
            told().contains("the owner set this box's own repository, acme/web, to No identity"),
            "{}",
            told()
        );

        // An existing token ticked for it is not a choice of identity, shared from the add dialog
        // or saved on the identities page.
        set_write_credential_under(Some("work"), "second", "second", &["acme/first".into()])
            .unwrap();
        share_credential("second", "acme/web").unwrap();
        set_write_credential_under(Some("work"), "work-pat", "work", &["acme/web".into()]).unwrap();
        let repo = crate::repos::load_repos().unwrap().remove(0);
        assert!(repo.no_identity && repo.identity.is_none(), "{repo:?}");
        assert_eq!(refresh_tokens("web-main"), Vec::<String>::new());
        assert!(!token.exists(), "a ticked token was placed");

        // Nor is a token stored for it.
        store_repo_token("acme/web", "skein-test-pat-web").unwrap();
        let repo = crate::repos::load_repos().unwrap().remove(0);
        assert!(repo.no_identity && repo.identity.is_none(), "{repo:?}");
        assert_eq!(refresh_tokens("web-main"), Vec::<String>::new());
        assert!(!token.exists(), "storing a token gave the box one");

        // The owner's own choice is.
        let repo = set_repo_identity("web", "work").unwrap();
        assert!(!repo.no_identity, "{repo:?}");
        refresh_tokens("web-main");
        assert!(token.exists(), "choosing an identity again placed nothing");
        assert_eq!(told(), "", "the box is still told it has no identity");
    }

    /// **The log says once that a repository has no identity chosen** (SKEIN-2031), for all its
    /// boxes, and again only after it had one. What fails it: `unchosen_said_once` keeping no
    /// memory, keeping it by box, never forgetting it, or dropping another problem with it.
    #[test]
    fn a_repo_waiting_for_its_identity_is_said_once_in_the_log() {
        let (_lock, _home, _env) = fresh_home();
        let web = crate::repos::Repo {
            id: "once".into(),
            source: "https://github.com/acme/once.git".into(),
            ..Default::default()
        };
        crate::repos::save_repos(std::slice::from_ref(&web)).unwrap();
        let logged = |name: &str| {
            let mut problems = refresh_tokens(name);
            assert_eq!(problems.len(), 1, "{problems:?}");
            problems.push("another problem".into());
            unchosen_said_once(name, problems)
        };
        assert_eq!(logged("once-main").len(), 2, "it was not said");
        assert_eq!(logged("once-main"), ["another problem"]);
        assert_eq!(logged("once-two"), ["another problem"], "said for each box");
        crate::repos::save_repos(&[crate::repos::Repo {
            no_identity: true,
            ..web.clone()
        }])
        .unwrap();
        unchosen_said_once("once-main", Vec::new());
        crate::repos::save_repos(&[web]).unwrap();
        assert_eq!(logged("once-main").len(), 2, "not said again");
    }

    /// **A box of a repo that lives only on this machine with no identity has its ask for write
    /// access refused as it is read** (SKEIN-2031), with where one is given; given one, it is taken.
    /// What fails it: `no_identity_refusal` without its machine-only arm (the ask is taken, for an
    /// owner who could only deny it).
    #[test]
    fn a_write_ask_from_a_local_repo_with_no_identity_is_refused_at_once() {
        let (_lock, _home, _env) = fresh_home();
        update_identities(|ids| {
            ids.identities = vec![Identity {
                id: "work".into(),
                ..Default::default()
            }];
            Ok(())
        })
        .unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "notes".into(),
            machine_only: true,
            ..Default::default()
        }])
        .unwrap();
        let ask = serde_json::json!({
            "schema": 1, "id": "w-0000cccc", "kind": "write", "at": "2026-12-22T09:00:00Z",
            "body": { "repo": "acme/other", "reason": "a fix" },
        });
        let ask = crate::outbox::read_envelope("w-0000cccc", &ask.to_string()).unwrap();
        let why = judge("notes-main", &ask)
            .expect_err("the ask was taken")
            .why;
        assert!(
            why.contains("notes lives only on this machine and has no GitHub identity")
                && why.contains("in the GitHub identity row on its page"),
            "{why}"
        );
        set_local_identity("notes", Some("work"), None).unwrap();
        assert!(judge("notes-main", &ask).is_ok());
    }

    /// **What each of a machine-only repo's three identity choices gives its box** (SKEIN-1605):
    /// none, nothing; in full, the identity's read token, its committer and the write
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
                ..Default::default()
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

        // None: no token, only the line saying the box has no identity, and every grant refused.
        assert_eq!(held(), ["identity"], "none: the box holds a token");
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
        assert_eq!(held(), ["identity"], "none again");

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
        let repos = crate::repos::load_repos().unwrap();
        assert!(repos.iter().all(|r| !r.identity_reads_only), "{repos:?}");
        assert_eq!(repos[0].identity, None);
    }

    /// **A repo moved here is given the one identity here that reaches it, and otherwise the
    /// sentence its page asks with** (SKEIN-1751, `docs/designs/move-a-repo.md` §5 and its
    /// failure table). What fails it: keeping the identity it had on the machine it left
    /// (`there`); choosing the first of two that reach it; a note that does not say none here
    /// reaches it in the design's words; saying none reaches it when GitHub could not be asked
    /// about one; or asking about a repo that lives only on that machine, which its page asks
    /// about by its own rules; or forgetting that the owner set it to no identity (SKEIN-2031).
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
        assert_eq!(none.identity_note, "No identity here can reach synapse.");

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

        // Set to no identity there, it is so here, whatever here reaches it: the choice is about the
        // repo, and GitHub is not asked. The identities here are not read, so none need exist.
        let mut none = crate::repos::Repo {
            identity: None,
            no_identity: true,
            ..moved()
        };
        identity_on_arrival(&mut none);
        assert!(
            none.no_identity && none.identity.is_none() && none.identity_note.is_empty(),
            "{none:?}"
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

    /// **Identities skein cannot read are not "none"**: whatever is wrong with the file, no identity
    /// is called gone, no repository's record moves, each box keeps the tokens it was given, every
    /// writer refuses, and the bytes are left alone. Once the file reads again all is as it was,
    /// and a token the owner forgets meanwhile still leaves the box.
    ///
    /// What fails it: `load_identities` or `Identities` reading any of these as an empty list,
    /// `recorded_identity` answering `Unassigned` for a failed read (the tokens go, and the
    /// machine-only repo's box is emptied), `box_reads` pruned without `still_given` (the read token
    /// goes), `still_given` keeping a stored token whose own file is gone, or a writer that takes a
    /// default.
    #[test]
    fn identities_that_cannot_be_read_are_not_none_and_nothing_is_lost_or_written() {
        let (_lock, home, mut env) = fresh_home();
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        let _warden = crate::testutil::no_warden();
        let ids = serde_json::json!({ "identities": [
            { "id": "work", "name": "Work", "commit_name": "w", "commit_email": "w@example.org",
              "credentials": [
                { "id": "work-pat", "repos": ["acme/web", "acme/docs"] },
                { "id": "read", "reads_only": true } ] },
        ]});
        let file = crate::state::home::identities(&home);
        std::fs::write(&file, ids.to_string()).unwrap();
        set_credential_token("work-pat", "skein-test-pat").unwrap();
        set_read_pat("skein-test-read").unwrap();
        let whole = std::fs::read(&file).unwrap();
        crate::repos::save_repos(&[
            crate::repos::Repo {
                id: "web".into(),
                source: "https://github.com/acme/web.git".into(),
                identity: Some("work".into()),
                ..Default::default()
            },
            crate::repos::Repo {
                id: "notes".into(),
                machine_only: true,
                identity: Some("work".into()),
                ..Default::default()
            },
        ])
        .unwrap();
        crate::state::access::update_grants(&grants_path(), |all| {
            all.push(Grant {
                box_name: "notes-main".into(),
                repo: "acme/docs".into(),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let held = |b: &str, slug: &str| {
            let name = crate::util::Name::new(b).unwrap();
            let token = std::path::PathBuf::from(token_file(&name, slug));
            let read = token.parent().unwrap().join("read/_any");
            (token.exists(), read.exists())
        };
        let boxes = [("web-main", "acme/web"), ("notes-main", "acme/docs")];
        for (b, slug) in boxes {
            assert_eq!(refresh_tokens(b), Vec::<String>::new());
            assert_eq!(held(b, slug), (true, true), "{b} was not given its tokens");
        }
        let repos = std::fs::read(crate::state::home::repos(&home)).unwrap();
        assert_eq!(identities_unread(), None);

        let half = &whole[..whole.len() / 2];
        for damaged in [&b""[..], half, b"not json", b"{}", b"[]", b"null"] {
            std::fs::write(&file, damaged).unwrap();
            let what = String::from_utf8_lossy(damaged).into_owned();
            let unread = identities_unread().unwrap_or_else(|| panic!("{what:?} read as a list"));
            assert!(
                unread.says.contains(&file.display().to_string()),
                "{unread:?}"
            );
            assert_eq!(identities_gone(), Vec::new(), "{what:?}: called gone");
            for (b, slug) in boxes {
                refresh_tokens(b);
                assert_eq!(held(b, slug), (true, true), "{what:?}: {b} lost a token");
                assert_eq!(identity_committer(b), Default::default());
                assert!(grant_refusal_parts(b, slug).is_some_and(|r| r.by == "unread"));
                assert_eq!(
                    no_identity_refusal(b),
                    None,
                    "{what:?}: {b}'s ask is refused"
                );
            }
            for wrote in [
                create_identity(&IdentityEdit {
                    name: Some("New".into()),
                    ..Default::default()
                })
                .map(|_| ()),
                set_write_credential("other", "", &["acme/web".into()]),
                store_repo_token("acme/web", "skein-test-new").map(|_| ()),
                set_read_pat("skein-test-new"),
                set_repo_identity("web", "work").map(|_| ()),
                set_local_identity("notes", Some("work"), None).map(|_| ()),
                credential_removal_refused("work-pat", Some("work-pat")),
            ] {
                let why = wrote.expect_err("a change was taken while the identities were unread");
                assert!(why.contains("identities.json"), "{why}");
            }
            assert_eq!(
                std::fs::read(&file).unwrap(),
                damaged,
                "it was written over"
            );
            assert_eq!(
                std::fs::read(crate::state::home::repos(&home)).unwrap(),
                repos,
                "{what:?}: a repository's record moved"
            );
        }

        // Not a file skein can open, by the wrong kind or the wrong mode (which root ignores).
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(identities_unread().is_some());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, &whole).unwrap();
        // SAFETY: `geteuid` takes nothing, touches no memory and cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            let mode = |m| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m));
            mode(0o000).unwrap();
            let unread = identities_unread();
            mode(0o600).unwrap();
            assert!(unread.is_some(), "a file it may not open read as a list");
        }

        // Read again, every box is as it was.
        assert_eq!(identities_unread(), None);
        for (b, slug) in boxes {
            assert_eq!(refresh_tokens(b), Vec::<String>::new());
            assert_eq!(held(b, slug), (true, true));
        }

        // Forgotten while they cannot be read: taken from the box all the same.
        std::fs::write(&file, b"").unwrap();
        set_credential_token("work-pat", "").unwrap();
        refresh_tokens("web-main");
        assert_eq!(held("web-main", "acme/web"), (false, true));
    }

    /// Before `identities.json` exists its first write takes in the App from `config.json`, so
    /// settings that cannot be read stop that write rather than leaving the App out of it.
    ///
    /// What fails it: `first_identities` reading the settings through `load_config`.
    #[test]
    fn the_first_write_waits_for_the_settings_it_takes_the_app_from() {
        let (_lock, home, _env) = fresh_home();
        let settings = crate::state::home::config(&home);
        std::fs::write(&settings, b"{\"github_app_id\": \"12").unwrap();
        let new = IdentityEdit {
            name: Some("New".into()),
            ..Default::default()
        };
        let why = create_identity(&new).expect_err("identities were written without the App");
        assert!(why.contains("config.json"), "{why}");
        assert!(!crate::state::home::identities(&home).exists());
        std::fs::write(&settings, b"{\"github_app_id\": \"123\"}").unwrap();
        create_identity(&new).unwrap();
        assert!(load_identities().unwrap().holding("app").is_some());
    }
}

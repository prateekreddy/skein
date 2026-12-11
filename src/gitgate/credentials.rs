//! The per-repository write credentials an owner stores and the optional read PAT: storing,
//! removing, choosing one for a repo, and asking GitHub what a token may do.

use super::*;

// ───────────────────────────── stored fine-grained PATs ─────────────────────────────

/// One credential of a GitHub identity ([`Identity`]): a token its owner minted by hand, or the
/// GitHub App, and **the repositories it is ticked for** — the ones skein may hand it out for.
///
/// The alternative to the App, for someone who would rather not install one across their account at
/// all, or cannot (a work organisation): a token they created themselves, scoped in GitHub's own UI
/// to the repositories they chose. The token *is* the scope, whatever skein ticks it for: one made
/// for "All repositories", or a classic token, can push wherever GitHub lets it — which is why
/// skein asks ([`reach_beyond`]).
///
/// **Ticks, not one repository per token** (the owner, 2026-12-09, decision D). Until then a stored
/// token covered exactly one repository unless the person "shared" it, and a token already covering
/// a repository could not be reused for it without being pasted again — so the owner minted a new
/// token per repository. Now a token is entered once and ticked for every repository skein may use
/// it for, at any time. What did not change, and is why the ticks are kept at all:
///
/// * **A token wider than its ticks is never handed out for an unticked repository.** The
///   credential helper offers it only when git asks about a ticked repository, and [`covers`] is
///   the check at the last point before a token is placed in a box, read from the file every time,
///   so a hand-edited file is held to the same rule as the cockpit.
/// * **Every box that holds it can still push wherever GitHub lets it.** The helper runs *inside*
///   the box as the agent's uid, so anything it can read the agent can read: a box of `owner/a`
///   holding a token ticked for `owner/a` and `owner/b` can push to both. The owner accepted that
///   (decision D: "a token wider than its ticked repos is acceptable"); the cockpit says it.
///
/// The ticks are a **claim**, not the enforcement: GitHub enforces what the token can reach. So the
/// claim is checked against GitHub both ways. A tick added by reusing a stored token is saved only
/// once GitHub says the token can push to that repository ([`check_token`]). What else it can push
/// to is asked when it is saved and on the twenty-minute tick ([`reach_beyond`], [`recheck_reach`]),
/// kept as [`WriteCredential::reaches_more`] and shown on its cards — warned about, not refused.
///
/// [`covers`]: WriteCredential::covers
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct WriteCredential {
    #[serde(default)]
    pub id: String,
    /// What its owner calls it, for the cockpit. Never used as a path.
    #[serde(default)]
    pub label: String,
    /// The repositories it is ticked for, `owner/name` each: the only ones skein hands it out for.
    #[serde(default)]
    pub repos: Vec<String>,
    /// What it is: the App, a fine-grained token or a classic one ([`token_kind`]).
    #[serde(default)]
    pub kind: CredentialKind,
    /// The read-only token (`github-read-token`): placed for reading, never handed out to push.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_only: bool,
    /// More than one repository is ticked. Derived, never written: in `github-pats.json` it was
    /// the mark of a token shared on purpose, the one way to more than one repository then, and
    /// it is read from there by the migration only.
    #[serde(default, skip_serializing)]
    pub shared: bool,
    /// Saved while GitHub could not be asked whether this token can push (SKEIN-1239), and why not
    /// — the network's words or GitHub's, never the token. Empty once a check has answered: the
    /// next [`recheck_unchecked`] clears it, or moves what GitHub said to `turned_down`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unchecked: String,
    /// What GitHub said when it was asked later, about a token saved [`unchecked`], and turned it
    /// down. A token GitHub turns down while it is being saved is never saved, so only the later
    /// check can set this; storing a new token clears it, and so does GitHub accepting this one
    /// when the tick asks again ([`recheck_turned_down`]).
    ///
    /// [`unchecked`]: WriteCredential::unchecked
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub turned_down: String,
    /// What a token that can push cannot read, and on which repository — "a/one needs Checks: read
    /// and Actions: read" — so its boxes cannot see whether CI passed (SKEIN-1338). Not a reason to
    /// refuse it: pushing works. Empty when it can read both, or when GitHub could not be asked;
    /// the twenty-minute tick asks again while it is set, so adding them on GitHub clears it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cannot_read: String,
    /// GitHub let this token push to these repositories too, though it is not stored for them —
    /// what [`reach_beyond`] found when it was saved or last rechecked. Every box that holds the
    /// token can push to them with it, whatever `repos` says. Not a reason to refuse it: it works
    /// for its own repos, and boxes push with it today. Cleared by a later check that finds none,
    /// and a repo comes off it when the person shares the token with that repo on purpose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reaches_more: Vec<String>,
    /// A classic token (`ghp_`, or one GitHub answers with OAuth scopes): it reaches every
    /// repository the account can push to, so nothing narrower can be said about it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reaches_all: bool,
    /// When GitHub says this token stops working, in GitHub's own spelling
    /// (`2026-10-15 13:19:49 UTC`, the `github-authentication-token-expiration` header), as of
    /// [`expiry_asked`]. Empty beside a set `expiry_asked` means GitHub answered and named no
    /// date: a token made never to expire. Nothing is worked out and stored from it: how many
    /// days are left is a subtraction the reader does against its own clock (SKEIN-1669).
    ///
    /// [`expiry_asked`]: WriteCredential::expiry_asked
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expires: String,
    /// When skein last had an answer from GitHub about this token's expiry, RFC 3339. Empty until
    /// it has one, and emptied when the token is replaced, since the answer was about the one
    /// before. An ask GitHub refused or did not answer leaves both as they were.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expiry_asked: String,
    /// Where GitHub said this token is authorised for an organisation that enforces single
    /// sign-on, from the refusal that is in `turned_down`: an address on `https://github.com/` and
    /// nothing else ([`crate::github::is_github_page`]). Shown as a link; skein never opens it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sso_url: String,
    /// When GitHub gave [`sso_url`], RFC 3339: the address carries a request that runs out.
    ///
    /// [`sso_url`]: WriteCredential::sso_url
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sso_asked: String,
    /// How many times running the tick has asked GitHub again about this token since it was
    /// turned down, and been refused each time ([`recheck_turned_down`]). The wait before the next
    /// ask grows with it ([`ask_again_after`]); a new refusal, an acceptance or a replaced token
    /// starts it again from nothing.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refused_asks: u32,
    /// When GitHub last turned this token down, RFC 3339: on the check that first did, and on each
    /// ask again that it went on doing so. Empty for a token that is not turned down.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refused_asked: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl WriteCredential {
    /// What the boxes holding this token can push to beyond what it is stored for, in words, or
    /// `None` when the last check found nothing — for the health line; the cockpit says it from
    /// the two fields itself.
    pub fn reach_warning(&self) -> Option<String> {
        let own = repos_phrase(&self.repos);
        match (self.reaches_all, self.reaches_more.as_slice()) {
            (true, _) => Some(format!(
                "the token {own} uses is a classic token, so the boxes of {own} can push to every \
                 repository your GitHub account can push to"
            )),
            (false, []) => None,
            (false, more) => Some(format!(
                "the boxes of {own} can also push to {} with the token {own} uses",
                repos_phrase(more)
            )),
        }
    }

    /// Why this credential must not be handed to a box, or `None` if it may be.
    ///
    /// Checked when read and not only when written, because `identities.json` is an ordinary file
    /// on the host: it can be hand-edited, and an entry the form would refuse must not be accepted
    /// by the code that actually places tokens. Several ticks are not a problem (2026-12-09); none
    /// is, since there is then nothing it may be handed out for.
    pub fn problem(&self) -> Option<String> {
        if !valid_credential_id(&self.id) {
            return Some(format!("{:?} is not a credential id", self.id));
        }
        if self.repos.is_empty() {
            return Some("is ticked for no repository".into());
        }
        self.repos
            .iter()
            .find(|r| !slug_is_nameable(r))
            .map(|bad| format!("{bad:?} is not a repository"))
    }

    /// The first repository this token is ticked for, or empty if it is not usable.
    pub fn repo(&self) -> &str {
        match self.problem() {
            None => self.repos.first().map(String::as_str).unwrap_or_default(),
            Some(_) => "",
        }
    }

    /// May this credential be handed to a box of `slug`? Only when it is a usable write token and
    /// `slug` is ticked on it.
    pub fn covers(&self, slug: &str) -> bool {
        is_write_token(self)
            && self.problem().is_none()
            && self.repos.iter().any(|r| same_repo(r, slug))
    }
}

/// The token file for one credential — 0600, and never in the JSON above.
///
/// Same split, and the same reason, as [`crate::tracking::connection_token_path`]: `identities.json` is read
/// by the settings screen, so a token in it would be handed to every browser tab that opens Settings.
/// The cockpit only ever learns *whether* one is set.
pub(super) fn credential_token_path(id: &str) -> std::path::PathBuf {
    crate::config::skein_home().join("github-pats").join(id)
}

/// An id becomes a filename, so it is checked like one. A token written to a path a caller chose is
/// a path traversal wearing a config field's clothes.
pub fn valid_credential_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Every stored write token, across every identity, without the tokens themselves.
///
/// Unusable ones are returned too, so the cockpit can say *why* a repo has no token rather than
/// showing a list that silently omits the entry someone is looking at.
///
/// An unreadable file reads as no credentials — the same fail-closed direction as [`grants`], and
/// said out loud once for the same reason. The writers do not use this: they read under the lock
/// through [`crate::util::update_json`], which refuses rather than replacing a list it could not
/// read (SKEIN-359).
pub fn write_credentials() -> Vec<WriteCredential> {
    match load_identities() {
        Ok(found) => flat_write_tokens(&found),
        Err(why) => {
            static TOLD: std::sync::Once = std::sync::Once::new();
            TOLD.call_once(|| {
                eprintln!(
                    "skein: cannot read your GitHub identities ({why}) — Settings will show \
                     no token, no box will be given one, and skein will refuse to write over that \
                     file. The tokens themselves are in `github-pats/` and are untouched; fix or \
                     move `identities.json`."
                );
            });
            Vec::new()
        }
    }
}

/// Is a token stored for this credential?
pub fn credential_has_token(id: &str) -> bool {
    valid_credential_id(id) && credential_token_path(id).exists()
}

/// The credential for `slug`, if one is stored and usable.
///
/// Only the tokens of the repository's own identity are candidates when it has one
/// ([`repo_identity`], SKEIN-1600): a token of another identity ticked for the same slug is never
/// the answer, and a repository whose recorded identity no longer exists gets none. A repository
/// in no identity looks across all of them, as before identities existed.
///
/// First match wins, in the order its owner arranged them: identity by identity, and in each in
/// the order of its credentials. A repo ticked on two tokens is a preference, not a conflict — both
/// write it, so either answer is correct.
///
/// Tokens only: whether the identity's GitHub App goes first is [`mint_token`]'s to decide.
pub fn credential_for(slug: &str) -> Option<(WriteCredential, Secret)> {
    credential_of(slug, &repo_identity(slug))
}

/// [`credential_for`] with the repository's identity already read.
pub(super) fn credential_of(slug: &str, whose: &RepoIdentity) -> Option<(WriteCredential, Secret)> {
    // A credential is handed out for exactly the repositories ticked on it, and one with a
    // problem for none. This is the check that actually holds: the file behind it can be
    // hand-edited, and this is the last point before a token is placed inside a box.
    tokens_ticked_for(slug, whose).into_iter().find_map(|c| {
        let token = crate::secret::read(&credential_token_path(&c.id))
            .ok()
            .flatten()?;
        Some((c, token))
    })
}

/// Any user PAT this fleet already holds, for the host's one GitHub call that names **no**
/// repository — "who am I" (`prq::viewer`). A call about a repository asks [`credential_for_repo`],
/// which never answers with a token filed under some other repository (SKEIN-953).
///
/// The principle: **one credential the user chose, doing every job it is capable of.** A per-repo
/// write token is a PAT belonging to a person — it can say who that person is, and it can read the
/// repository it writes to. Asking someone who has already stored one to *also* authenticate `gh`
/// is asking for a second credential to do a job the first one covers, and on Linux that second one
/// lives in the login keyring, so it asks for a password as well.
///
/// A [`read_pat`] is preferred over these by the caller, because a read credential may safely be
/// broad and a write one may not. This is the fallback for a fleet that has only ever been given
/// write tokens — the ordinary PAT path.
///
/// Not an App: an installation token authenticates an *installation*, not a person, so it cannot
/// answer "whose review is this waiting on". That limit is the App's, not skein's, and the review
/// queue says so rather than silently listing nothing.
pub fn any_user_pat() -> Option<Secret> {
    write_credentials().into_iter().find_map(|c| {
        if c.problem().is_some() {
            return None;
        }
        crate::secret::read(&credential_token_path(&c.id))
            .ok()
            .flatten()
    })
}

/// Store or replace a credential's description and its ticks — the repositories it may be used
/// for, any number of them, changed at any time (decision D, 2026-12-09). Its token is set
/// separately. An entry that already exists keeps what GitHub was last measured to say about it,
/// less the repositories now ticked, which are no longer reach beyond its ticks.
///
/// **Read-modify-write over the whole list, so it is done under the file's own lock and refuses on
/// a file it could not read** ([`crate::util::update_json`], SKEIN-359). Both halves were missing
/// once. There was no lock at all, so two credentials stored from two cockpit tabs was
/// last-write-wins and one of them simply never happened; and the read answered "no credentials"
/// for a file that was merely unparseable, so storing one credential over a corrupt list deleted
/// the description of every other one. That is not a cosmetic loss: the tokens live in
/// `github-pats/` keyed by id, and an entry that is gone is a token skein can no longer match to a
/// repository — a live secret on disk that nothing will ever use again or name to the person who
/// put it there.
pub fn set_write_credential(id: &str, label: &str, repos: &[String]) -> Result<(), String> {
    set_write_credential_under(None, id, label, repos)
}

/// [`set_write_credential`], naming the identity the token is for (SKEIN-1668): a token that is
/// new is filed under `identity`, and one already stored under another identity is refused.
/// `None` files a new token where [`set_write_credential`] always has, under the identity of the
/// first repository it is ticked for.
pub fn set_write_credential_under(
    identity: Option<&str>,
    id: &str,
    label: &str,
    repos: &[String],
) -> Result<(), String> {
    if !valid_credential_id(id) || [APP_CREDENTIAL_ID, READ_CREDENTIAL_ID].contains(&id) {
        return Err(format!(
            "{id:?} is not a credential id (lowercase letters, digits and dashes)"
        ));
    }
    let next = WriteCredential {
        id: id.to_string(),
        label: label.trim().to_string(),
        repos: repos.to_vec(),
        ..Default::default()
    };
    if let Some(why) = next.problem() {
        return Err(format!("this token {why}"));
    }
    let write = |all: &mut Vec<WriteCredential>| {
        match all.iter_mut().find(|c| c.id == id) {
            Some(c) => {
                c.label = next.label;
                c.repos = next.repos;
                let ticked = c.repos.clone();
                c.reaches_more
                    .retain(|r| !ticked.iter().any(|t| same_repo(t, r)));
            }
            None => all.push(next),
        }
        Ok(())
    };
    match identity {
        Some(identity) => update_credentials_under(identity, id, write),
        None => update_credentials(write),
    }
}

/// Store `token` as `slug`'s own, covering `slug` alone — the add dialog's "paste a new token", and
/// a repo card's "use a token for this repo alone" (SKEIN-1231). Returns the id it is filed under.
///
/// **If `slug` was sharing a token, it stops**: it is dropped from that entry, which keeps its token
/// file for the repositories still on it. Left there, the shared entry — earlier in the file —
/// would go on answering [`credential_for`] for `slug`, and the token just stored would never be
/// used.
///
/// The id is `slug`'s own ([`repo_credential_id`]), unless a shared entry already has that id — the repo that first shared its token keeps nothing of the
/// share when it leaves — in which case it gets the first free `<id>-<n>`.
///
/// The list is written before the token, the order [`remove_write_credential`] argues for: a
/// failure between the two leaves an entry the cockpit shows as "no token stored", never a live
/// token that no entry names.
pub fn store_repo_token(slug: &str, token: &str) -> Result<String, String> {
    store_repo_token_marked(slug, token, &Checked::default())
}

/// [`store_repo_token`], for a token the add dialog's clone has just shown reaches `slug`: GitHub is
/// asked first what else it can push to ([`reach_beyond`]), and the entry is written with the
/// answer, so a token made for "All repositories" says so on its card from the start.
pub fn store_repo_token_reaching(slug: &str, token: &str) -> Result<String, String> {
    let checked = Checked {
        reach: reach_beyond(&Secret::new(token.trim()), &[slug.to_string()]),
        ..Checked::default()
    };
    store_repo_token_marked(slug, token, &checked)
}

/// [`store_repo_token`], with the entry written already marked [`WriteCredential::unchecked`] when
/// `unchecked` says why GitHub could not be asked — in the same write, so there is no moment in
/// which a token nobody checked reads as checked.
fn store_repo_token_marked(slug: &str, token: &str, checked: &Checked) -> Result<String, String> {
    if !slug_is_nameable(slug) {
        return Err(format!("{slug:?} is not a repository"));
    }
    if token.trim().is_empty() {
        return Err("no token was given".into());
    }
    let own = repo_credential_id(slug);
    let mut emptied = Vec::new();
    let id = update_credentials(|all: &mut Vec<WriteCredential>| {
        emptied = leave_shares(all, slug);
        let taken = |id: &str| {
            all.iter()
                .any(|c| c.id == id && !(c.repos.len() == 1 && same_repo(&c.repos[0], slug)))
        };
        let id = match taken(&own) {
            false => own.clone(),
            true => (2..)
                .map(|n| {
                    let base: String = own.chars().take(60).collect();
                    format!("{base}-{n}")
                })
                .find(|id| !taken(id))
                .unwrap_or_default(),
        };
        all.retain(|c| c.id != id && !(c.repos.len() == 1 && same_repo(&c.repos[0], slug)));
        all.push(WriteCredential {
            id: id.clone(),
            label: slug.to_string(),
            repos: vec![slug.to_string()],
            unchecked: checked.unchecked.clone(),
            cannot_read: checked.cannot_read.clone(),
            reaches_more: checked.reach.more.clone(),
            reaches_all: checked.reach.all,
            expires: checked.expires.clone(),
            expiry_asked: checked.expiry_asked.clone(),
            ..Default::default()
        });
        Ok(id)
    })?;
    forget_tokens(&emptied);
    set_credential_token(&id, token)?;
    record_repo_identity(slug, &id);
    Ok(id)
}

/// Take `slug` off every shared entry in `all`. An entry left with one repository is no longer
/// shared; one left with none — only a hand-edited file can get there — is removed, and its id is
/// returned so its token file can go too, after the list is written.
fn leave_shares(all: &mut Vec<WriteCredential>, slug: &str) -> Vec<String> {
    for c in all.iter_mut().filter(|c| c.repos.len() > 1) {
        c.repos.retain(|r| !same_repo(r, slug));
        c.shared = c.repos.len() > 1;
    }
    let emptied: Vec<String> = all
        .iter()
        .filter(|c| c.repos.is_empty())
        .map(|c| c.id.clone())
        .collect();
    all.retain(|c| !c.repos.is_empty());
    emptied
}

/// Forget the token files of entries [`leave_shares`] removed. Best effort, and after the list is
/// written, for the reason [`remove_write_credential`] gives.
fn forget_tokens(ids: &[String]) {
    for id in ids {
        let _ = set_credential_token(id, "");
    }
}

/// The id a repository's own token is stored under. It is the rule the cockpit's `credId` applied
/// before the host took over choosing ids (SKEIN-1231), so every id already on disk was made by it,
/// and re-storing a repo's token finds and replaces the entry it wrote. Lowercased; each run of
/// anything but `a-z`, `0-9` and `-` becomes one `-`; dashes trimmed from both ends; at most 64
/// characters.
pub fn repo_credential_id(slug: &str) -> String {
    let mut id = String::new();
    let mut run = false;
    for c in slug.to_lowercase().chars() {
        match c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
            true => {
                id.push(c);
                run = false;
            }
            false if !run => {
                id.push('-');
                run = true;
            }
            false => {}
        }
    }
    id.trim_matches('-').chars().take(64).collect()
}

/// The token of stored credential `id`, if GitHub says it can push to `slug` — the check a share
/// must pass before it is saved (SKEIN-1231). The token comes back so the clone that adds the repo
/// can use it, with the words that name it — "the token owner/a and owner/b use"; nothing is
/// written here.
///
/// The credential is named by the repositories it covers, never by any part of its token, in the
/// refusals as on the page.
///
/// Asked as a token about to be saved is ([`ask_before_saving`]), so a refusal is in GitHub's
/// words and carries the address GitHub gave when it turned the token down for an organisation's
/// single sign-on ([`Refusal::sso_url`], SKEIN-1700): the same answer the identities page's
/// routes give, for the repo card's "use the token … uses" and the add dialog alike.
///
/// The next step each refusal names is [`an_identity_with_a_token_for`]: /next's add dialog reuses a
/// stored token by id and has no field to paste one into (SKEIN-1782), so "paste a token" there
/// names nothing.
pub fn shareable_token(id: &str, slug: &str) -> Result<(Secret, String), Refusal> {
    let Some(c) = write_credentials().into_iter().find(|c| c.id == id) else {
        return Err(format!(
            "there is no stored token called {id:?} any more. Give {}",
            an_identity_with_a_token_for(slug)
        )
        .into());
    };
    let whose = format!("the token {} uses", c.repos.join(" and "));
    if let Some(why) = c.problem() {
        return Err(format!("{whose} cannot be shared: it {why}").into());
    }
    let Some(token) = crate::secret::read(&credential_token_path(&c.id))
        .ok()
        .flatten()
    else {
        return Err(format!(
            "{whose} has no token stored any more, so there is nothing to share. Give {}",
            an_identity_with_a_token_for(slug)
        )
        .into());
    };
    match ask_before_saving(&token, slug, false) {
        (Answer::Pushes(_), _) => Ok((token, whose)),
        (Answer::TurnedDown(said), heard) => Err(Refusal {
            why: format!(
                "{whose} cannot push to {slug}: {said}. Nothing was saved. Add {slug} to that \
                 token's repositories on GitHub, or give {}",
                an_identity_with_a_token_for(slug)
            ),
            sso_url: heard.sso_url.unwrap_or_default(),
        }),
        (Answer::NotAsked(e), _) => Err(format!(
            "could not ask GitHub whether {whose} can push to {slug}, so it was not shared: {e}"
        )
        .into()),
    }
}

/// The next step a refused share names, after "Give": where a token for `slug` is entered, and
/// back to Add. The words of the add's own clone refusal (`git_refusal` in src/repos/fleetgit.rs,
/// SKEIN-1768).
fn an_identity_with_a_token_for(slug: &str) -> String {
    format!(
        "one of your identities a fine-grained token that covers {slug}, with Contents read and \
         write, under Settings → GitHub identities, and press Add again"
    )
}

/// Add `slug` to the coverage of stored credential `id` and mark it shared — the save half of a
/// share, run only after [`shareable_token`] has passed and the repo's clone has worked with it. One
/// entry and one token file, not a copy, so replacing the token later reaches every repo on it.
pub fn share_credential(id: &str, slug: &str) -> Result<(), String> {
    if !slug_is_nameable(slug) {
        return Err(format!("{slug:?} is not a repository"));
    }
    update_credentials(|all: &mut Vec<WriteCredential>| {
        let Some(c) = all.iter_mut().find(|c| c.id == id) else {
            return Err(format!("there is no stored token called {id:?} any more"));
        };
        if !c.repos.iter().any(|r| same_repo(r, slug)) {
            c.repos.push(slug.to_string());
        }
        c.shared = c.repos.len() > 1;
        // Shared with it on purpose now, so no longer reach the person was not told about.
        c.reaches_more.retain(|r| !same_repo(r, slug));
        Ok(())
    })
}

/// A repository skein no longer manages leaves every token it was sharing — only its own name is
/// taken off; the token stays for the repositories still on it (SKEIN-1231). A token `slug` holds
/// alone is left as it always was: removing a repo does not forget its token.
pub fn release_shared_coverage(slug: &str) -> Result<(), String> {
    let emptied = update_credentials(|all: &mut Vec<WriteCredential>| Ok(leave_shares(all, slug)))?;
    forget_tokens(&emptied);
    Ok(())
}

/// Point existing repository `slug` at stored credential `id`'s token — a repo card's "use the
/// token another repo has" (SKEIN-1241, the owner's amendment of 2026-10-15 to "only when adding").
/// The card says before it is pressed which repositories gain access. Checked first, by
/// [`shareable_token`]: GitHub must say the token can push to `slug`, or nothing changes. Then, in
/// one write, `slug` comes off whatever it pushed with before and joins `id`'s entry, marked shared:
/// a token of its own is forgotten, and a share it was in keeps its token for the repos still on it.
///
/// Forgetting its own token is the point rather than a side effect: [`credential_for`] answers with
/// the first entry that covers a repo, so a token of its own left in place could go on answering
/// for `slug`, and the share would never be used.
pub fn join_share(id: &str, slug: &str) -> Result<(), Refusal> {
    if !slug_is_nameable(slug) {
        return Err(format!("{slug:?} is not a repository").into());
    }
    let on_it = |c: &WriteCredential| c.id == id && c.repos.iter().any(|r| same_repo(r, slug));
    if write_credentials().iter().any(on_it) {
        return Err(format!("{slug} already uses that token").into());
    }
    drop(shareable_token(id, slug)?);
    let mut emptied = Vec::new();
    update_credentials(|all: &mut Vec<WriteCredential>| {
        if !all.iter().any(|c| c.id == id) {
            return Err(format!("there is no stored token called {id:?} any more"));
        }
        if all.iter().any(on_it) {
            return Err(format!("{slug} already uses that token"));
        }
        let own: Vec<String> = all
            .iter()
            .filter(|c| c.id != id && c.repos.len() == 1 && same_repo(&c.repos[0], slug))
            .map(|c| c.id.clone())
            .collect();
        all.retain(|c| !own.contains(&c.id));
        emptied = leave_shares(all, slug);
        emptied.extend(own);
        if let Some(c) = all.iter_mut().find(|c| c.id == id) {
            c.repos.push(slug.to_string());
            c.shared = c.repos.len() > 1;
            c.reaches_more.retain(|r| !same_repo(r, slug));
        }
        Ok(())
    })?;
    forget_tokens(&emptied);
    record_repo_identity(slug, id);
    Ok(())
}

// ───────────────────────────── a token is asked about before it is saved ─────────────────────────────

/// What GitHub said about a token for one repository, asked before the token is saved.
#[derive(Debug, Clone, PartialEq)]
enum Answer {
    /// It can push, and these are the read permissions it lacks there, by GitHub's names for them.
    Pushes(Vec<&'static str>),
    /// GitHub answered, and the answer is no — in words that say which no.
    TurnedDown(String),
    /// GitHub could not be asked: the network, a timeout, a 5xx, a rate limit. Why.
    NotAsked(String),
}

/// Ask GitHub whether `token` can push to `slug`, telling "no" apart from "could not ask".
///
/// Not [`check_token`], whose caller is the refresh: there a 403 must never read as a dead token,
/// because what follows is a credential taken out of a box. Here what follows is only a refusal to
/// save, and the owner's rule (2026-10-15, SKEIN-1239) is that GitHub rejecting the token — 401,
/// 403 or 404 — or saying it cannot push refuses the save, while a GitHub out of reach saves it
/// marked unchecked. A rate limit is GitHub declining to answer rather than an answer, and
/// [`crate::github`] says it in its own sentence, so it lands with the network.
///
/// Beside the answer, what GitHub put in the headers of the same reply and nowhere else
/// ([`Heard`]): no request is made for either.
///
/// `reads` asks the two read permissions too ([`missing_reads`]) when the token pushes; without
/// it, this is one request and no more, and a token that pushes is answered as one that reads.
fn ask_before_saving(token: &Secret, slug: &str, reads: bool) -> (Answer, Heard) {
    let path = crate::github::repo_path(slug);
    let within = std::time::Duration::from_secs(15);
    match crate::github::get_json_or_refusal(&path, token, within) {
        Ok((v, headers)) => {
            let heard = Heard {
                expires: crate::github::expiry_in_headers(&headers).map(str::to_string),
                sso_url: None,
            };
            let answer = match v.pointer("/permissions/push").and_then(|p| p.as_bool()) {
                Some(true) if !reads => Answer::Pushes(Vec::new()),
                Some(true) => Answer::Pushes(missing_reads(
                    token,
                    slug,
                    v.get("default_branch").and_then(|b| b.as_str()),
                )),
                _ => Answer::TurnedDown(format!("it can read {slug} but not push to it")),
            };
            (answer, heard)
        }
        Err(refused) => {
            let heard = Heard {
                expires: None,
                sso_url: refused.sso_url,
            };
            let answer = match rejected(&refused.why) {
                Some(said) => Answer::TurnedDown(format!("GitHub rejected it for {slug} ({said})")),
                None => Answer::NotAsked(refused.why),
            };
            (answer, heard)
        }
    }
}

/// What the headers of GitHub's reply about one repository said, beside its [`Answer`].
#[derive(Debug, Clone, Default, PartialEq)]
struct Heard {
    /// The token's expiry, when the reply carried the header. Absent says nothing here: only
    /// [`crate::github::token_expiry`]'s endpoint is known to send it for every token that has
    /// one, so "no date" is taken from that one alone ([`recheck_expiry`]).
    expires: Option<String>,
    /// Where the token is authorised for single sign-on, when a 403 named an address.
    sso_url: Option<String>,
}

/// The read permissions a token that can push to `slug` lacks there, of the two an agent needs to
/// see whether its work passed (SKEIN-1338): **Checks: read** for check runs and the PR's status
/// rollup, and **Actions: read** for workflow runs. A fine-grained token made with Contents alone
/// pushes fine, and every `gh pr checks` then fails with 403 "Resource not accessible by personal
/// access token" — 61 of them in a month of transcripts.
///
/// Only a 403 counts as missing. Anything else — a 404 for a repository with no commits yet, the
/// network, a rate limit — says nothing about the token, so nothing is reported for it. The check
/// runs are asked about on the default branch, and not at all when GitHub did not name one.
fn missing_reads(token: &Secret, slug: &str, branch: Option<&str>) -> Vec<&'static str> {
    let repo = crate::github::repo_path(slug);
    let mut asks = Vec::new();
    if let Some(branch) = branch.filter(|b| !b.is_empty()) {
        let at = crate::github::path_segments(branch);
        asks.push((
            "Checks: read",
            format!("{repo}/commits/{at}/check-runs?per_page=1"),
        ));
    }
    asks.push(("Actions: read", format!("{repo}/actions/runs?per_page=1")));
    asks.into_iter()
        .filter(|(_, path)| {
            crate::github::get_json_within(path, token, std::time::Duration::from_secs(15))
                .is_err_and(|e| forbidden(&e))
        })
        .map(|(name, _)| name)
        .collect()
}

/// Whether `why` is [`crate::github`]'s sentence for a 403.
fn forbidden(why: &str) -> bool {
    rejected(why).is_some_and(|said| said.starts_with("403"))
}

/// GitHub's own words, when `why` is [`crate::github`]'s sentence for a 401, 403 or 404 — the
/// statuses that mean this token was turned down — and `None` for anything else.
fn rejected(why: &str) -> Option<&str> {
    let said = why
        .strip_prefix("GitHub said ")
        .or_else(|| why.strip_prefix("GitHub answered "))?;
    ["401", "403", "404"]
        .iter()
        .any(|s| said.starts_with(s))
        .then_some(said)
}

/// What GitHub said about one token for every repository it is to cover.
#[derive(Debug, Default)]
struct Answers {
    /// `(repository, what GitHub said)` for each it turned the token down for.
    turned_down: Vec<(String, String)>,
    /// Why GitHub could not be asked, for each it could not.
    not_asked: Vec<String>,
    /// "a/one needs Checks: read and Actions: read", for each it can push to and not read.
    cannot_read: Vec<String>,
    /// The token's expiry as the first reply that carried it spelled it ([`Heard::expires`]).
    expires: Option<String>,
    /// The first single sign-on address a refusal named ([`Heard::sso_url`]).
    sso_url: Option<String>,
}

fn ask_all(token: &Secret, slugs: &[String]) -> Answers {
    let mut out = Answers::default();
    for slug in slugs {
        let (answer, heard) = ask_before_saving(token, slug, true);
        out.expires = out.expires.or(heard.expires);
        out.sso_url = out.sso_url.or(heard.sso_url);
        match answer {
            Answer::Pushes(missing) if missing.is_empty() => {}
            Answer::Pushes(missing) => out
                .cannot_read
                .push(format!("{slug} needs {}", repos_phrase(&missing))),
            Answer::TurnedDown(why) => out.turned_down.push((slug.clone(), why)),
            Answer::NotAsked(why) => out.not_asked.push(format!("{slug}: {why}")),
        }
    }
    out
}

/// "a", "a and b", "a, b and c" — the page's `reposPhrase`, for the sentences said from here.
fn repos_phrase<S: AsRef<str>>(list: &[S]) -> String {
    match list {
        [] => String::new(),
        [one] => one.as_ref().to_string(),
        [rest @ .., last] => format!(
            "{} and {}",
            rest.iter()
                .map(|s| s.as_ref())
                .collect::<Vec<_>>()
                .join(", "),
            last.as_ref()
        ),
    }
}

// ───────────────────────────── what else a token can push to ─────────────────────────────

/// What a token can push to beyond the repositories it is stored for, as [`reach_beyond`] found it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reach {
    /// A classic token: it reaches every repository the account can push to.
    pub all: bool,
    /// Repositories it is not stored for that GitHub let it push to.
    pub more: Vec<String>,
    /// Every question was answered. When one was not, `more` is what was found — true, but perhaps
    /// not all — and finding nothing says nothing.
    pub complete: bool,
}

/// How many of the owner's other repositories [`reach_beyond`] tries: enough to catch a token made
/// for "All repositories", few enough that a recheck of every token stays a handful of requests.
const REACH_PROBES: usize = 10;

/// **Can this token push anywhere it is not stored for?** The stored repository list is only a
/// claim: the credential helper hands the token to git for those repos, but the box's `gh` sees it
/// for every call and anything in the box can read its file, so whatever GitHub lets the token do,
/// every box holding it can do. This derives the answer from GitHub instead of trusting the claim.
///
/// * **A classic token reaches everything the account can.** Its prefix says so (`ghp_`, and
///   `gho_` for the OAuth token `gh auth login` makes), or GitHub does: it answers a classic token
///   with an `X-OAuth-Scopes` header, and one naming `repo` or `public_repo` can push to every
///   repository, or every public one, the account can. Flagged without probing.
/// * **Anything else is tried.** The owners of the repos it covers are asked for their other
///   repositories — one page, most recently pushed first, the token's own view — and up to
///   [`REACH_PROBES`] it is not stored for are asked, through git's push endpoint
///   ([`crate::github::can_push_by_git`]), whether this token may push there.
///
/// Never `permissions.push` from `GET /repos/{slug}`: on a public repository that is the account's
/// role, whatever the token was granted — which is how a token made for one repository read as one
/// that could push to its organisation's other public repos.
pub fn reach_beyond(token: &Secret, claimed: &[String]) -> Reach {
    let mut reach = Reach {
        complete: true,
        ..Reach::default()
    };
    if token_kind(token, false) == CredentialKind::Classic {
        reach.all = true;
        return reach;
    }
    let mut owners: Vec<String> = Vec::new();
    for slug in claimed {
        let owner = slug.split('/').next().unwrap_or_default().to_lowercase();
        if !owner.is_empty() && !owners.contains(&owner) {
            owners.push(owner);
        }
    }
    let mut candidates: Vec<String> = Vec::new();
    for owner in &owners {
        match owner_repos(token, owner) {
            Ok((_, true)) => {
                reach.all = true;
                return reach;
            }
            Ok((names, false)) => candidates.extend(
                names
                    .into_iter()
                    .filter(|n| !claimed.iter().any(|c| same_repo(c, n))),
            ),
            Err(_) => reach.complete = false,
        }
    }
    for slug in candidates.into_iter().take(REACH_PROBES) {
        match crate::github::can_push_by_git(&slug, token) {
            Ok(true) => reach.more.push(slug),
            Ok(false) => {}
            Err(_) => reach.complete = false,
        }
    }
    reach
}

/// `owner`'s repositories as `token` sees them — an organisation's, or else a user's — that are not
/// archived, and whether GitHub answered with the scopes of a classic token that can push.
fn owner_repos(token: &Secret, owner: &str) -> Result<(Vec<String>, bool), String> {
    let within = std::time::Duration::from_secs(15);
    let ask = |kind: &str| {
        let path = format!(
            "/{kind}/{}/repos?per_page=30&sort=pushed",
            crate::github::path_segment(owner)
        );
        crate::github::get_json_and_headers(&path, token, within)
    };
    let (listed, headers) = match ask("orgs") {
        Err(e) if rejected(&e).is_some_and(|said| said.starts_with("404")) => ask("users")?,
        other => other?,
    };
    let classic = crate::github::header_in(&headers, "x-oauth-scopes").is_some_and(|scopes| {
        scopes
            .split(',')
            .any(|s| matches!(s.trim(), "repo" | "public_repo"))
    });
    let names = listed
        .as_array()
        .map(|repos| {
            repos
                .iter()
                .filter(|r| !r.get("archived").and_then(|a| a.as_bool()).unwrap_or(false))
                .filter_map(|r| r.get("full_name").and_then(|n| n.as_str()))
                .filter(|n| slug_is_nameable(n))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok((names, classic))
}

/// Ask [`reach_beyond`] about every usable stored token, and record what it found — the server's
/// twenty-minute tick, beside [`recheck_unchecked`]. A token stored before this check existed, or
/// one widened on GitHub since, is found here; one narrowed since has its flag cleared.
///
/// Only a complete answer replaces the flag. One that could not ask everything adds what it found
/// and takes nothing away, since a question it could not ask is not a "no". A repository the token
/// is stored for by the time the answer is written — shared with it meanwhile — is never listed.
/// Written only if the token file is the one asked about, as [`recheck_unchecked`] does. Returns a
/// sentence for each token whose flag this check raised or changed.
pub fn recheck_reach() -> Vec<String> {
    let mut said = Vec::new();
    for c in write_credentials()
        .into_iter()
        .filter(|c| c.problem().is_none() && c.turned_down.is_empty())
    {
        let path = credential_token_path(&c.id);
        let written = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let asked_about = written(&path);
        let Some(token) = crate::secret::read(&path).ok().flatten() else {
            continue;
        };
        let reach = reach_beyond(&token, &c.repos);
        if !reach.complete && !reach.all && reach.more.is_empty() {
            continue;
        }
        let mut now = None;
        let wrote = update_credentials(|all: &mut Vec<WriteCredential>| {
            let same = asked_about.is_some() && written(&path) == asked_about;
            if let Some(entry) = all.iter_mut().find(|e| e.id == c.id).filter(|_| same) {
                let before = (entry.reaches_all, entry.reaches_more.clone());
                let found = reach
                    .more
                    .iter()
                    .filter(|r| !entry.repos.iter().any(|own| same_repo(own, r)));
                match reach.complete || reach.all {
                    true => {
                        entry.reaches_all = reach.all;
                        entry.reaches_more = match reach.all {
                            true => Vec::new(),
                            false => found.cloned().collect(),
                        };
                    }
                    false => {
                        for r in found {
                            if !entry.reaches_more.iter().any(|m| same_repo(m, r)) {
                                entry.reaches_more.push(r.clone());
                            }
                        }
                    }
                }
                if (entry.reaches_all, entry.reaches_more.clone()) != before {
                    now = entry.reach_warning();
                }
            }
            Ok(())
        });
        match wrote {
            Err(why) => said.push(format!("the token {} uses: {why}", repos_phrase(&c.repos))),
            Ok(()) => said.extend(now),
        }
    }
    said
}

/// What the check of a token about to be saved found, for the entry it is saved under.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Checked {
    /// [`WriteCredential::unchecked`]: why GitHub could not be asked, or empty.
    pub unchecked: String,
    /// [`WriteCredential::cannot_read`]: what it can push to and not read, or empty.
    pub cannot_read: String,
    /// [`WriteCredential::reaches_more`] and [`WriteCredential::reaches_all`]: what else it can
    /// push to.
    pub reach: Reach,
    /// [`WriteCredential::expires`]: the date GitHub's reply carried, or empty when it carried
    /// none, which is not yet "no expiry" ([`Heard::expires`]).
    pub expires: String,
    /// [`WriteCredential::expiry_asked`]: when that reply came, and empty with `expires`.
    pub expiry_asked: String,
}

impl Checked {
    fn heard(mut self, expires: Option<String>) -> Checked {
        if let Some(when) = expires.filter(|w| !w.trim().is_empty()) {
            self.expires = when;
            self.expiry_asked = asked_now();
        }
        self
    }
}

/// The time an answer from GitHub is filed under: now, RFC 3339, to the second.
fn asked_now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Why a token was not saved, or a tick not added: the sentence, and the address GitHub gave when
/// the refusal is one the owner clears by authorising the token for an organisation's single
/// sign-on. Reads as its sentence wherever only the words are wanted (`?` into a `String` error).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Refusal {
    pub why: String,
    /// On `https://github.com/` or empty ([`crate::github::sso_url_in_headers`]).
    pub sso_url: String,
}

/// `url` if it is an address GitHub's single sign-on may be linked at, and empty if it is not
/// ([`crate::github::is_github_page`]). Only such an address is ever stored or put in a
/// [`Refusal`]; this is the check made again where one leaves for a browser, because
/// `identities.json` is the owner's file to edit and the page draws what it is served as a link.
pub fn sso_url_to_show(url: &str) -> &str {
    match crate::github::is_github_page(url) {
        true => url,
        false => "",
    }
}

impl From<Refusal> for String {
    fn from(r: Refusal) -> String {
        r.why
    }
}

impl From<String> for Refusal {
    fn from(why: String) -> Refusal {
        Refusal {
            why,
            sso_url: String::new(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// Ask GitHub about `token` for every repository in `slugs`, before it is saved (SKEIN-1239).
///
/// `Err` is the refusal, whole: each repository GitHub turned it down for and what it said, then
/// `kept` — what goes on working, which only the caller knows — then what to paste instead. `Ok`
/// carries why it could not be asked about some repository, for [`WriteCredential::unchecked`], and
/// what it can push to but not read, for [`WriteCredential::cannot_read`] (SKEIN-1338); both are
/// empty when GitHub says it can push to and read all of them.
pub fn check_new_token(token: &str, slugs: &[String], kept: &str) -> Result<Checked, Refusal> {
    let token = token.trim();
    if token.is_empty() {
        return Err("no token was given".to_string().into());
    }
    let token = Secret::new(token);
    let answers = ask_all(&token, slugs);
    if answers.turned_down.is_empty() {
        return Ok(Checked {
            unchecked: answers.not_asked.join("; "),
            cannot_read: answers.cannot_read.join("; "),
            reach: reach_beyond(&token, slugs),
            ..Checked::default()
        }
        .heard(answers.expires));
    }
    let whys: Vec<&str> = answers
        .turned_down
        .iter()
        .map(|(_, w)| w.as_str())
        .collect();
    let failing: Vec<&str> = answers
        .turned_down
        .iter()
        .map(|(s, _)| s.as_str())
        .collect();
    Err(Refusal {
        why: format!(
            "This token was not saved: {}. {kept}Paste a fine-grained token with Contents read \
             and write on {}.",
            whys.join("; "),
            repos_phrase(&failing)
        ),
        sso_url: answers.sso_url.unwrap_or_default(),
    })
}

/// Ask GitHub whether the token already stored as `id` can push to the repositories in `repos`
/// that are not ticked on it yet, before the ticks are saved (SKEIN-1670). A new token and a
/// replaced one are asked about first ([`check_new_token`]); a tick added later was saved
/// unasked, so any slug could be ticked on any token.
///
/// `Err` is the refusal: each new repository GitHub turned the token down for, in its words, and
/// that the ticks it had are as they were, since nothing is written here. `Ok` is what to record
/// with the save ([`mark_ticks_checked`]): why GitHub could not be asked, which saves the tick
/// unchecked as a new token is, and what the token can push to and not read.
///
/// Nothing is asked, and nothing refused, for a token that is not stored, for a credential with no
/// token file, or when no repository is new: unticking needs no answer from GitHub.
pub fn check_new_ticks(id: &str, repos: &[String]) -> Result<Checked, Refusal> {
    let Some(c) = write_credentials().into_iter().find(|c| c.id == id) else {
        return Ok(Checked::default());
    };
    let added: Vec<String> = repos
        .iter()
        .filter(|r| !c.repos.iter().any(|had| same_repo(had, r)))
        .cloned()
        .collect();
    let token = crate::secret::read(&credential_token_path(id))
        .ok()
        .flatten();
    let (Some(token), false) = (token, added.is_empty()) else {
        return Ok(Checked::default());
    };
    let answers = ask_all(&token, &added);
    if answers.turned_down.is_empty() {
        return Ok(Checked {
            unchecked: answers.not_asked.join("; "),
            cannot_read: answers.cannot_read.join("; "),
            ..Checked::default()
        }
        .heard(answers.expires));
    }
    let whys: Vec<&str> = answers
        .turned_down
        .iter()
        .map(|(_, w)| w.as_str())
        .collect();
    let failing: Vec<&str> = answers
        .turned_down
        .iter()
        .map(|(s, _)| s.as_str())
        .collect();
    Err(Refusal {
        why: format!(
            "{} {} not ticked: {}. The token keeps the repositories it was ticked for. Give it \
             Contents read and write on {} on GitHub, then tick again.",
            repos_phrase(&failing),
            match failing.len() {
                1 => "was",
                _ => "were",
            },
            whys.join("; "),
            repos_phrase(&failing)
        ),
        sso_url: answers.sso_url.unwrap_or_default(),
    })
}

/// Record what [`check_new_ticks`] said, after the ticks are saved: added to what the entry
/// already says, because the answer is about the new repositories alone and the token's earlier
/// check still stands for the others. An unchecked mark is asked again on the server's tick
/// ([`recheck_unchecked`]), about every repository on the token.
pub fn mark_ticks_checked(id: &str, checked: &Checked) -> Result<(), String> {
    if checked.unchecked.is_empty() && checked.cannot_read.is_empty() && checked.expires.is_empty()
    {
        return Ok(());
    }
    let also = |had: &str, new: &str| match (had.is_empty(), new.is_empty()) {
        (_, true) => had.to_string(),
        (true, false) => new.to_string(),
        (false, false) => format!("{had}; {new}"),
    };
    update_credentials(|all: &mut Vec<WriteCredential>| {
        if let Some(c) = all.iter_mut().find(|c| c.id == id) {
            c.unchecked = also(&c.unchecked, &checked.unchecked);
            c.cannot_read = also(&c.cannot_read, &checked.cannot_read);
            // The same token, asked a moment ago: a date it carried is the newer reading.
            if !checked.expires.is_empty() {
                c.expires = checked.expires.clone();
                c.expiry_asked = checked.expiry_asked.clone();
            }
        }
        Ok(())
    })
}

/// Store `token` as `slug`'s own, as [`store_repo_token`] does, once GitHub has said it can push
/// there — a repo card's "Store" and "Use for … alone", and the GitHub & keys pane (SKEIN-1239).
/// Answers as [`check_new_token`] does: the refusal, or why it was saved unchecked ("" when it was
/// checked). Turned down, nothing is written, and whatever `slug` pushed with before still works.
pub fn store_repo_token_checked(slug: &str, token: &str) -> Result<String, Refusal> {
    if !slug_is_nameable(slug) {
        return Err(format!("{slug:?} is not a repository").into());
    }
    let kept = match credential_for(slug) {
        Some(_) => format!("{slug} keeps the token it had. "),
        None => String::new(),
    };
    let checked = check_new_token(token, &[slug.to_string()], &kept)?;
    store_repo_token_marked(slug, token, &checked)?;
    Ok(checked.unchecked)
}

/// Replace the token of stored credential `id` and nothing else — a shared token rotated from any
/// card that shares it — once GitHub has said the new one can push to **every** repository on it
/// (SKEIN-1239). One it cannot push to would leave that repo's boxes with nothing to push with and
/// the token that could gone, so the refusal names each that fails and the old token stays.
pub fn replace_token_checked(id: &str, token: &str) -> Result<String, Refusal> {
    let Some(c) = write_credentials().into_iter().find(|c| c.id == id) else {
        return Err(format!("there is no stored token called {id:?} any more").into());
    };
    let kept = match (credential_has_token(id), c.repos.as_slice()) {
        (false, _) | (_, []) => String::new(),
        (true, [one]) => format!("{one} keeps the token it had. "),
        (true, all) => format!(
            "{} keep the token they share now, and a token that replaces it has to push to every \
             one of them. ",
            repos_phrase(all)
        ),
    };
    let checked = check_new_token(token, &c.repos, &kept)?;
    mark_checked(id, &checked)?;
    set_credential_token(id, token)?;
    Ok(checked.unchecked)
}

/// Record what the check of a token about to be stored under `id` said: why it could not be asked,
/// or "" — and forget any earlier `turned_down`, which was about the token being replaced. Written
/// before the token, so a new token never sits behind an older "checked".
pub fn mark_checked(id: &str, checked: &Checked) -> Result<(), String> {
    update_credentials(|all: &mut Vec<WriteCredential>| {
        if let Some(c) = all.iter_mut().find(|c| c.id == id) {
            c.unchecked = checked.unchecked.clone();
            c.cannot_read = checked.cannot_read.clone();
            c.reaches_more = checked.reach.more.clone();
            c.reaches_all = checked.reach.all;
            c.turned_down.clear();
            // What was known of the token before is not about this one: its date is the one
            // this check heard, or unknown until the next ask ([`recheck_expiry`]).
            c.expires = checked.expires.clone();
            c.expiry_asked = checked.expiry_asked.clone();
            c.sso_url.clear();
            c.sso_asked.clear();
            c.refused_asks = 0;
            c.refused_asked.clear();
        }
        Ok(())
    })
}

/// Ask GitHub about every token saved [`WriteCredential::unchecked`], and record the answer — the
/// server's twenty-minute tick (SKEIN-1239). Pushes to all its repositories: the mark is cleared.
/// Turned down for any: what GitHub said moves to `turned_down`, for the card to show, and the
/// token stays where it is — it replaced the one before it, and taking it would leave nothing to
/// push with. Still out of reach: left marked for the next tick. Returns a sentence for each token
/// GitHub turned down.
///
/// A token that pushes but was saved [`WriteCredential::cannot_read`] is asked about too, so adding
/// the missing permissions on GitHub clears the card's line within the tick (SKEIN-1338). Only its
/// `cannot_read` is rewritten, and only from an answer for every repository it covers: a GitHub out
/// of reach does not make a checked token read as unchecked.
///
/// The answer is written only if the token on disk is still the one asked about — its file not
/// written since, and its entry still marked as it was: a token saved while GitHub was being asked
/// has its own check, and this one's answer is not about it.
pub fn recheck_unchecked() -> Vec<String> {
    let mut said = Vec::new();
    for c in write_credentials()
        .into_iter()
        .filter(|c| !c.unchecked.is_empty() || !c.cannot_read.is_empty())
    {
        let was_unchecked = !c.unchecked.is_empty();
        let path = credential_token_path(&c.id);
        let written = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let asked_about = written(&path);
        let Some(token) = crate::secret::read(&path).ok().flatten() else {
            continue;
        };
        let answers = ask_all(&token, &c.repos);
        let filed = Filed::from(&answers);
        let all_answered = answers.turned_down.is_empty() && answers.not_asked.is_empty();
        let wrote = update_credentials(|all: &mut Vec<WriteCredential>| {
            // Told by when the file was written and what the entry still says, rather than by
            // comparing tokens, so the bytes never leave their type here.
            let same = asked_about.is_some() && written(&path) == asked_about;
            if let Some(entry) = all
                .iter_mut()
                .find(|e| {
                    e.id == c.id && e.unchecked == c.unchecked && e.cannot_read == c.cannot_read
                })
                .filter(|_| same)
            {
                if was_unchecked {
                    filed.onto(entry);
                } else if all_answered {
                    entry.cannot_read = filed.cannot_read.clone();
                }
                if let Some(when) = answers.expires.as_ref().filter(|w| !w.trim().is_empty()) {
                    entry.expires = when.clone();
                    entry.expiry_asked = asked_now();
                }
            }
            Ok(())
        });
        if let Err(why) = wrote {
            said.push(format!("the token {} uses: {why}", repos_phrase(&c.repos)));
        } else if was_unchecked && !filed.turned_down.is_empty() {
            said.push(format!(
                "the token {} uses: {}",
                repos_phrase(&c.repos),
                filed.turned_down
            ));
        }
    }
    said
}

/// What a whole check of a stored token ([`ask_all`]) comes to on its entry, worked out before the
/// list is locked: turned down, or unchecked, or neither, with what it cannot read.
struct Filed {
    unchecked: String,
    turned_down: String,
    cannot_read: String,
    sso_url: String,
    /// When GitHub said what it said, for `sso_asked` and `refused_asked`.
    asked: String,
}

impl Filed {
    fn from(answers: &Answers) -> Filed {
        let turned_down: Vec<&str> = answers
            .turned_down
            .iter()
            .map(|(_, w)| w.as_str())
            .collect();
        let turned_down = turned_down.join("; ");
        Filed {
            unchecked: match turned_down.is_empty() {
                true => answers.not_asked.join("; "),
                false => String::new(),
            },
            cannot_read: answers.cannot_read.join("; "),
            // The address is kept with the refusal it came with, and goes when the refusal does.
            sso_url: match turned_down.is_empty() {
                true => String::new(),
                false => answers.sso_url.clone().unwrap_or_default(),
            },
            turned_down,
            asked: asked_now(),
        }
    }

    /// Write it onto `entry`. A refusal that is the one the entry had already is asked about again
    /// on the same wait as before; any other starts the waiting from nothing.
    fn onto(&self, entry: &mut WriteCredential) {
        let same_refusal = !self.turned_down.is_empty() && entry.turned_down == self.turned_down;
        entry.refused_asks = match same_refusal {
            true => entry.refused_asks.saturating_add(1),
            false => 0,
        };
        entry.refused_asked = match self.turned_down.is_empty() {
            true => String::new(),
            false => self.asked.clone(),
        };
        entry.unchecked = self.unchecked.clone();
        entry.turned_down = self.turned_down.clone();
        entry.cannot_read = self.cannot_read.clone();
        entry.sso_url = self.sso_url.clone();
        entry.sso_asked = match self.sso_url.is_empty() {
            true => String::new(),
            false => self.asked.clone(),
        };
    }
}

/// How long after GitHub last turned a token down [`recheck_turned_down`] waits before asking
/// again, when it has asked `asks` times running and been refused each time: one tick, twenty
/// minutes, for the first three, so a token authorised within the hour GitHub's single sign-on
/// link lasts clears on the tick after; then twice the wait before it, from forty minutes, to at
/// most six hours.
fn ask_again_after(asks: u32) -> std::time::Duration {
    const TICK: u64 = 20 * 60;
    const MOST: u64 = 6 * 60 * 60;
    let wait = match asks {
        0..=2 => TICK,
        n => TICK.saturating_mul(1 << (n - 2).min(16)),
    };
    std::time::Duration::from_secs(wait.min(MOST))
}

/// Whether `c`, turned down, is due to be asked about again at `now` ([`ask_again_after`]). Two
/// minutes are allowed for the tick's own work, so a token last asked a tick ago is due on this
/// one. A time that cannot be read, or none, is due.
fn ask_again_due(c: &WriteCredential, now: chrono::DateTime<chrono::Utc>) -> bool {
    let Ok(last) = chrono::DateTime::parse_from_rfc3339(&c.refused_asked) else {
        return true;
    };
    let wait = chrono::Duration::from_std(ask_again_after(c.refused_asks))
        .unwrap_or(chrono::Duration::MAX);
    now.signed_duration_since(last) + chrono::Duration::minutes(2) >= wait
}

/// The repository to ask about again for a token GitHub turned down: the first one its refusal
/// names, in the words [`ask_before_saving`] writes, or the first it is ticked for when the
/// refusal names none of them.
fn refused_repo(c: &WriteCredential) -> Option<&str> {
    c.repos
        .iter()
        .find(|s| {
            c.turned_down.contains(&format!("rejected it for {s} ("))
                || c.turned_down
                    .contains(&format!("it can read {s} but not push"))
        })
        .or(c.repos.first())
        .map(String::as_str)
}

/// **Ask GitHub again about every token it turned down**, the server's twenty-minute tick after
/// [`recheck_unchecked`] (SKEIN-1688). A token refused for an organisation's single sign-on is
/// authorised on GitHub, not in skein, so nothing the owner does here would otherwise tell skein
/// to ask; without this its line went on saying it was refused until the same token was pasted
/// again.
///
/// **Bounded: one request per refused token per tick, and fewer as GitHub goes on refusing it.**
/// The one request is the repository its refusal names, asked whether the token can push there
/// and nothing else. Still refused: counted, and asked again after [`ask_again_after`] — every
/// tick for the first hour, then forty minutes, eighty, and so on to six hours — with a fresh
/// single sign-on address put in place of the old one, which stops working within the hour.
/// Accepted: the token is checked whole, as one being saved is, about every repository it is
/// ticked for, once; what that finds replaces the refusal, and the address goes with it. GitHub
/// out of reach: nothing is written, and it is asked on the next tick.
///
/// Written only if the token file and the refusal are still the ones asked about, as
/// [`recheck_unchecked`] does. Returns a sentence for each token GitHub accepts again, and for each
/// entry that could not be written.
pub fn recheck_turned_down() -> Vec<String> {
    let now = chrono::Utc::now();
    let mut said = Vec::new();
    for c in write_credentials().into_iter().filter(|c| {
        c.problem().is_none()
            && !c.turned_down.is_empty()
            && c.unchecked.is_empty()
            && ask_again_due(c, now)
    }) {
        let Some(slug) = refused_repo(&c).map(str::to_string) else {
            continue;
        };
        let path = credential_token_path(&c.id);
        let written = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let asked_about = written(&path);
        let Some(token) = crate::secret::read(&path).ok().flatten() else {
            continue;
        };
        let (answer, heard) = ask_before_saving(&token, &slug, false);
        let whole = match answer {
            Answer::NotAsked(_) => continue,
            Answer::TurnedDown(_) => None,
            Answer::Pushes(_) => Some(ask_all(&token, &c.repos)),
        };
        let filed = whole.as_ref().map(Filed::from);
        let asked = asked_now();
        let wrote = update_credentials(|all: &mut Vec<WriteCredential>| {
            let same = asked_about.is_some() && written(&path) == asked_about;
            if let Some(entry) = all
                .iter_mut()
                .find(|e| e.id == c.id && e.turned_down == c.turned_down && e.unchecked.is_empty())
                .filter(|_| same)
            {
                match (&filed, &whole) {
                    (Some(filed), Some(answers)) => {
                        filed.onto(entry);
                        if let Some(when) =
                            answers.expires.as_ref().filter(|w| !w.trim().is_empty())
                        {
                            entry.expires = when.clone();
                            entry.expiry_asked = filed.asked.clone();
                        }
                    }
                    _ => {
                        entry.refused_asks = entry.refused_asks.saturating_add(1);
                        entry.refused_asked = asked.clone();
                        if let Some(url) = heard.sso_url.as_ref().filter(|u| !u.is_empty()) {
                            entry.sso_url = url.clone();
                            entry.sso_asked = asked.clone();
                        }
                    }
                }
            }
            Ok(())
        });
        match (wrote, &filed) {
            (Err(why), _) => said.push(format!("the token {} uses: {why}", repos_phrase(&c.repos))),
            (Ok(()), Some(filed)) if filed.turned_down.is_empty() => said.push(format!(
                "the token {} uses: GitHub accepts it again for {slug}",
                repos_phrase(&c.repos)
            )),
            _ => {}
        }
    }
    said
}

/// Ask GitHub when every stored token expires, and file each answer on its entry — the server's
/// twenty-minute tick, beside [`recheck_reach`] (SKEIN-1669). One request per token, to the
/// endpoint [`crate::github::token_expiry`] measured the header on.
///
/// **Only an answer is written.** A date GitHub named, or its saying nothing of one for a token it
/// accepted, replaces what was there, under the time it was asked. A refusal, a rate limit or a
/// network out of reach writes nothing: what GitHub said last stays, with the older time beside
/// it, because a 401 carries no date and is not the news that the token never expires. The date
/// is kept as GitHub spelled it; whoever reads it does the arithmetic against its own clock.
///
/// Written only if the token file is the one asked about, as [`recheck_unchecked`] does. Returns
/// a sentence for each entry that could not be written.
pub fn recheck_expiry() -> Vec<String> {
    let mut said = Vec::new();
    for c in write_credentials()
        .into_iter()
        .filter(|c| c.problem().is_none())
    {
        let path = credential_token_path(&c.id);
        let written = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let asked_about = written(&path);
        let Some(token) = crate::secret::read(&path).ok().flatten() else {
            continue;
        };
        let Ok(expires) = crate::github::token_expiry(&token) else {
            continue;
        };
        let expires = expires.unwrap_or_default();
        let asked = asked_now();
        let wrote = update_credentials(|all: &mut Vec<WriteCredential>| {
            let same = asked_about.is_some() && written(&path) == asked_about;
            if let Some(entry) = all.iter_mut().find(|e| e.id == c.id).filter(|_| same) {
                entry.expires = expires.clone();
                entry.expiry_asked = asked.clone();
            }
            Ok(())
        });
        if let Err(why) = wrote {
            said.push(format!("the token {} uses: {why}", repos_phrase(&c.repos)));
        }
    }
    said
}

/// Store (or, with an empty value, forget) a credential's token.
///
/// `token` arrives as a `&str` because that is the shape it arrives in — typed into Settings and
/// carried in a request body — and becomes a [`Secret`] at the last moment before it reaches disk.
pub fn set_credential_token(id: &str, token: &str) -> Result<(), String> {
    if !valid_credential_id(id) {
        return Err(format!("not a credential id: {id:?}"));
    }
    credentials_changed();
    let path = credential_token_path(id);
    let token = token.trim();
    if token.is_empty() {
        return crate::secret::forget(&path);
    }
    let dir = crate::config::skein_home().join("github-pats");
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let token = Secret::new(token);
    crate::secret::write(&path, &token)?;
    // What kind of token it is, read off the token and recorded beside its ticks. Only an entry
    // that exists is touched, so a token written before its description stays without one.
    let kind = token_kind(&token, false);
    let known = write_credentials()
        .iter()
        .any(|c| c.id == id && c.kind != kind);
    match known {
        false => Ok(()),
        true => update_credentials(|all: &mut Vec<WriteCredential>| {
            if let Some(c) = all.iter_mut().find(|c| c.id == id) {
                c.kind = kind;
            }
            Ok(())
        }),
    }
}

/// Forget a credential entirely — its description and its token.
///
/// Under the lock and refusing on an unreadable list, exactly as [`set_write_credential`] does:
/// forgetting one credential must not be how the other four are forgotten.
///
/// **The token goes first, and the order is deliberate.** If the list cannot be written — a refusal
/// here, or a full disk — the entry stays behind with no token, which the cockpit already shows as
/// "no token stored" and a person can act on. The other order would leave the opposite: a live
/// secret in `github-pats/` that no entry names, so nothing will use it again and nobody will be
/// told it is there.
pub fn remove_write_credential(id: &str) -> Result<(), String> {
    if !valid_credential_id(id) {
        return Err(format!("not a credential id: {id:?}"));
    }
    let _ = set_credential_token(id, "");
    update_credentials(|all: &mut Vec<WriteCredential>| {
        all.retain(|c| c.id != id);
        Ok(())
    })
}

/// One repository's answer to "could a box actually push here?"
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResult {
    pub repo: String,
    pub ok: bool,
    /// Where the credential came from — `app` or a stored token's id — or why there is none.
    pub detail: String,
}

/// Actually mint a token for every managed repo, and say what happened.
///
/// [`scope_status`] is deliberately offline, which means it can only report that a credential is
/// *configured*: an App ID that GitHub rejects, a key belonging to a different App, or an App
/// installed on none of these repositories all read as ready. That gap is the whole reason a user
/// cannot tell a working setup from a broken one, and it cannot be closed without spending a round
/// trip — so this is the explicit act that spends it, rather than a background check that would
/// make a slow morning look like a broken fleet.
///
/// The tokens minted here are thrown away. Nothing is placed in a box; this only asks GitHub
/// whether it *would* issue one.
///
/// **A stored PAT is checked against GitHub too, and that is not a detail.** [`mint_token`] returns a
/// stored token verbatim without a round trip — correctly, since minting it is not skein's job — so
/// asking it alone answered "is a token on disk", not "does this token work". An expired or revoked
/// PAT reported **ok**. That is exactly the wrong way round: the App path renews itself hourly and
/// cannot quietly rot, while a PAT carries an expiry its owner chose months ago and fails silently.
/// The credential most in need of checking was the one the check could not see.
pub fn probe_credentials() -> Vec<ProbeResult> {
    let mut out = Vec::new();
    for repo in crate::repos::load_repos() {
        let Some(slug) = repo_slug(&repo) else {
            out.push(ProbeResult {
                repo: repo.id,
                ok: true,
                detail: "no GitHub remote — nothing to scope, and nowhere to push".into(),
            });
            continue;
        };
        out.push(match mint_token_from(&slug) {
            // Minted by the App: GitHub answered a moment ago, and the token is good for an
            // hour. Nothing further to ask.
            Ok((_, Minted::App)) => ProbeResult {
                repo: slug,
                ok: true,
                detail: "a write token was issued by the GitHub App".into(),
            },
            Ok((
                token,
                Minted::Token {
                    credential: c,
                    app_failed,
                },
            )) => {
                let named = match c.label.trim().is_empty() {
                    true => c.id.clone(),
                    false => c.label.clone(),
                };
                let source = format!("stored token “{named}”");
                // The App goes first for a repository whose identity owns it (SKEIN-1600), so a
                // token here means it could not mint, and the check says why rather than letting
                // a working fallback hide a broken App.
                let fallback = match &app_failed {
                    Some(why) => format!(" (the GitHub App could not: {why})"),
                    None => String::new(),
                };
                match check_token(&token, &slug) {
                    Ok(true) => ProbeResult {
                        repo: slug,
                        ok: true,
                        detail: format!("{source} works, and GitHub says it may push{fallback}"),
                    },
                    // Reachable and refused. Named separately from "cannot reach GitHub" because
                    // one is a credential to replace and the other is a network to wait out.
                    Ok(false) => ProbeResult {
                        repo: slug.clone(),
                        ok: false,
                        detail: format!(
                            "{source} cannot write {slug} — expired, revoked, or scoped to another \
                             repository. Press Replace token on it under Settings → GitHub \
                             identities{fallback}"
                        ),
                    },
                    Err(e) => ProbeResult {
                        repo: slug,
                        ok: false,
                        detail: format!("{source} could not be checked: {e}{fallback}"),
                    },
                }
            }
            Err(e) => ProbeResult {
                repo: slug,
                ok: false,
                detail: e,
            },
        });
    }
    out
}

/// Does `token` actually carry push rights for `slug` right now?
///
/// `GET /repos/{slug}` returns a `permissions` object for an authenticated caller, so one request
/// answers both halves — the token is still valid, *and* it reaches this repository with write. A
/// 401/404 is the answer for an expired token and for one scoped somewhere else alike, which is why
/// the message above names both rather than guessing between them.
///
/// The token goes in a `--config` document, never argv: a command line is readable by every process
/// on the host, and this is a live push credential. That is [`crate::github`]'s doing rather than
/// this module's — see the note on the module about why there is only one client left.
fn check_token(token: &Secret, slug: &str) -> Result<bool, String> {
    match crate::github::get_json(&crate::github::repo_path(slug), token) {
        Ok(v) => Ok(v
            .get("permissions")
            .and_then(|p| p.get("push"))
            .and_then(|p| p.as_bool())
            .unwrap_or(false)),
        // GitHub answering "Bad credentials" is a *successful* check with a negative answer, not a
        // failure to check. Told apart here so an expired PAT reads as a credential to replace
        // rather than as a network problem to retry.
        Err(e) if e.contains("Bad credentials") || e.contains("Not Found") => Ok(false),
        Err(e) => Err(e),
    }
}

/// An optional read-only PAT covering everything its owner chose.
///
/// **Optional, and deliberately so.** Configuring skein should ask for *one* kind of credential, not
/// two: with an App, reads already come from the installation, and on the PAT path a per-repo write
/// token plus the public repos that need no token covers the ordinary case. This exists for someone who
/// specifically wants cross-repo reads of private repos without running an App — never as a step the
/// setup asks for.
pub fn read_pat() -> Option<Secret> {
    crate::secret::read(&crate::config::skein_home().join("github-read-token"))
        .ok()
        .flatten()
}

/// Store (or, empty, forget) the optional read-only PAT.
pub fn set_read_pat(token: &str) -> Result<(), String> {
    credentials_changed();
    let home = crate::config::skein_home();
    let path = home.join("github-read-token");
    let token = token.trim();
    if token.is_empty() {
        crate::secret::forget(&path)?;
        return note_read_token(false);
    }
    std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    crate::secret::write(&path, &Secret::new(token))?;
    note_read_token(true)
}

// ───────────────────────────── which of your credentials reaches a repository ─────────────────────────────

/// Where a GitHub token skein acts with came from.
///
/// The order is the point: skein offers several ways to give it GitHub access, and the review queue
/// used to require a fourth — `gh auth login` — because it was built out of the `gh` CLI and `gh`
/// only knows its own store. One credential the user chose should do every job it is capable of.
///
/// **Which order depends on the question** (the owner's decision of 2026-09-27, SKEIN-953). A call
/// about one repository asks [`credential_for_repo`], which puts that repository's own stored token
/// first; the one call that is about nobody's repository — "who am I", `prq::viewer` — asks
/// `prq`'s host credential, which has no repository to prefer.
///
/// Here rather than in `prq` because both of skein's GitHub paths need it: `prq`'s API calls and
/// `repos`' fleet-side git (`repos::fleet_git`), and `repos` may reach `gitgate` but not `prq`
/// (`docs/modules.toml`). `prq` re-exports it, so its callers spell it as they always have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GhToken {
    /// `$GH_TOKEN` / `$GITHUB_TOKEN`.
    Environment,
    /// The read token stored in Settings. A user's own PAT, broad by design and **for reads only**:
    /// [`credential_for_repo`] never hands it to a write (SKEIN-1176), because a contents:read token
    /// fails every post, merge and label it is given.
    ReadToken,
    /// A per-repo token the owner stored. For a call about its own repository it is the first
    /// choice; for "who am I", which names no repository, any one of them can say who its owner is.
    WritePat,
    /// The host's own `gh` login, asked for last.
    ///
    /// It was missing, and its absence contradicted this list's own reason for existing: skein used
    /// to read this login itself, to put the account token in front of every box, so a fleet whose
    /// boxes pushed as you necessarily had a credential here that could say who you are. Reported
    /// from a live fleet: `skein doctor` showing `gh secret seeded` and `boxes push with this
    /// account's gh token` three lines above `github token none`, with every pull request queue
    /// answering 502.
    ///
    /// That seeding is gone with the machine-global store (architecture §13a), so this arm no longer
    /// has a fleet-wide caller keeping it warm — which makes it more important rather than less, as
    /// the queue's last resort on a machine where somebody has run `gh auth login`.
    GhCli,
    /// Nothing. The queue says so instead of reporting an empty queue, which is the one failure it
    /// must never look like.
    None,
}

impl GhToken {
    pub fn label(self) -> &'static str {
        match self {
            GhToken::Environment => "$GH_TOKEN",
            GhToken::ReadToken => "the read token in Settings",
            GhToken::WritePat => "a repository write token you stored",
            GhToken::GhCli => "the host's `gh` login",
            GhToken::None => "no token at all",
        }
    }

    /// A stable word for the source, for the cockpit to choose its own sentence by — the page names
    /// where to renew a credential, and that differs by source (SKEIN-1179).
    pub fn key(self) -> &'static str {
        match self {
            GhToken::Environment => "env",
            GhToken::ReadToken => "read",
            GhToken::WritePat => "repo",
            GhToken::GhCli => "gh",
            GhToken::None => "none",
        }
    }
}

/// What a repository-scoped call is going to do with the token it asks for.
///
/// Two values because there are two kinds of credential a person gives skein: tokens that may act,
/// and the read token, which may only look (SKEIN-1176). A verdict, a merge, a label, a resolved
/// thread, a deleted branch, and a review session that posts its own findings are all `Write`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Read,
    Write,
}

/// `$GH_TOKEN`, then `$GITHUB_TOKEN`, when either says anything. Read on every call.
pub fn environment_token() -> Option<Secret> {
    ["GH_TOKEN", "GITHUB_TOKEN"].iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(|value| Secret::new(value.trim()))
    })
}

/// The host's `gh` login, once asked: `None` until then, `Some(None)` when `gh` had nothing.
static GH_CLI: std::sync::Mutex<Option<Option<Secret>>> = std::sync::Mutex::new(None);

/// The host's `gh` login — **the one credential source that is remembered**, found or not.
///
/// Every other source is an environment read or a small file read, which is nothing beside the
/// network call every caller is about to make, so they are read again on every call and a token
/// replaced or forgotten in Settings is the one the next call uses (SKEIN-1177). This one is a
/// subprocess with a 15-second ceiling that can unlock a system keyring on a modern Linux, and
/// re-running it per GitHub request — several per queue refresh, per repo, every three minutes from
/// the badge poll — would turn a host with no credential from slow to unusable. So `gh` is asked
/// once per process, and a host given a `gh` login after startup needs a restart. The routes the
/// cockpit sends a person to — Settings, which writes the files [`credential_for`] and [`read_pat`]
/// read — do not. A login GitHub refuses with a 401 is asked for again, once, by `prq::viewer`
/// (SKEIN-1281), so a `gh` token rotated on the host is picked up without one.
pub fn gh_login() -> Option<Secret> {
    let mut asked = match GH_CLI.lock() {
        Ok(asked) => asked,
        Err(poisoned) => poisoned.into_inner(),
    };
    if asked.is_none() {
        *asked = Some(crate::repos::gh_cli_token().map(|t| Secret::new(&t)));
    }
    // A fresh `Secret` per caller rather than the remembered one, because [`Secret`] has no `Clone`
    // on purpose: every copy is another buffer to scrub, so a copy is made where somebody can see
    // it being made.
    asked
        .as_ref()
        .and_then(|found| found.as_ref())
        .map(|held| Secret::new(held.expose()))
}

/// Forget what `gh` said, so the next [`gh_login`] asks it again. For tests, which put a different
/// stub `gh` on `PATH` each.
pub fn forget_gh_login() {
    if let Ok(mut asked) = GH_CLI.lock() {
        *asked = None;
    }
    credentials_changed();
}

/// Bumped whenever a credential skein holds is stored, replaced or forgotten here, so an answer
/// remembered from GitHub about "whichever token was in use" can tell it is about a token that may
/// be gone (SKEIN-1280: `prq::viewer`). A count rather than the token itself, so nothing holding
/// the memo ever holds a credential.
static CREDENTIALS_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn credentials_changed() {
    CREDENTIALS_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// See [`CREDENTIALS_GENERATION`].
pub fn credentials_generation() -> u64 {
    CREDENTIALS_GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

/// **The one resolver for a GitHub credential about one repository** (SKEIN-953, the owner's
/// decision of 2026-09-27): which of your credentials reaches `slug`, and where it came from.
///
/// 1. The token you stored for `slug` ([`credential_for`]) — the same one its boxes push with.
///    Only the repository's own identity's tokens count. Host-side calls never use the App, so
///    the order inside an identity ([`mint_token`]: the App first) does not apply here.
/// 2. `$GH_TOKEN` / `$GITHUB_TOKEN`.
/// 3. The read token — **for [`Need::Read`] only** (SKEIN-1176).
/// 4. The host's `gh` login.
/// 5. Nothing.
///
/// Every GitHub API call skein makes about a repository asks this (`prq::token_for`), and so does
/// the fleet-side git that clones and fetches mirrors (`repos::fleet_git`) — one resolver, so the
/// queue, the verdict, the merge and the mirror of one repository cannot disagree about which
/// token reaches it.
///
/// There is no "any stored token" step. That was the host token's, and it handed repository A's
/// token to every call about repository B — a fine-grained PAT outside its scope answers 401, so
/// the call failed while a token that covered B sat one line further down the file (SKEIN-953).
///
/// Read fresh on every call, stored files included (SKEIN-1177); only `gh` is asked once. Nothing
/// is kept per repository in a process-wide slot, which was SKEIN-953's own constraint.
pub fn credential_for_repo(slug: &str, need: Need) -> (GhToken, Option<Secret>) {
    if let Some((_, token)) = credential_for(slug) {
        return (GhToken::WritePat, Some(token));
    }
    if let Some(token) = environment_token() {
        return (GhToken::Environment, Some(token));
    }
    if need == Need::Read {
        if let Some(pat) = read_pat() {
            return (GhToken::ReadToken, Some(pat));
        }
    }
    match gh_login() {
        Some(token) => (GhToken::GhCli, Some(token)),
        None => (GhToken::None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitgate::testkit::*;

    /// Register `slug` as a box's own repo, under the identity holding a token ticked for it, and
    /// place a token for it, as a live fleet would. A repository with no identity gets its boxes
    /// nothing (SKEIN-1643), so the identity is what makes the token placeable at all.
    fn box_holding(name: &str, slug: &str) -> std::path::PathBuf {
        let identity = write_credentials()
            .iter()
            .find(|c| c.covers(slug))
            .and_then(|c| identity_of_credential(&c.id));
        assert!(identity.is_some(), "no identity holds a token for {slug}");
        crate::repos::save_repos(&[crate::repos::Repo {
            id: name.into(),
            identity,
            source: format!("https://github.com/{slug}.git"),
            store: String::new(),
            plane_project: String::new(),
            sync_connection: String::new(),
            review_queue: true,
            ..Default::default()
        }])
        .unwrap();
        let problems = refresh_tokens(name);
        let path = std::path::PathBuf::from(token_file(name, slug));
        assert!(
            path.exists(),
            "the fixture never placed a token ({problems:?})"
        );
        path
    }

    /// The revocation gap. Forgetting a stored PAT left every box still holding it.
    ///
    /// The repo is the box's *own*, so it stays "wanted" and the prune never touches it — and the
    /// mint, having nothing left to mint from, used to fail and leave the previous file exactly
    /// where it was. A stored PAT does not expire on its own, so nothing would ever have removed it:
    /// "Forget" reported success and revoked nothing.
    #[test]
    fn forgetting_a_stored_token_takes_it_away_from_the_boxes_holding_it() {
        let (_lock, _home, _env) = fresh_home();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        set_credential_token("mine", "skein-test-pat-XYZ").unwrap();
        // A second, unrelated credential, so the fleet can still issue *something* after the first
        // is forgotten: this one has to fail to mint for the box's own repository alone.
        set_write_credential("other", "elsewhere", &["b/two".into()]).unwrap();
        set_credential_token("other", "skein-test-pat-OTHER").unwrap();

        let path = box_holding("worker", "a/one");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "skein-test-pat-XYZ"
        );

        remove_write_credential("mine").unwrap();
        let problems = refresh_tokens("worker");

        assert!(
            !path.exists(),
            "the box is still holding a credential its owner withdrew"
        );
        assert!(
            problems.iter().any(|p| p.contains("withdrawn")),
            "a withdrawal has to be reported, not done silently: {problems:?}"
        );
    }

    /// **A box of a repository with no identity holds nothing** (SKEIN-1643; the owner's decision
    /// of 2026-12-10). Its repository losing its identity takes the token it was holding, rather
    /// than merely stopping its refresh: a stored PAT is handed over verbatim and expires whenever
    /// its owner said — possibly never — and a box in no identity used to keep the order from before
    /// identities, so the same token went on being placed.
    ///
    /// What would make it fail: `grant_identity` serving a box whose own repository is
    /// `Unassigned`, as it did (the token is placed again, and the first assertion fails).
    #[test]
    fn a_box_whose_repository_has_no_identity_is_given_nothing() {
        let (_lock, _home, _env) = fresh_home();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        set_credential_token("mine", "skein-test-pat-XYZ").unwrap();
        let path = box_holding("worker", "a/one");

        crate::repos::update_repos(|repos| {
            repos.iter_mut().for_each(|r| r.identity = None);
            Ok(())
        })
        .unwrap();
        let problems = refresh_tokens("worker");

        assert!(
            !path.exists(),
            "a box whose repository has no identity is still holding a token: {problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("has no GitHub identity")),
            "the refusal does not say why: {problems:?}"
        );
    }

    /// **A box still running as it was started at fleet scope holds no tokens until it restarts**
    /// (SKEIN-1331, SKEIN-1643). It started with the account-wide credential, before that scope was
    /// removed, and has no use for a token; one left in its state directory would outlive the grant
    /// behind it. Once it is no longer running so, it is scoped like every box and the token is
    /// placed.
    ///
    /// The box is "running" the way the liveness sweep decides it: its anchor is this test
    /// process, stamped with the real boot id and start time. What would make it fail: dropping the
    /// running-record half of `box_takes_tokens` (the token stays while it runs unscoped), or
    /// reading it for a box that is not running (the token never comes back).
    #[test]
    fn a_box_still_running_unscoped_holds_no_tokens_until_it_restarts() {
        let (_lock, home, mut env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        env.set("SKEIN_FLEET_ROOT", home.as_ref() as &std::path::Path);
        set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        set_credential_token("mine", "skein-test-pat-XYZ").unwrap();
        let path = box_holding("worker", "a/one");
        let started_unscoped = |ns_start: u64| crate::place::PlaceRecord {
            sandbox: crate::place::fleet_sandbox(),
            ns_pid: std::process::id(),
            generation: std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .unwrap()
                .trim()
                .to_string(),
            ns_start,
            scoped: Some(false),
            ..Default::default()
        };
        let own_start = crate::place::parse_proc_starttime(
            &std::fs::read_to_string("/proc/self/stat").unwrap(),
        )
        .unwrap();
        crate::place::record_place("worker", &started_unscoped(own_start)).unwrap();
        crate::fleet::forget_fleet_liveness();

        let problems = refresh_tokens("worker");
        assert!(
            !path.exists(),
            "a box still running unscoped was left holding a token: {problems:?}"
        );

        // Stopped — the anchor names a process that started at another time — and the next
        // refresh places the token, as for every box.
        crate::place::record_place("worker", &started_unscoped(own_start + 1)).unwrap();
        crate::fleet::forget_fleet_liveness();
        let problems = refresh_tokens("worker");
        assert!(
            path.exists(),
            "a box no longer running unscoped was not given its token: {problems:?}"
        );
    }

    /// A token is never world-readable, not even for the instant between write and chmod.
    ///
    /// `write_atomic` creates its temp with the umask and would be chmodded afterwards, which is the
    /// window this closes. Not a boundary between boxes — they share a uid — but it is the rule the
    /// rest of this module already follows, and the tokens handed to boxes were the ones not
    /// following it.
    #[cfg(unix)]
    #[test]
    fn a_placed_token_is_never_readable_by_anyone_else() {
        use std::os::unix::fs::PermissionsExt;
        let (_lock, home, _env) = fresh_home();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        set_credential_token("mine", "skein-test-pat-XYZ").unwrap();
        let path = box_holding("worker", "a/one");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "a placed token was {mode:o}");

        // And the same rule for the credential store the host keeps.
        let stored = crate::config::skein_home().join("github-pats").join("mine");
        let mode = std::fs::metadata(&stored).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the stored token was {mode:o}");
        drop(home);
    }

    /// **A repository in no identity is given the token stored for it, and one with none an error
    /// naming where to add one.** The order from before identities, kept for repositories nobody
    /// has assigned; inside an identity that owns the App, the App goes first instead (SKEIN-1600,
    /// `mint::tests::inside_an_identity_the_app_goes_before_its_token_and_the_token_is_the_fallback`).
    #[test]
    fn a_repo_in_no_identity_is_given_the_token_stored_for_it() {
        let (_lock, _home, _env) = fresh_home();
        set_write_credential("mine", "my one repo", &["a/one".into()]).unwrap();
        set_credential_token("mine", "skein-test-pat-XYZ").unwrap();

        let (found, token) = credential_for("a/one").expect("a stored token covers a/one");
        assert_eq!(token.expose(), "skein-test-pat-XYZ");
        assert_eq!(found.label, "my one repo");
        assert_eq!(
            mint_token("a/one").unwrap().expose(),
            "skein-test-pat-XYZ",
            "the stored token is what a box is given"
        );

        // And a repo it does not cover falls through — to the App, or to a message naming both ways
        // of fixing it rather than only the App.
        assert!(credential_for("b/other").is_none());
        let why = mint_token("b/other").unwrap_err();
        assert!(why.contains("b/other"), "{why}");
        assert!(
            why.contains("Settings → GitHub identities"),
            "the error must say where to add a token: {why}"
        );
    }

    /// **A token is handed out for exactly its ticked repositories, hand-edited file included**
    /// (SKEIN-1599, decision D). What replaced "one repository per token unless shared": a token is
    /// entered once and ticked for as many repositories as the owner chooses, and the ticks are
    /// the rule — at the form, and at the point a token is placed, read from whatever the file says.
    ///
    /// What fails it: `covers` reading anything but the ticks — ignoring them hands the token out
    /// for `a/three`, which is not ticked; `problem()` refusing several ticks again fails the first
    /// `credential_for`; and `set_write_credential` no longer replacing ticks fails the narrowing.
    #[test]
    fn a_token_is_handed_out_for_exactly_its_ticked_repos_hand_edited_file_included() {
        let (_lock, home, _env) = fresh_home();
        set_write_credential("two", "", &["a/one".into(), "a/two".into()])
            .expect("a token ticked for two repositories was refused");
        set_credential_token("two", "skein-test-two").unwrap();
        for slug in ["a/one", "A/Two"] {
            let (c, token) =
                credential_for(slug).unwrap_or_else(|| panic!("not handed out for ticked {slug}"));
            assert_eq!((c.id.as_str(), token.expose()), ("two", "skein-test-two"));
        }
        assert!(
            credential_for("a/three").is_none(),
            "handed out for a repository that is not ticked"
        );
        assert!(can_issue_write_tokens() && any_user_pat().is_some());

        // Ticks change at any time, and the token goes with them.
        set_write_credential("two", "", &["a/two".into()]).unwrap();
        assert!(
            credential_for("a/one").is_none(),
            "an unticked repo kept the token"
        );
        assert!(credential_for("a/two").is_some());

        // A hand edit is held to the same rule: three ticks, a token for each, nothing else.
        let identities = home.join("identities.json");
        std::fs::write(
            &identities,
            r#"{"identities":[{"id":"me","name":"me","credentials":[
                {"id":"wide","label":"","repos":["b/one","b/two","b/three"]}]}]}"#,
        )
        .unwrap();
        set_credential_token("wide", "skein-test-wide").unwrap();
        for slug in ["b/one", "b/two", "b/three"] {
            assert!(
                credential_for(slug).is_some(),
                "hand-edited tick {slug} not honoured"
            );
        }
        assert!(credential_for("b/four").is_none());
        assert!(
            credential_for("a/two").is_none(),
            "the file is what is read"
        );

        // And an entry that ticks nothing, or something that is not a repository, is listed with
        // its problem and never used.
        std::fs::write(
            &identities,
            r#"{"identities":[{"id":"me","name":"me","credentials":[
                {"id":"wide","label":"","repos":[]},
                {"id":"bad","label":"","repos":["../../etc"]}]}]}"#,
        )
        .unwrap();
        set_credential_token("bad", "skein-test-bad").unwrap();
        assert!(credential_for("b/one").is_none() && any_user_pat().is_none());
        assert!(!can_issue_write_tokens());
        let listed = write_credentials();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(|c| c.problem().is_some()));
        assert!(
            set_write_credential("none", "", &[]).is_err(),
            "a write token ticked for nothing was stored as one"
        );
    }

    /// **A token shared on purpose covers every repository on it** (SKEIN-1231), from the one file
    /// — the owner's "Allow sharing, with a warning". The same entry as the test above, marked.
    /// What fails it: `covers` still reading only the first repository, or `problem()` refusing a
    /// marked entry — `credential_for("a/two")` then answers nothing.
    #[test]
    fn a_token_shared_on_purpose_is_used_for_every_repo_it_covers() {
        let (_lock, home, _env) = fresh_home();
        let id = store_repo_token("a/one", "skein-test-shared").unwrap();
        share_credential(&id, "a/two").unwrap();

        for slug in ["a/one", "A/Two"] {
            let (c, token) = credential_for(slug)
                .unwrap_or_else(|| panic!("the shared token does not reach {slug}"));
            assert_eq!(
                (c.id.as_str(), token.expose()),
                ("a-one", "skein-test-shared"),
                "{slug}"
            );
        }
        assert!(can_issue_write_tokens() && any_user_pat().is_some());
        let listed = write_credentials();
        assert_eq!(
            (
                listed.len(),
                listed[0].shared,
                std::fs::read_dir(home.join("github-pats")).unwrap().count()
            ),
            (1, true, 1),
            "a share must be one entry and one token file, marked as shared — not a copy"
        );
        assert!(set_write_credential("x", "", &["../a".into()]).is_err());
    }

    /// **A repo leaving a share takes its name off and nothing else** (SKEIN-1231): the other repos
    /// keep the token, and the file is still there. What fails it: `leave_shares` dropping the whole
    /// entry (or the removal forgetting its token) — `credential_for("a/one")` then answers nothing.
    #[test]
    fn a_repo_leaving_a_share_keeps_the_token_for_the_others() {
        let (_lock, home, _env) = fresh_home();
        let id = store_repo_token("a/one", "skein-test-shared").unwrap();
        share_credential(&id, "a/two").unwrap();
        share_credential(&id, "a/three").unwrap();

        release_shared_coverage("a/two").unwrap();
        assert!(
            credential_for("a/two").is_none(),
            "a/two left and still has the token"
        );
        for slug in ["a/one", "a/three"] {
            let (_, token) = credential_for(slug)
                .unwrap_or_else(|| panic!("{slug} lost the token when a/two left"));
            assert_eq!(token.expose(), "skein-test-shared");
        }
        release_shared_coverage("a/three").unwrap();
        let (c, _) = credential_for("a/one").expect("the last repo on it lost the token");
        assert!(!c.shared, "one repository left is not a share any more");
        assert!(home.join("github-pats").join(&id).exists());

        // And a token a repo holds alone is left alone when it is removed, as it always was.
        release_shared_coverage("a/one").unwrap();
        assert!(
            credential_for("a/one").is_some(),
            "a token held alone was taken on removal"
        );
    }

    /// **"Use a token for this repo alone" leaves the share, and the others keep theirs**
    /// (SKEIN-1231), including when it is the repo the shared token was first stored for — whose own
    /// id the shared entry still has. What fails it: `store_repo_token` writing its entry under the
    /// shared entry's id (dropping the `taken` check) — the shared entry is then replaced, and
    /// `a/two` loses its token.
    #[test]
    fn a_repo_that_stops_sharing_gets_its_own_token_and_the_others_keep_theirs() {
        let (_lock, _home, _env) = fresh_home();
        let shared = store_repo_token("a/one", "skein-test-shared").unwrap();
        share_credential(&shared, "a/two").unwrap();

        let own = store_repo_token("a/one", "skein-test-one-alone").unwrap();
        assert_ne!(
            own, shared,
            "a/one's own token was filed under the shared entry's id"
        );
        let (c, token) = credential_for("a/one").unwrap();
        assert_eq!(
            (c.id.as_str(), token.expose()),
            (own.as_str(), "skein-test-one-alone")
        );
        let (c, token) = credential_for("a/two").expect("a/two lost the shared token");
        assert_eq!(
            (c.id.as_str(), token.expose()),
            (shared.as_str(), "skein-test-shared")
        );
        assert!(!c.shared);

        // Ticking another repository on it later keeps the token for the ones already ticked.
        share_credential(&shared, "a/three").unwrap();
        let (c, _) = credential_for("a/three").expect("a/three was not ticked");
        assert_eq!(c.repos, ["a/two", "a/three"]);
    }

    /// **A share is checked against GitHub first** (SKEIN-1231): only a token GitHub says can push
    /// to the new repository comes back to be shared, and a refusal names the token by the repos
    /// that use it, never by its bytes. The GitHub is a local stub. What fails it: `shareable_token`
    /// returning the token without asking GitHub — the push-false case then answers `Ok`.
    #[test]
    fn a_token_is_shared_only_when_github_says_it_can_push_to_the_new_repo() {
        let (_lock, _home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let id = store_repo_token("a/one", "skein-test-shared").unwrap();

        env.set(
            "SKEIN_GITHUB_API",
            stub_github(200, r#"{"permissions":{"push":false}}"#),
        );
        let why = shareable_token(&id, "a/two")
            .expect_err("a token that cannot push was offered for sharing")
            .why;
        assert!(
            why.contains("the token a/one uses cannot push to a/two")
                && why.contains("Nothing was saved"),
            "{why}"
        );
        assert!(
            !why.contains("skein-test-shared"),
            "the refusal carries the token: {why}"
        );

        env.set(
            "SKEIN_GITHUB_API",
            stub_github(200, r#"{"permissions":{"push":true}}"#),
        );
        let (token, whose) =
            shareable_token(&id, "a/two").expect("a token that can push was refused");
        assert_eq!(
            (token.expose(), whose.as_str()),
            ("skein-test-shared", "the token a/one uses")
        );
        assert!(
            credential_for("a/two").is_none(),
            "the check saved the share by itself"
        );
    }

    /// **A refused share names the place a token is entered, Settings → GitHub identities, and
    /// back to Add** (SKEIN-1782): /next's add dialog reuses a stored token by id and has no field
    /// to paste one into, so "paste a token" would name nothing. Each of the three refusals that
    /// send the person somewhere is read whole. What fails it: any of them saying "Paste a token
    /// for …" again, or naming a Settings page /next does not have.
    #[test]
    fn a_refused_share_names_settings_github_identities_and_add_never_a_paste() {
        let (_lock, _home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let next = "one of your identities a fine-grained token that covers a/two, with Contents \
                    read and write, under Settings → GitHub identities, and press Add again";

        let gone = shareable_token("no-such-token", "a/two")
            .expect_err("a token that is not stored was shared")
            .why;
        assert_eq!(
            gone,
            format!("there is no stored token called \"no-such-token\" any more. Give {next}")
        );

        let id = store_repo_token("a/one", "skein-test-shared").unwrap();
        env.set(
            "SKEIN_GITHUB_API",
            stub_github(200, r#"{"permissions":{"push":false}}"#),
        );
        let turned_down = shareable_token(&id, "a/two")
            .expect_err("a token that cannot push was offered for sharing")
            .why;
        assert_eq!(
            turned_down,
            format!(
                "the token a/one uses cannot push to a/two: it can read a/two but not push to it. \
                 Nothing was saved. Add a/two to that token's repositories on GitHub, or give \
                 {next}"
            )
        );

        std::fs::remove_file(credential_token_path(&id)).unwrap();
        let emptied = shareable_token(&id, "a/two")
            .expect_err("a token with no bytes stored was shared")
            .why;
        assert_eq!(
            emptied,
            format!(
                "the token a/one uses has no token stored any more, so there is nothing to share. \
                 Give {next}"
            )
        );
    }

    /// **The id a repo's own token is stored under is the one the cockpit's `credId` gave it**, so
    /// the entries already on disk are found and replaced rather than landed behind, where
    /// `credential_for`'s first-match-wins would keep the old token in use. Each case is what that
    /// function (`repo.toLowerCase().replace(/[^a-z0-9-]+/g, "-").replace(/^-+|-+$/g, "")
    /// .slice(0, 64)`) returned for that input, run under node before it was deleted.
    #[test]
    fn a_repos_own_token_is_filed_under_the_id_the_card_uses() {
        for (slug, want) in [
            ("acme/thing", "acme-thing"),
            ("Acme/Thing.JS", "acme-thing-js"),
            ("a.-b/c_d", "a--b-c-d"),
            ("-lead/x", "lead-x"),
        ] {
            assert_eq!(repo_credential_id(slug), want, "{slug}");
        }
        assert_eq!(
            repo_credential_id(&format!("{}/x", "a".repeat(80))).len(),
            64
        );
    }

    #[test]
    fn a_credential_without_its_token_cannot_issue_one() {
        // Half-configured is the misleading state: a description with no token would report the
        // fleet as ready, and every box would come up unable to push.
        let (_lock, _home, _env) = fresh_home();
        set_write_credential("half", "", &["a/one".into()]).unwrap();
        assert!(
            !can_issue_write_tokens(),
            "a credential with no token is not a way to issue one"
        );
        set_credential_token("half", "skein-test-t").unwrap();
        assert!(
            can_issue_write_tokens(),
            "a stored token is enough to issue one, with no App at all"
        );
    }

    #[test]
    fn a_credential_id_cannot_write_its_token_outside_the_token_directory() {
        let (_lock, _home, _env) = fresh_home();
        for bad in ["../../evil", "has/slash", "Upper", "-lead", ""] {
            assert!(!valid_credential_id(bad), "{bad:?} was accepted as an id");
            assert!(
                set_credential_token(bad, "skein-test-t").is_err(),
                "{bad:?}"
            );
            assert!(set_write_credential(bad, "", &[]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_credential_cannot_claim_a_repository_that_is_not_one() {
        let (_lock, _home, _env) = fresh_home();
        assert!(set_write_credential("x", "", &["../../etc/shadow".into()]).is_err());
        assert!(set_write_credential("x", "", &["only-one-part".into()]).is_err());
    }

    #[test]
    fn forgetting_a_credential_takes_its_token_with_it() {
        // A token nothing points at is one nobody rotates, and it would still work.
        let (_lock, _home, _env) = fresh_home();
        set_write_credential("gone", "", &["a/one".into()]).unwrap();
        set_credential_token("gone", "skein-test-t").unwrap();
        remove_write_credential("gone").unwrap();
        assert!(write_credentials().is_empty());
        assert!(!credential_has_token("gone"), "the token file outlived it");
        assert!(credential_for("a/one").is_none());
    }

    /// **A credential list skein cannot read is never written over, and there is a lock now.**
    ///
    /// SKEIN-359, and the audit's original citation. `github-pats.json` says which stored token
    /// covers which repository; the tokens themselves sit in `github-pats/` keyed by the ids in it.
    /// The list was read with `read_to_string(..).ok()`, so a file that would not parse read as *no
    /// credentials*, and storing one credential then wrote that single entry over every other one.
    /// What is left behind is worse than an empty list: a live PAT on disk that no entry names, so
    /// nothing will ever use it again and nobody will be told it is there.
    ///
    /// The corruption is not invented: a zero-length file is what a crash between `write_atomic`'s
    /// write and its rename leaves on ext4, and zero bytes are unparseable JSON.
    ///
    /// Asserted on the bytes on disk, because the error is the nice half.
    #[test]
    fn a_credential_list_skein_cannot_read_is_never_written_over() {
        let (_lock, home, _env) = fresh_home();
        set_write_credential("alpha", "one", &["a/one".into()]).unwrap();
        set_write_credential("beta", "two", &["b/two".into()]).unwrap();
        set_credential_token("alpha", "skein-test-alpha").unwrap();
        let path = home.join("identities.json");

        for corrupt in [&b""[..], &b"[{\"id\":\"alpha\""[..]] {
            std::fs::write(&path, corrupt).unwrap();

            let why = set_write_credential("gamma", "three", &["c/three".into()])
                .expect_err("storing a credential over an unreadable list reported success");
            assert!(
                why.contains("cannot read") && why.contains("identities.json"),
                "the refusal has to name the file and say it could not be read: {why}"
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                corrupt,
                "the unreadable credential list was replaced by a store"
            );

            assert!(
                remove_write_credential("beta").is_err(),
                "forgetting one credential is not how the others are forgotten"
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                corrupt,
                "the unreadable credential list was replaced by a removal"
            );
        }

        // And it recovers the moment the file parses again — the entries were never destroyed.
        std::fs::write(
            &path,
            br#"{"identities":[{"id":"me","credentials":[
                {"id":"alpha","label":"one","repos":["a/one"]}]}]}"#,
        )
        .unwrap();
        set_write_credential("gamma", "three", &["c/three".into()]).unwrap();
        let ids: Vec<String> = write_credentials().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, vec!["alpha".to_string(), "gamma".to_string()]);
    }

    /// A GitHub that answers every request the same way, for as long as the test wants it.
    ///
    /// Repeated rather than one-shot on purpose: [`crate::github::get_json`] asks a dead connection
    /// again once, and a stub that served a single answer would make a retry look like a hang.
    fn stub_github(status: u16, body: &'static str) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: \
                         {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    /// **"Your token cannot push here" and "GitHub refused to tell me" are told apart by the HTTP
    /// status**, which is the whole reason this module lost its own curl client.
    ///
    /// The one it had could not see a status at all: it parsed the body and called the answer an
    /// error only when it carried a `message` and neither a `token` nor an `id`. A 403 that carries
    /// an `id` — GitHub's refusals routinely do — therefore came back as SUCCESS, and
    /// [`check_token`] read a body with no `permissions` in it as a token that has lost its push
    /// rights. That answer is acted on: `refresh_tokens` drops a credential a box is using, and the
    /// health report tells its owner their PAT expired, on the strength of a refusal skein never
    /// read.
    ///
    /// Both directions are pinned here, because a status that is read but read wrongly is the same
    /// defect: a 401 saying "Bad credentials" IS a checked answer of no, and must stay `Ok(false)`
    /// rather than becoming a network complaint nobody can act on.
    ///
    /// The concrete change that breaks the first half: dropping `-w "\n%{http_code}"` from
    /// [`crate::github`]'s curl arguments, or deciding 2xx-ness from the body again.
    #[test]
    fn a_refusal_github_puts_a_status_on_is_not_read_as_a_token_without_push() {
        let _g = crate::testutil::env_lock();
        let _hold = crate::github::HoldClear::new();

        let refused = stub_github(
            403,
            r#"{"message":"Must have admin rights to Repository.","id":9}"#,
        );
        std::env::set_var("SKEIN_GITHUB_API", &refused);
        let answered = check_token(&Secret::new("skein-test-write-token"), "acme/thing");
        std::env::remove_var("SKEIN_GITHUB_API");
        let why = answered.expect_err(
            "a 403 was reported as a live token that cannot push — the answer that discards a \
             working credential",
        );
        assert!(
            why.contains("403") && why.contains("Must have admin rights"),
            "a refusal has to arrive as GitHub's own sentence, or nobody can act on it: {why}"
        );

        let expired = stub_github(401, r#"{"message":"Bad credentials"}"#);
        std::env::set_var("SKEIN_GITHUB_API", &expired);
        let answered = check_token(&Secret::new("skein-test-write-token"), "acme/thing");
        std::env::remove_var("SKEIN_GITHUB_API");
        assert_eq!(
            answered,
            Ok(false),
            "an expired credential is a checked answer of no, not a failure to check"
        );

        let allowed = stub_github(200, r#"{"permissions":{"push":true}}"#);
        std::env::set_var("SKEIN_GITHUB_API", &allowed);
        let answered = check_token(&Secret::new("skein-test-write-token"), "acme/thing");
        std::env::remove_var("SKEIN_GITHUB_API");
        assert_eq!(answered, Ok(true), "a token that can push must read as one");
    }

    /// A GitHub that answers `GET /repos/{slug}` per repository, from `answers`, and 404 for any
    /// other path — so a check that asks about one repo when it should ask about three is seen.
    fn stub_github_per_repo(answers: &'static [(&'static str, u16, &'static str)]) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let (status, body) = answers
                    .iter()
                    .find(|(slug, _, _)| path == format!("/repos/{slug}"))
                    .map(|(_, s, b)| (*s, *b))
                    .unwrap_or((404, r#"{"message":"Not Found"}"#));
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: \
                         {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    /// **A token GitHub turns down is never saved, and the one before it keeps working**
    /// (SKEIN-1239, the owner's "refuse to save"). Each way GitHub says no — rejected outright, or
    /// readable but not pushable — is refused in words naming the repository and what GitHub said.
    /// What fails it: `store_repo_token_checked` storing without `check_new_token` — the first
    /// refusal then comes back `Ok` and the old token is gone.
    #[test]
    fn a_token_github_turns_down_is_never_saved_and_the_one_before_keeps_working() {
        let (_lock, _home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        store_repo_token("a/one", "skein-test-before").unwrap();

        for (status, body, says) in [
            (
                401,
                r#"{"message":"Bad credentials"}"#,
                "GitHub rejected it for a/one (401: Bad credentials)",
            ),
            (
                403,
                r#"{"message":"Resource not accessible by personal access token"}"#,
                "GitHub rejected it for a/one (403: Resource not accessible",
            ),
            (
                200,
                r#"{"permissions":{"push":false}}"#,
                "it can read a/one but not push to it",
            ),
        ] {
            env.set("SKEIN_GITHUB_API", stub_github(status, body));
            let why = store_repo_token_checked("a/one", "skein-test-after")
                .expect_err("a token GitHub turned down was saved")
                .why;
            assert!(
                why.starts_with("This token was not saved: ")
                    && why.contains(says)
                    && why.contains("a/one keeps the token it had")
                    && !why.contains("skein-test-after"),
                "{status}: {why}"
            );
            let (_, token) = credential_for("a/one").expect("the token before was taken");
            assert_eq!(token.expose(), "skein-test-before", "{status}");
        }

        env.set(
            "SKEIN_GITHUB_API",
            stub_github(200, r#"{"permissions":{"push":true}}"#),
        );
        assert_eq!(
            store_repo_token_checked("a/one", "skein-test-after"),
            Ok(String::new())
        );
        let (c, token) = credential_for("a/one").unwrap();
        assert_eq!(
            (token.expose(), c.unchecked.as_str()),
            ("skein-test-after", "")
        );
    }

    /// **A shared token is replaced only by one that can push to every repository on it**, and the
    /// refusal names each one that fails (SKEIN-1239). What fails it: `replace_token_checked`
    /// asking about the first repository alone — a/one can push, so the new token is saved and
    /// a/two's and a/three's boxes are left with one that cannot.
    #[test]
    fn a_shared_token_is_replaced_only_by_one_that_pushes_to_every_repo_on_it() {
        let (_lock, _home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let id = store_repo_token("a/one", "skein-test-shared").unwrap();
        share_credential(&id, "a/two").unwrap();
        share_credential(&id, "a/three").unwrap();

        env.set(
            "SKEIN_GITHUB_API",
            stub_github_per_repo(&[
                ("a/one", 200, r#"{"permissions":{"push":true}}"#),
                ("a/two", 200, r#"{"permissions":{"push":false}}"#),
            ]),
        );
        let why = replace_token_checked(&id, "skein-test-new")
            .expect_err("a token two of the three cannot push with replaced theirs")
            .why;
        assert!(
            why.contains("it can read a/two but not push to it")
                && why.contains("GitHub rejected it for a/three (404: Not Found)")
                && why.contains("a/one, a/two and a/three keep the token they share now")
                && why.contains("Contents read and write on a/two and a/three."),
            "{why}"
        );
        for slug in ["a/one", "a/two", "a/three"] {
            assert_eq!(
                credential_for(slug).unwrap().1.expose(),
                "skein-test-shared",
                "{slug}"
            );
        }

        env.set(
            "SKEIN_GITHUB_API",
            stub_github_per_repo(&[
                ("a/one", 200, r#"{"permissions":{"push":true}}"#),
                ("a/two", 200, r#"{"permissions":{"push":true}}"#),
                ("a/three", 200, r#"{"permissions":{"push":true}}"#),
            ]),
        );
        replace_token_checked(&id, "skein-test-new").unwrap();
        for slug in ["a/one", "a/two", "a/three"] {
            assert_eq!(
                credential_for(slug).unwrap().1.expose(),
                "skein-test-new",
                "{slug}"
            );
        }
    }

    /// A GitHub that answers by path, the query left off, from `answers`, and 404 for any other.
    fn stub_github_paths(answers: Vec<(String, u16, &'static str)>) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let url = head.split_whitespace().nth(1).unwrap_or("");
                let path = url.split('?').next().unwrap_or("").to_string();
                let (status, body) = answers
                    .iter()
                    .find(|(p, _, _)| *p == path)
                    .map(|(_, s, b)| (*s, *b))
                    .unwrap_or((404, r#"{"message":"Not Found"}"#));
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: \
                         {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    /// GitHub for `a/one`: the token pushes, and check runs and Actions answer as given.
    fn pushes_and_reads(checks: u16, actions: u16) -> String {
        const DENIED: &str = r#"{"message":"Resource not accessible by personal access token"}"#;
        let body = |status| match status {
            403 => DENIED,
            _ => r#"{"total_count":0}"#,
        };
        stub_github_paths(vec![
            (
                "/repos/a/one".into(),
                200,
                r#"{"permissions":{"push":true},"default_branch":"main"}"#,
            ),
            (
                "/repos/a/one/commits/main/check-runs".into(),
                checks,
                body(checks),
            ),
            ("/repos/a/one/actions/runs".into(), actions, body(actions)),
        ])
    }

    /// **A token that pushes but cannot read check runs or Actions is saved, and says which
    /// permissions to add; the tick clears it once they are added** (SKEIN-1338).
    ///
    /// What would make each assertion fail:
    /// * *it names what is missing* — the save not asking about check runs and Actions
    ///   (`missing_reads` answering nothing), or a 403 on one read reported as both.
    /// * *a GitHub out of reach leaves it alone* — the tick writing `unchecked` onto a token that
    ///   was checked, or clearing `cannot_read` without an answer.
    /// * *the tick clears it* — `recheck_unchecked` asking only about tokens saved unchecked.
    #[test]
    fn a_token_that_cannot_read_checks_is_saved_and_says_what_to_add() {
        let (_lock, _home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();

        env.set("SKEIN_GITHUB_API", pushes_and_reads(403, 200));
        assert_eq!(
            store_repo_token_checked("a/one", "skein-test-no-checks"),
            Ok(String::new())
        );
        let (c, token) = credential_for("a/one").expect("a token that pushes was not saved");
        assert_eq!(token.expose(), "skein-test-no-checks");
        assert_eq!(c.cannot_read, "a/one needs Checks: read");

        let id = c.id.clone();
        env.set("SKEIN_GITHUB_API", pushes_and_reads(403, 403));
        replace_token_checked(&id, "skein-test-no-reads").unwrap();
        assert_eq!(
            credential_for("a/one").unwrap().0.cannot_read,
            "a/one needs Checks: read and Actions: read"
        );

        env.set(
            "SKEIN_GITHUB_API",
            stub_github(503, r#"{"message":"Service Unavailable"}"#),
        );
        assert!(recheck_unchecked().is_empty());
        let c = credential_for("a/one").unwrap().0;
        assert_eq!(
            (c.unchecked.as_str(), c.cannot_read.as_str()),
            ("", "a/one needs Checks: read and Actions: read"),
            "a GitHub out of reach changed what a checked token says"
        );

        env.set("SKEIN_GITHUB_API", pushes_and_reads(200, 200));
        assert!(recheck_unchecked().is_empty());
        assert_eq!(
            credential_for("a/one").unwrap().0.cannot_read,
            "",
            "the permissions were added on GitHub and the card still says they are missing"
        );
    }

    /// **A token saved while GitHub is out of reach is saved, marked, and settled by the tick**
    /// (SKEIN-1239, the owner's "save it and mark it unchecked"). What fails it: a 5xx read as
    /// GitHub turning the token down (`rejected` accepting any status) — the save is then refused;
    /// or `recheck_unchecked` not writing its answer — the mark never clears and a later refusal
    /// never reaches the card.
    #[test]
    fn a_token_saved_while_github_is_out_of_reach_is_marked_and_the_tick_settles_it() {
        let (_lock, _home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let down = stub_github(503, r#"{"message":"Service Unavailable"}"#);

        env.set("SKEIN_GITHUB_API", &down);
        let why = store_repo_token_checked("a/one", "skein-test-unasked")
            .expect("a token GitHub could not be asked about was refused");
        assert!(why.starts_with("a/one: GitHub said 503"), "{why}");
        let (c, token) = credential_for("a/one").expect("it was not saved");
        assert_eq!(
            (token.expose(), c.unchecked.as_str()),
            ("skein-test-unasked", why.as_str())
        );

        assert!(recheck_unchecked().is_empty());
        assert!(
            !credential_for("a/one").unwrap().0.unchecked.is_empty(),
            "still out of reach, and the mark went"
        );

        env.set(
            "SKEIN_GITHUB_API",
            stub_github(401, r#"{"message":"Bad credentials"}"#),
        );
        let said = recheck_unchecked();
        let (c, token) = credential_for("a/one").unwrap();
        assert_eq!(
            (c.unchecked.as_str(), c.turned_down.as_str(), token.expose()),
            (
                "",
                "GitHub rejected it for a/one (401: Bad credentials)",
                "skein-test-unasked"
            ),
            "the tick's answer was not recorded"
        );
        assert_eq!(said.len(), 1, "{said:?}");

        env.set("SKEIN_GITHUB_API", &down);
        store_repo_token_checked("a/one", "skein-test-second").unwrap();
        env.set(
            "SKEIN_GITHUB_API",
            stub_github(200, r#"{"permissions":{"push":true}}"#),
        );
        assert!(recheck_unchecked().is_empty());
        let (c, _) = credential_for("a/one").unwrap();
        assert_eq!(
            (c.unchecked.as_str(), c.turned_down.as_str()),
            ("", ""),
            "a token that checks out keeps a mark"
        );
    }

    /// **An existing repo joins another repo's token from its card only when GitHub says it can
    /// push there, and then pushes with nothing else** (SKEIN-1241). What fails it: `join_share`
    /// without `shareable_token` — the push-false join then succeeds; or leaving the repo's own
    /// entry in place — two entries then cover a/two and its own token file stays.
    #[test]
    fn an_existing_repo_joins_another_repos_token_only_when_github_says_it_can_push_there() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let shared = store_repo_token("a/one", "skein-test-shared").unwrap();
        let own = store_repo_token("a/two", "skein-test-two-alone").unwrap();

        env.set(
            "SKEIN_GITHUB_API",
            stub_github(200, r#"{"permissions":{"push":false}}"#),
        );
        let why = join_share(&shared, "a/two")
            .expect_err("joined a token that cannot push")
            .why;
        assert!(
            why.contains("the token a/one uses cannot push to a/two")
                && why.contains("Nothing was saved"),
            "{why}"
        );
        assert_eq!(
            credential_for("a/two").unwrap().1.expose(),
            "skein-test-two-alone"
        );

        env.set(
            "SKEIN_GITHUB_API",
            stub_github(200, r#"{"permissions":{"push":true}}"#),
        );
        join_share(&shared, "a/two").unwrap();
        let listed = write_credentials();
        assert_eq!(
            listed
                .iter()
                .map(|c| (c.id.as_str(), c.repos.join(","), c.shared))
                .collect::<Vec<_>>(),
            vec![(shared.as_str(), "a/one,a/two".to_string(), true)],
            "a/two must push with the shared token and nothing else"
        );
        assert!(
            !home.join("github-pats").join(&own).exists(),
            "a/two's own token outlived the entry that named it"
        );
        assert_eq!(
            credential_for("a/two").unwrap().1.expose(),
            "skein-test-shared"
        );
        assert!(join_share(&shared, "a/two")
            .unwrap_err()
            .why
            .contains("already uses that token"));
    }

    // ───────────────────────── what else a stored token can push to ─────────────────────────

    /// One answer of [`Github`]: a path (query left off), its status, its body, and any headers.
    type Route = (String, u16, String, String);

    /// A GitHub whose answers a test can change between checks, and which writes down every path it
    /// was asked — so "flagged without probing" is a fact about requests, not about a field. It
    /// serves the REST API and git's push endpoint alike, as `$SKEIN_GITHUB_API` makes it do for
    /// [`crate::github::can_push_by_git`]; any path it was not told about is a 404.
    struct Github {
        url: String,
        routes: std::sync::Arc<std::sync::Mutex<Vec<Route>>>,
        asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Github {
        fn start(routes: Vec<Route>) -> Github {
            use std::io::{Read as _, Write as _};
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let routes = std::sync::Arc::new(std::sync::Mutex::new(routes));
            let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let (r, a) = (routes.clone(), asked.clone());
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let url = head.split_whitespace().nth(1).unwrap_or("");
                    let path = url.split('?').next().unwrap_or("").to_string();
                    a.lock().unwrap().push(url.to_string());
                    let (status, body, extra) = r
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|(p, ..)| *p == path)
                        .map(|(_, s, b, h)| (*s, b.clone(), h.clone()))
                        .unwrap_or((404, r#"{"message":"Not Found"}"#.into(), String::new()));
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{extra}\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                }
            });
            Github {
                url: format!("http://127.0.0.1:{port}"),
                routes,
                asked,
            }
        }

        /// Answer `path` with `status` from now on.
        fn answer(&self, path: &str, status: u16) {
            let mut routes = self.routes.lock().unwrap();
            routes.retain(|(p, ..)| p != path);
            routes.push((path.into(), status, "{}".into(), String::new()));
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    fn route(path: &str, status: u16, body: &str) -> Route {
        (path.into(), status, body.into(), String::new())
    }

    /// `a/one` pushes and reads; `a`'s repositories are `listing`; git's push endpoint answers each
    /// of `pushes` with its status.
    fn github_for_a(listing: &str, pushes: &[(&str, u16)]) -> Github {
        let mut routes = vec![
            route(
                "/repos/a/one",
                200,
                r#"{"permissions":{"push":true},"default_branch":"main"}"#,
            ),
            route("/repos/a/one/commits/main/check-runs", 200, "{}"),
            route("/repos/a/one/actions/runs", 200, "{}"),
            route("/orgs/a/repos", 200, listing),
        ];
        for (slug, status) in pushes {
            routes.push(route(&format!("/{slug}.git/info/refs"), *status, ""));
        }
        Github::start(routes)
    }

    fn pinned(env: &mut crate::testutil::EnvPins, home: &crate::testutil::TempDir, api: &str) {
        let home: &std::path::Path = home.as_ref();
        env.set("SKEIN_FLEET_ROOT", home.join("boxes"));
        env.set("SKEIN_GITHUB_API", api);
    }

    const LISTING: &str = r#"[{"full_name":"a/one"},{"full_name":"a/two"},
        {"full_name":"a/three"},{"full_name":"a/four","archived":true}]"#;

    /// **A classic token is flagged as reaching everything, and nobody is asked to prove it; it is
    /// still saved and still handed to its repo's boxes.**
    ///
    /// What fails it: dropping the `ghp_` prefix from [`reach_beyond`] — the token is then tried
    /// against `a/two`, found there, and stored as `reaches_more = [a/two]` with `reaches_all`
    /// false; dropping the `X-OAuth-Scopes` reading — the second token, which has no prefix, is
    /// likewise tried and listed instead of flagged.
    #[test]
    fn a_classic_token_is_flagged_as_reaching_every_repo_without_being_tried() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let api = github_for_a(LISTING, &[("a/two", 200), ("a/three", 200)]);
        pinned(&mut env, &home, &api.url);

        // Assembled, not written out, so no literal in the source has a live token's shape
        // (tools/secret-check.py); the prefix is the very thing under test.
        let classic = ["gh", "p_skein-test-classic"].concat();
        store_repo_token_checked("a/one", &classic)
            .expect("a classic token is warned about, never refused");
        let (c, token) =
            credential_for("a/one").expect("the classic token is not handed to a/one's boxes");
        assert_eq!(token.expose(), classic);
        assert_eq!((c.reaches_all, c.reaches_more.clone()), (true, vec![]));
        assert!(
            !api.asked()
                .iter()
                .any(|p| p.contains(".git/info/refs") || p.starts_with("/orgs/")),
            "a classic token was tried, when its prefix already says what it reaches: {:?}",
            api.asked()
        );
        assert!(c
            .reach_warning()
            .unwrap()
            .contains("can push to every repository your GitHub account can push to"));

        // No prefix, but GitHub answers with the scopes only a classic token has.
        api.routes.lock().unwrap().iter_mut().for_each(|r| {
            if r.0 == "/orgs/a/repos" {
                r.3 = "X-OAuth-Scopes: repo, workflow\r\n".into();
            }
        });
        store_repo_token_checked("a/one", "skein-test-old-style").unwrap();
        let c = credential_for("a/one").unwrap().0;
        assert_eq!((c.reaches_all, c.reaches_more), (true, vec![]));
        assert!(!api.asked().iter().any(|p| p.contains(".git/info/refs")));
    }

    /// **A token GitHub lets push to a sibling repo is flagged with that sibling, and keeps working;
    /// one it does not let push is not listed, nor is an archived one tried.**
    ///
    /// What fails it: [`crate::github::can_push_by_git`] reading 403 as "can push" — a/three is
    /// then listed; [`reach_beyond`] not asking at all, or `store_repo_token_marked` not writing
    /// what it found — `reaches_more` is empty; the save refusing a token that reaches
    /// more — `store_repo_token_checked` errs and `credential_for` has nothing.
    #[test]
    fn a_token_that_can_push_to_a_sibling_is_flagged_with_it_and_still_works() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let api = github_for_a(
            LISTING,
            &[("a/two", 200), ("a/three", 403), ("a/four", 200)],
        );
        pinned(&mut env, &home, &api.url);

        store_repo_token_checked("a/one", "skein-test-all-repos")
            .expect("a token that reaches more is warned about, never refused");
        let (c, token) = credential_for("a/one").expect("it no longer reaches a/one's boxes");
        assert_eq!(token.expose(), "skein-test-all-repos");
        assert_eq!(
            c.repos,
            vec!["a/one".to_string()],
            "the claim itself changed"
        );
        assert_eq!(
            (c.reaches_all, c.reaches_more.clone()),
            (false, vec!["a/two".to_string()])
        );
        assert_eq!(
            c.reach_warning().as_deref(),
            Some("the boxes of a/one can also push to a/two with the token a/one uses")
        );
        assert!(
            !api.asked().iter().any(|p| p.starts_with("/a/four.git")),
            "an archived repo was tried: {:?}",
            api.asked()
        );
        assert!(api
            .asked()
            .iter()
            .any(|p| p == "/a/two.git/info/refs?service=git-receive-pack"));
    }

    /// **A token that can push to its own repo alone is not flagged — even where the REST API says
    /// the account may push to the others**, which on a public repo it does whatever the token was
    /// granted (the oyster-monorepo report).
    ///
    /// What fails it: probing with `GET /repos/{slug}`'s `permissions.push` (or [`check_token`])
    /// instead of git's push endpoint — every sibling here answers `push: true` there, so all
    /// three would be listed.
    #[test]
    fn a_token_that_cannot_push_to_its_siblings_is_not_flagged_whatever_the_account_may_do() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let api = github_for_a(LISTING, &[("a/two", 403), ("a/three", 401)]);
        for slug in ["a/two", "a/three", "a/four"] {
            api.routes.lock().unwrap().push(route(
                &format!("/repos/{slug}"),
                200,
                r#"{"permissions":{"push":true}}"#,
            ));
        }
        pinned(&mut env, &home, &api.url);

        store_repo_token_checked("a/one", "skein-test-one-repo").unwrap();
        let c = credential_for("a/one").unwrap().0;
        assert_eq!((c.reaches_all, c.reaches_more.clone()), (false, vec![]));
        assert_eq!(c.reach_warning(), None);
        assert!(
            api.asked()
                .iter()
                .any(|p| p.starts_with("/a/two.git/info/refs")),
            "the siblings were never asked, so 'not flagged' proves nothing: {:?}",
            api.asked()
        );
    }

    /// **A shared token is flagged only for repos outside its share, and sharing it with the repo
    /// it was flagged for takes the flag off.**
    ///
    /// What fails it: [`reach_beyond`] trying the repos the entry is stored for (no `claimed`
    /// filter) — a/one and a/two, which it shares, come back as reach when the shared token is
    /// replaced (the tick's own write-time filter hides them there, so the replace is the half that
    /// sees it); `mark_checked` not writing the new token's answer — the old flag stays;
    /// `share_credential` not dropping the repo it now covers from `reaches_more` — a/three stays
    /// flagged after it joins.
    #[test]
    fn a_shared_token_is_flagged_only_for_repos_outside_its_share() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let api = github_for_a(LISTING, &[("a/one", 200), ("a/two", 200), ("a/three", 200)]);
        pinned(&mut env, &home, &api.url);
        let id = store_repo_token("a/one", "skein-test-shared").unwrap();
        share_credential(&id, "a/two").unwrap();

        assert!(recheck_reach()
            .iter()
            .any(|s| s.contains("can also push to a/three")));
        let c = credential_for("a/two").unwrap().0;
        assert_eq!(c.repos, vec!["a/one".to_string(), "a/two".to_string()]);
        assert_eq!(c.reaches_more, vec!["a/three".to_string()]);

        // Replaced by a token that cannot push to a/three: the check made while saving it is
        // written over the old token's flag, and the repos it shares are still not reach.
        api.routes.lock().unwrap().push(route(
            "/repos/a/two",
            200,
            r#"{"permissions":{"push":true}}"#,
        ));
        api.answer("/a/three.git/info/refs", 403);
        replace_token_checked(&id, "skein-test-shared-rotated").unwrap();
        let c = credential_for("a/two").unwrap().0;
        assert_eq!(
            c.reaches_more,
            Vec::<String>::new(),
            "the replaced token's flag outlived it, or a repo it is shared with was reported"
        );

        api.answer("/a/three.git/info/refs", 200);
        recheck_reach();
        assert_eq!(
            credential_for("a/two").unwrap().0.reaches_more,
            vec!["a/three".to_string()]
        );
        share_credential(&id, "a/three").unwrap();
        let c = credential_for("a/three").unwrap().0;
        assert_eq!(
            c.reaches_more,
            Vec::<String>::new(),
            "shared on purpose, still flagged"
        );
    }

    /// **The flag clears when a later check finds nothing — and only then: a check GitHub could not
    /// answer leaves it, and nothing is ever taken from the boxes.**
    ///
    /// What fails it: `recheck_reach` writing only when something was found — the narrowed token
    /// stays flagged; replacing the flag on an incomplete answer — the round where a/two is not
    /// answered drops it.
    #[test]
    fn the_flag_clears_on_a_later_clean_check_and_not_on_an_unanswered_one() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let api = github_for_a(LISTING, &[("a/two", 200), ("a/three", 403)]);
        pinned(&mut env, &home, &api.url);
        store_repo_token_checked("a/one", "skein-test-narrowed-later").unwrap();
        assert_eq!(
            credential_for("a/one").unwrap().0.reaches_more,
            vec!["a/two".to_string()]
        );

        api.answer("/a/two.git/info/refs", 503);
        recheck_reach();
        assert_eq!(
            credential_for("a/one").unwrap().0.reaches_more,
            vec!["a/two".to_string()],
            "a check GitHub did not answer cleared the flag"
        );
        // Unanswered for a/two, and a/three lets it in now: what was found is added, and the one
        // it could not ask about is kept.
        api.answer("/a/three.git/info/refs", 200);
        recheck_reach();
        assert_eq!(
            credential_for("a/one").unwrap().0.reaches_more,
            vec!["a/two".to_string(), "a/three".to_string()],
            "a partial answer replaced the flag rather than adding to it"
        );
        api.answer("/a/three.git/info/refs", 403);

        // Narrowed on GitHub: a/two refuses it now.
        api.answer("/a/two.git/info/refs", 403);
        assert!(recheck_reach().is_empty(), "clearing is not news");
        let (c, token) = credential_for("a/one").unwrap();
        assert_eq!((c.reaches_all, c.reaches_more), (false, vec![]));
        assert_eq!(token.expose(), "skein-test-narrowed-later");
    }

    /// **A token added from an identity's own page is filed under that identity** (SKEIN-1668),
    /// whichever repository it is ticked for, and a token already stored under another identity
    /// is refused there. What fails it: `put_back` ignoring the identity named (the token lands
    /// in the first identity, as one ticked for an unrecorded repository always did), or the
    /// refusal missing (one token then answers for two accounts).
    #[test]
    fn a_new_token_is_filed_under_the_identity_the_owner_names() {
        let (_lock, home, _env) = fresh_home();
        std::fs::write(
            home.join("identities.json"),
            r#"{"identities":[{"id":"me","name":"me"},{"id":"lab","name":"Lab"}]}"#,
        )
        .unwrap();
        let ticks = |list: &[&str]| -> Vec<String> { list.iter().map(|s| s.to_string()).collect() };
        set_write_credential_under(Some("lab"), "lab-pat", "Lab", &ticks(&["x/y"])).unwrap();
        assert_eq!(identity_of_credential("lab-pat").as_deref(), Some("lab"));

        // Its ticks change where it is, named or not.
        set_write_credential_under(Some("lab"), "lab-pat", "Lab", &ticks(&["x/y", "x/z"])).unwrap();
        set_write_credential("lab-pat", "Lab", &ticks(&["x/z"])).unwrap();
        assert_eq!(identity_of_credential("lab-pat").as_deref(), Some("lab"));

        let why = set_write_credential_under(Some("me"), "lab-pat", "Mine", &ticks(&["x/y"]))
            .expect_err("a token of Lab was written from another identity");
        assert!(why.contains("the token lab-pat belongs to Lab"), "{why}");
        let why = set_write_credential_under(Some("gone"), "new-pat", "New", &ticks(&["x/y"]))
            .expect_err("a token was filed under an identity that does not exist");
        assert!(why.contains("no identity"), "{why}");
        let all = write_credentials();
        assert_eq!(all.len(), 1, "a refused write was stored: {all:?}");
        assert_eq!(
            (all[0].label.as_str(), all[0].repos.as_slice()),
            ("Lab", &ticks(&["x/z"])[..])
        );
    }

    /// **A tick added to a stored token is asked about with that token, for the repository that
    /// is new, and refused when GitHub turns it down** (SKEIN-1670). The ticks it had are intact,
    /// since nothing is written; a GitHub that cannot be asked saves the tick marked unchecked, as
    /// a new token is; an untick asks nothing.
    ///
    /// What fails it: the tick saved without asking (the first call is `Ok`); every repository
    /// asked about rather than the new one (a/one is not in the stub, so it would be turned down
    /// too and named); a GitHub out of reach read as a refusal.
    #[test]
    fn a_tick_github_turns_down_is_refused_and_the_ticks_before_it_stay() {
        let (_lock, _home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let id = store_repo_token("a/one", "skein-test-stored").unwrap();
        let both = ["a/one".to_string(), "a/two".to_string()];

        env.set(
            "SKEIN_GITHUB_API",
            stub_github_per_repo(&[(
                "a/two",
                403,
                r#"{"message":"Resource not accessible by personal access token"}"#,
            )]),
        );
        let why = check_new_ticks(&id, &both)
            .expect_err("a tick GitHub turned down was saved")
            .why;
        assert!(
            why.starts_with("a/two was not ticked: GitHub rejected it for a/two (403")
                && why.contains("The token keeps the repositories it was ticked for")
                && !why.contains("a/one"),
            "{why}"
        );
        assert_eq!(credential_for("a/one").unwrap().0.repos, ["a/one"]);
        assert!(credential_for("a/two").is_none());
        // Unticking, and a save that adds nothing, ask GitHub nothing.
        assert_eq!(check_new_ticks(&id, &both[..1]), Ok(Checked::default()));
        assert_eq!(check_new_ticks(&id, &[]), Ok(Checked::default()));

        env.set(
            "SKEIN_GITHUB_API",
            stub_github(503, r#"{"message":"Service Unavailable"}"#),
        );
        let unasked = check_new_ticks(&id, &both).expect("a GitHub out of reach refused the tick");
        assert!(unasked.unchecked.starts_with("a/two: "), "{unasked:?}");
        set_write_credential(&id, "", &both).unwrap();
        mark_ticks_checked(&id, &unasked).unwrap();
        let c = credential_for("a/two").expect("the tick was not saved").0;
        assert_eq!(c.unchecked, unasked.unchecked);

        env.set(
            "SKEIN_GITHUB_API",
            stub_github_per_repo(&[("a/three", 200, r#"{"permissions":{"push":true}}"#)]),
        );
        let three = [both[0].clone(), both[1].clone(), "a/three".to_string()];
        assert_eq!(check_new_ticks(&id, &three), Ok(Checked::default()));
    }
    // ───────────────────── when a token expires, and where it is authorised ─────────────────────

    const EXPIRY: &str = "github-authentication-token-expiration";

    fn stored(id: &str) -> WriteCredential {
        write_credentials()
            .into_iter()
            .find(|c| c.id == id)
            .expect("the credential is stored")
    }

    /// **A token's expiry is kept as GitHub spelled it, under the time skein asked, and only an
    /// answer replaces it** (SKEIN-1669).
    ///
    /// Saved: the date in the reply that said the token can push is filed with it, with no request
    /// of its own. On the tick: `/user` is asked, a date replaces the date, a reply with no date
    /// for an accepted token is "no expiry", and a refusal writes nothing. Replaced: what was known
    /// of the token before goes.
    ///
    /// What fails it: `recheck_expiry` writing on an `Err` (the 401 empties the date); reading a
    /// missing header at save as "no expiry" (`expiry_asked` is set after the replace); the
    /// save making a request for the date (`/user` is in what the stub was asked).
    #[test]
    fn a_tokens_expiry_is_kept_as_github_said_it_and_only_an_answer_replaces_it() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let dated = |path: &str, when: &str| -> Route {
            (
                path.into(),
                200,
                r#"{"permissions":{"push":true},"default_branch":"main"}"#.into(),
                format!("{EXPIRY}: {when}\r\n"),
            )
        };
        let github = Github::start(vec![
            dated("/repos/a/one", "2027-01-05 09:00:00 UTC"),
            route("/repos/a/one/commits/main/check-runs", 200, "{}"),
            route("/repos/a/one/actions/runs", 200, "{}"),
            route("/orgs/a/repos", 200, "[]"),
        ]);
        pinned(&mut env, &home, &github.url);
        let set = |r: Route| {
            let mut routes = github.routes.lock().unwrap();
            routes.retain(|(p, ..)| *p != r.0);
            routes.push(r);
        };

        store_repo_token_checked("a/one", "skein-test-expiring").unwrap();
        let id = repo_credential_id("a/one");
        let saved = stored(&id);
        assert_eq!(saved.expires, "2027-01-05 09:00:00 UTC");
        assert!(
            chrono::DateTime::parse_from_rfc3339(&saved.expiry_asked).is_ok(),
            "{:?}",
            saved.expiry_asked
        );
        assert!(
            !github.asked().iter().any(|p| p.starts_with("/user")),
            "the save asked for the date on its own: {:?}",
            github.asked()
        );

        // The tick. GitHub names another date: that is the reading now.
        set(dated("/user", "2027-02-01 00:00:00 UTC"));
        assert!(recheck_expiry().is_empty());
        assert_eq!(stored(&id).expires, "2027-02-01 00:00:00 UTC");

        // Refused, and out of reach: nothing is written, so the last answer stands.
        for status in [401, 503] {
            set(route("/user", status, r#"{"message":"no"}"#));
            assert!(recheck_expiry().is_empty());
            assert_eq!(stored(&id).expires, "2027-02-01 00:00:00 UTC", "{status}");
        }

        // Accepted, and no date named: a token made never to expire.
        set(route("/user", 200, "{}"));
        assert!(recheck_expiry().is_empty());
        let endless = stored(&id);
        assert_eq!(endless.expires, "");
        assert!(
            !endless.expiry_asked.is_empty(),
            "asked, and GitHub named none"
        );

        // Replaced by a token whose check heard no date: nothing is known of the new one yet.
        set(dated("/user", "2027-03-01 00:00:00 UTC"));
        recheck_expiry();
        assert_eq!(stored(&id).expires, "2027-03-01 00:00:00 UTC");
        set(route(
            "/repos/a/one",
            200,
            r#"{"permissions":{"push":true},"default_branch":"main"}"#,
        ));
        replace_token_checked(&id, "skein-test-its-successor").unwrap();
        let replaced = stored(&id);
        assert_eq!(
            (replaced.expires.as_str(), replaced.expiry_asked.as_str()),
            ("", ""),
            "the date of the token before was kept for the one after"
        );
    }

    /// **The address GitHub gives for single sign-on travels with the refusal, and only when it is
    /// on github.com** (SKEIN-1669): out of a tick and a new token turned down, and onto the entry
    /// of a token turned down on the tick; it goes when the token is replaced.
    ///
    /// What fails it: the header not read on a 403 (`sso_url` is empty in the first two); an
    /// address anywhere else passed on (the third); `mark_checked` leaving the address of the
    /// token before on its successor (the last).
    #[test]
    fn the_sso_address_travels_with_the_refusal_and_only_from_github() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        const SAML: &str = r#"{"message":"Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization."}"#;
        const URL: &str =
            "https://github.com/orgs/acme/sso?authorization_request=skein-test-request";
        let refusing = |path: &str, url: &str| -> Route {
            (
                path.into(),
                403,
                SAML.into(),
                format!("X-GitHub-SSO: required; url={url}\r\n"),
            )
        };
        let id = store_repo_token("a/one", "skein-test-stored").unwrap();
        let github = Github::start(vec![refusing("/repos/acme/api", URL)]);
        pinned(&mut env, &home, &github.url);
        let set = |r: Route| {
            let mut routes = github.routes.lock().unwrap();
            routes.retain(|(p, ..)| *p != r.0);
            routes.push(r);
        };

        let both = ["a/one".to_string(), "acme/api".to_string()];
        let tick = check_new_ticks(&id, &both).expect_err("a refused tick was saved");
        assert!(tick.why.contains("SAML enforcement"), "{}", tick.why);
        assert_eq!(tick.sso_url, URL);
        assert!(!tick.why.contains("authorization_request"), "{}", tick.why);
        let new = check_new_token("skein-test-new", &both[1..], "").expect_err("saved");
        assert_eq!(new.sso_url, URL);

        set(refusing(
            "/repos/acme/api",
            "https://github.com.example.net/orgs/acme/sso?authorization_request=x",
        ));
        let elsewhere = check_new_ticks(&id, &both).expect_err("a refused tick was saved");
        assert!(elsewhere.why.contains("SAML enforcement"));
        assert_eq!(
            elsewhere.sso_url, "",
            "an address off github.com was passed on"
        );

        // A token saved while GitHub could not be asked, then refused for single sign-on on the
        // tick: the address is on its entry, with when it was given.
        set(route(
            "/repos/acme/api",
            503,
            r#"{"message":"Service Unavailable"}"#,
        ));
        store_repo_token_checked("acme/api", "skein-test-unasked").unwrap();
        let api = repo_credential_id("acme/api");
        assert!(!stored(&api).unchecked.is_empty());
        set(refusing("/repos/acme/api", URL));
        recheck_unchecked();
        let refused = stored(&api);
        assert!(
            refused.turned_down.contains("SAML enforcement"),
            "{refused:?}"
        );
        assert_eq!(refused.sso_url, URL);
        assert!(chrono::DateTime::parse_from_rfc3339(&refused.sso_asked).is_ok());

        set(route(
            "/repos/acme/api",
            200,
            r#"{"permissions":{"push":true}}"#,
        ));
        set(route("/orgs/acme/repos", 200, "[]"));
        replace_token_checked(&api, "skein-test-authorised").unwrap();
        let after = stored(&api);
        assert_eq!(
            (
                after.turned_down.as_str(),
                after.sso_url.as_str(),
                after.sso_asked.as_str()
            ),
            ("", "", "")
        );
    }

    /// **A token GitHub turned down for single sign-on is asked about again on the tick, one
    /// request at a time, and its line clears when GitHub accepts it, with no token stored again**
    /// (SKEIN-1688).
    ///
    /// Turned down on the tick that checks a token saved unchecked, it is not asked again on that
    /// tick. A tick later it is asked once, about the repository its refusal names and nothing
    /// else, and a fresh address replaces the stale one. GitHub out of reach writes nothing. Once
    /// GitHub accepts it, the refusal, its address and its count go, and the token file is the one
    /// that was there.
    ///
    /// What fails it: the tick not asking a turned-down token at all (the address never moves to
    /// the second one); asking on the tick that turned it down (`/repos/acme/api` is asked at
    /// once); asking a repository the refusal does not name (the one request is not
    /// `/repos/acme/api` alone); a 503 counted as a refusal (`refused_asks` moves); the
    /// acceptance leaving `turned_down` or `sso_url` behind.
    #[test]
    fn a_token_turned_down_for_single_sign_on_is_asked_again_and_cleared_when_github_accepts_it() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        const SAML: &str = r#"{"message":"Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization."}"#;
        const FIRST: &str =
            "https://github.com/orgs/acme/sso?authorization_request=skein-test-first";
        const FRESH: &str =
            "https://github.com/orgs/acme/sso?authorization_request=skein-test-fresh";
        let refusing = |url: &str| -> Route {
            (
                "/repos/acme/api".into(),
                403,
                SAML.into(),
                format!("X-GitHub-SSO: required; url={url}\r\n"),
            )
        };
        let pushes = r#"{"permissions":{"push":true},"default_branch":"main"}"#;
        let github = Github::start(vec![
            route("/repos/a/one", 200, pushes),
            route("/repos/a/one/commits/main/check-runs", 200, "{}"),
            route("/repos/a/one/actions/runs", 200, "{}"),
            route(
                "/repos/acme/api",
                503,
                r#"{"message":"Service Unavailable"}"#,
            ),
        ]);
        pinned(&mut env, &home, &github.url);
        let set = |r: Route| {
            let mut routes = github.routes.lock().unwrap();
            routes.retain(|(p, ..)| *p != r.0);
            routes.push(r);
        };
        // Saved while GitHub could not be asked about acme/api, for a/one and acme/api both.
        let both = ["a/one".to_string(), "acme/api".to_string()];
        let checked = check_new_token("skein-test-sso-token", &both, "").unwrap();
        assert!(!checked.unchecked.is_empty(), "{checked:?}");
        set_write_credential_under(None, "both", "both", &both).unwrap();
        mark_checked("both", &checked).unwrap();
        set_credential_token("both", "skein-test-sso-token").unwrap();
        let file = credential_token_path("both");
        let written = || std::fs::metadata(&file).unwrap().modified().unwrap();
        let token_written = written();

        // The tick that turns it down.
        set(refusing(FIRST));
        recheck_unchecked();
        let refused = stored("both");
        assert!(
            refused.turned_down.contains("SAML enforcement"),
            "{refused:?}"
        );
        assert_eq!(refused.sso_url, FIRST);
        assert_eq!(refused.refused_asks, 0);
        let asked_since = |before: usize| github.asked()[before..].to_vec();
        let before = github.asked().len();
        assert!(recheck_turned_down().is_empty());
        assert!(
            asked_since(before).is_empty(),
            "asked again on the tick that turned it down: {:?}",
            asked_since(before)
        );

        let a_tick_ago = || {
            update_credentials(|all: &mut Vec<WriteCredential>| {
                for e in all.iter_mut().filter(|e| e.id == "both") {
                    e.refused_asked = (chrono::Utc::now() - chrono::Duration::minutes(20))
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                }
                Ok(())
            })
            .unwrap()
        };

        // A tick later, still refused: one request, a fresh address, counted.
        a_tick_ago();
        set(refusing(FRESH));
        let before = github.asked().len();
        assert!(recheck_turned_down().is_empty());
        assert_eq!(asked_since(before), ["/repos/acme/api"]);
        let again = stored("both");
        assert_eq!(
            (again.sso_url.as_str(), again.refused_asks),
            (FRESH, 1),
            "{again:?}"
        );
        assert_eq!(again.turned_down, refused.turned_down);

        // Out of reach: nothing is written.
        a_tick_ago();
        let backdated = stored("both").refused_asked;
        set(route(
            "/repos/acme/api",
            503,
            r#"{"message":"Service Unavailable"}"#,
        ));
        recheck_turned_down();
        let unasked = stored("both");
        assert_eq!(
            (unasked.refused_asks, unasked.refused_asked.as_str()),
            (1, backdated.as_str())
        );

        // Authorised on GitHub: accepted, and the line clears with no token pasted.
        set(route("/repos/acme/api", 200, pushes));
        let said = recheck_turned_down();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("accepts it again for acme/api"),
            "{said:?}"
        );
        let clear = stored("both");
        assert_eq!(
            (
                clear.turned_down.as_str(),
                clear.sso_url.as_str(),
                clear.sso_asked.as_str(),
                clear.unchecked.as_str(),
                clear.refused_asks,
                clear.refused_asked.as_str(),
            ),
            ("", "", "", "", 0, ""),
            "{clear:?}"
        );
        assert_eq!(written(), token_written, "a token was stored again");
    }

    /// **The wait before asking a refused token again is a tick for the first hour, then doubles
    /// from forty minutes to six hours** (SKEIN-1688), and a token last asked a tick ago is due
    /// on this tick though the tick's own work made it a little less than twenty minutes.
    ///
    /// What fails it: any other schedule in `ask_again_after`; the two minutes allowed for the
    /// tick's work dropped (a token asked nineteen minutes ago is not due).
    #[test]
    fn a_refused_token_is_asked_every_tick_for_an_hour_and_then_less_often() {
        let min = |m: u64| std::time::Duration::from_secs(m * 60);
        let waits: Vec<_> = [0, 1, 2, 3, 4, 5, 6, 7, 40].map(ask_again_after).to_vec();
        assert_eq!(
            waits,
            [20, 20, 20, 40, 80, 160, 320, 360, 360].map(min).to_vec()
        );
        let now = chrono::Utc::now();
        let ago = |asks: u32, m: i64| WriteCredential {
            refused_asks: asks,
            refused_asked: (now - chrono::Duration::minutes(m)).to_rfc3339(),
            ..Default::default()
        };
        assert!(ask_again_due(&ago(0, 19), now));
        assert!(!ask_again_due(&ago(0, 10), now));
        assert!(ask_again_due(&ago(3, 39), now));
        assert!(!ask_again_due(&ago(3, 21), now));
        assert!(!ask_again_due(&ago(9, 300), now));
        assert!(ask_again_due(&ago(9, 360), now));
        assert!(
            ask_again_due(&WriteCredential::default(), now),
            "never asked"
        );
    }
}

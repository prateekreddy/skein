//! The GitHub identities, `identities.json` under the home: who skein acts as on GitHub, each with
//! its committer and its credentials, and the one read and the one write of the file. No secret is
//! in it: each token is in `private/`, keyed by its credential id. What the identities are for, and
//! the lock around a change, are `gitgate`'s.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// What a credential is. Absent, it reads as a fine-grained token (`gitgate::token_kind` tells the kind
/// from the token itself).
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
    /// Its credentials, in the order `gitgate::credential_for` tries them.
    #[serde(default)]
    pub credentials: Vec<WriteCredential>,
}

/// The whole of `identities.json`. The list is always written, so a file without one is not a file
/// skein wrote, and reads as unreadable rather than as no identities.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Identities {
    pub identities: Vec<Identity>,
}

/// One credential of a GitHub identity ([`Identity`]): a token its owner minted by hand, or the
/// GitHub App, and **the repositories it is ticked for** — the ones skein may hand it out for.
///
/// The alternative to the App, for someone who would rather not install one across their account at
/// all, or cannot (a work organisation): a token they created themselves, scoped in GitHub's own UI
/// to the repositories they chose. The token *is* the scope, whatever skein ticks it for: one made
/// for "All repositories", or a classic token, can push wherever GitHub lets it — which is why
/// skein asks (`gitgate::reach_beyond`).
///
/// **Ticks, not one repository per token** (the owner, 2026-12-09, decision D). A token is entered
/// once and ticked for every repository skein may use it for, at any time, so nobody mints a new
/// token per repository. Why the ticks are kept at all:
///
/// * **A token wider than its ticks is never handed out for an unticked repository.** The
///   credential helper offers it only when git asks about a ticked repository, and `gitgate::covers` is
///   the check at the last point before a token is placed in a box, read from the file every time,
///   so a hand-edited file is held to the same rule as the cockpit.
/// * **Every box that holds it can still push wherever GitHub lets it.** The helper runs *inside*
///   the box as the agent's uid, so anything it can read the agent can read: a box of `owner/a`
///   holding a token ticked for `owner/a` and `owner/b` can push to both. The owner accepted that
///   (decision D: "a token wider than its ticked repos is acceptable"); the cockpit says it.
///
/// The ticks are a **claim**, not the enforcement: GitHub enforces what the token can reach. So the
/// claim is checked against GitHub both ways. A tick added by reusing a stored token is saved only
/// once GitHub says the token can push to that repository (`github::can_push_by_git`). What else it can push
/// to is asked when it is saved and on the twenty-minute tick (`gitgate::reach_beyond`, `gitgate::recheck_reach`),
/// kept as [`WriteCredential::reaches_more`] and shown on its cards — warned about, not refused.
///
/// `gitgate::covers`: WriteCredential::covers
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
    /// What it is: the App, a fine-grained token or a classic one (`gitgate::token_kind`).
    #[serde(default)]
    pub kind: CredentialKind,
    /// For reading, and never handed out to push. Either the identity's one read-only token
    /// (`github-read-token`), ticked for nothing and placed in each of its boxes, or a token ticked
    /// for the repositories a box may be let read and not push to, placed only by such a grant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_only: bool,
    /// More than one repository is ticked. Derived, never written.
    #[serde(default, skip_serializing)]
    pub shared: bool,
    /// Saved while GitHub could not be asked whether this token can push (SKEIN-1239), and why not
    /// — the network's words or GitHub's, never the token. Empty once a check has answered: the
    /// next `gitgate::recheck_unchecked` clears it, or moves what GitHub said to `turned_down`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unchecked: String,
    /// What GitHub said when it was asked later, about a token saved `gitgate::unchecked`, and turned it
    /// down, or what it said once it no longer took a token it had taken (`gitgate::recheck_expiry`).
    /// A token GitHub turns down while it is being saved is never saved, so only a later check can
    /// set this; storing a new token clears it, and so does GitHub accepting this one when the tick
    /// asks again (`gitgate::recheck_turned_down`, or `recheck_expiry` for one for reading only).
    ///
    /// `gitgate::unchecked`: WriteCredential::unchecked
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub turned_down: String,
    /// What a token that can push cannot read, and on which repository — "a/one needs Checks: read
    /// and Actions: read" — so its boxes cannot see whether CI passed (SKEIN-1338). Not a reason to
    /// refuse it: pushing works. Empty when it can read both, or when GitHub could not be asked;
    /// the twenty-minute tick asks again while it is set, so adding them on GitHub clears it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cannot_read: String,
    /// GitHub let this token push to these repositories too, though it is not stored for them —
    /// what `gitgate::reach_beyond` found when it was saved or last rechecked. Every box that holds the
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
    /// `gitgate::expiry_asked`. Empty beside a set `expiry_asked` means GitHub answered and named no
    /// date: a token made never to expire. Nothing is worked out and stored from it: how many
    /// days are left is a subtraction the reader does against its own clock (SKEIN-1669).
    ///
    /// `gitgate::expiry_asked`: WriteCredential::expiry_asked
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expires: String,
    /// When skein last had an answer from GitHub about this token's expiry, RFC 3339. Empty until
    /// it has one, and emptied when the token is replaced, since the answer was about the one
    /// before. An ask GitHub refused or did not answer leaves both as they were.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expiry_asked: String,
    /// Where GitHub said this token is authorised for an organisation that enforces single
    /// sign-on, from the refusal that is in `turned_down`: an address on `https://github.com/` and
    /// nothing else (`gitgate::crate::github::is_github_page`). Shown as a link; skein never opens it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sso_url: String,
    /// When GitHub gave `gitgate::sso_url`, RFC 3339: the address carries a request that runs out.
    ///
    /// `gitgate::sso_url`: WriteCredential::sso_url
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sso_asked: String,
    /// How many times running the tick has asked GitHub again about this token since it was
    /// turned down, and been refused each time (`gitgate::recheck_turned_down`). The wait before the next
    /// ask grows with it (`gitgate::ask_again_after`); a new refusal, an acceptance or a replaced token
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

/// `identities.json`, saying which of three things it is: `Ok(None)` for a file nobody has
/// written yet, `Ok(Some(..))` for one that parses, `Err` for one that is there and unreadable,
/// naming the file.
pub fn read(home: &Path) -> Result<Option<Identities>, String> {
    crate::util::read_json_or_why::<Identities>(&super::home::identities(home))
}

/// Read, change and write the identities under their lock, refusing over a file that will not
/// parse. A file nobody has written yet starts as `first()`, so the first write keeps what skein
/// had before the file existed; when that cannot be read either, nothing is written.
pub fn update<R>(
    home: &Path,
    first: impl FnOnce() -> Result<Identities, String>,
    f: impl FnOnce(&mut Identities) -> Result<R, String>,
) -> Result<R, String> {
    super::locks::hold(&super::locks::identities(home), || {
        let mut ids = match read(home) {
            Ok(Some(found)) => found,
            Ok(None) => first()?,
            Err(why) => {
                return Err(super::locks::unreadable_refusal(
                    &super::home::identities(home),
                    &why,
                ))
            }
        };
        let out = f(&mut ids)?;
        write(home, &ids)?;
        Ok(out)
    })
}

/// Write the identities whole, pretty and atomically. Takes no lock: the caller holds the
/// identities lock across its read and this write.
pub fn write(home: &Path, ids: &Identities) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("mkdir {}: {e}", home.display()))?;
    let bytes = serde_json::to_vec_pretty(ids).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&super::home::identities(home), home, &bytes)
}

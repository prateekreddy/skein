//! A box's git write access to one repository: what the owner granted, whether the box should
//! hold a token for it, what is actually placed, and the one status derived from those three.
//!
//! "Granted" is never stored. A request's answer and a grant's date say what was decided, and
//! neither changes when a token fails to arrive, expires or is removed, so [`derive`] says
//! "granted" only for a token that is in the box and unexpired.
//!
//! Observing a token reads its file's metadata and never opens it ([`observe_token`]).
//!
//! [`reconcile`] is the other half: which tokens a box should hold, from the same grants, so a
//! grant is served only while [`derive`] would call it live.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How long GitHub keeps an App installation token valid. A stored token has no lifetime skein
/// knows, so only an App token can be read as expired from its file's age.
pub const APP_TOKEN_LIFE: Duration = Duration::hours(1);

/// One grant, kept in `git-grants.json` as [`StoredGrant`] spells it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredGrant", into = "StoredGrant")]
pub struct Grant {
    pub box_name: String,
    pub repo: String,
    /// The box may read `repo` and is given nothing that can push to it. False is a grant to push,
    /// which reads too.
    pub reads_only: bool,
    pub granted: String,
    /// RFC3339, or empty for "until the box is destroyed".
    ///
    /// Empty rather than a far-future date so the cockpit can say *which* of the two a grant is,
    /// and so a permanent grant is a deliberate-looking record instead of a timestamp in 2099.
    pub expires: String,
    /// Which making of the box it was given to ([`super::declared::made`]). A box made later under
    /// the same name is another box, and this grant is not its.
    pub made: String,
    /// The request it answers, so that a grant whose request has no answer on record yet, since skein
    /// stopped between the two, is known for that request's. Empty for one from before this was kept.
    pub request: String,
}

/// A grant as the file spells it: a grant to push at the top of its entry, and one for reading
/// only under `reads`, with nothing at the top but a `made` no box has.
///
/// **So a skein from before reading only existed finds no grant there at all.** Going back to the
/// previous version is an ordinary thing to do, and that version knows no `reads_only`: it would
/// skip the field, take the entry for a grant to push, and mint a token nobody allowed. Under a key
/// it does not read, the entry names no box and no repository to it, and the box goes without until
/// skein is updated again.
#[derive(Default, Serialize, Deserialize)]
struct StoredGrant {
    #[serde(flatten)]
    push: GrantFields,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reads: Option<GrantFields>,
}

#[derive(Default, Serialize, Deserialize)]
struct GrantFields {
    #[serde(default, rename = "box", skip_serializing_if = "String::is_empty")]
    box_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    repo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    granted: String,
    #[serde(default)]
    expires: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    made: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    request: String,
}

/// The `made` at the top of an entry for reading only. No box is made at a time spelled so.
const READS_ONLY_ENTRY: &str = "reads-only";

impl From<StoredGrant> for Grant {
    fn from(stored: StoredGrant) -> Grant {
        let reads_only = stored.reads.is_some();
        let f = stored.reads.unwrap_or(stored.push);
        Grant {
            box_name: f.box_name,
            repo: f.repo,
            reads_only,
            granted: f.granted,
            expires: f.expires,
            made: f.made,
            request: f.request,
        }
    }
}

impl From<Grant> for StoredGrant {
    fn from(g: Grant) -> StoredGrant {
        let fields = GrantFields {
            box_name: g.box_name,
            repo: g.repo,
            granted: g.granted,
            expires: g.expires,
            made: g.made,
            request: g.request,
        };
        match g.reads_only {
            false => StoredGrant {
                push: fields,
                reads: None,
            },
            true => StoredGrant {
                push: GrantFields {
                    made: READS_ONLY_ENTRY.into(),
                    ..Default::default()
                },
                reads: Some(fields),
            },
        }
    }
}

pub use super::home::{git_grants as grants_path, git_pair_grants as pair_grants_path};

impl Grant {
    /// Is this grant still good at `now`?
    ///
    /// An unparseable expiry counts as **expired**, not as permanent. The alternative fails open:
    /// a corrupted date would silently upgrade a 24-hour grant into a forever one, and nothing
    /// would ever report it.
    pub fn is_live(&self, now: DateTime<Utc>) -> bool {
        if self.expires.trim().is_empty() {
            return true;
        }
        DateTime::parse_from_rfc3339(self.expires.trim())
            .map(|e| e > now)
            .unwrap_or(false)
    }
}

/// Every grant in the file at `path`: empty when there is no file, an error when it cannot be read.
pub fn read_grants(path: &Path) -> Result<Vec<Grant>, String> {
    crate::util::read_json_or_why::<Vec<Grant>>(path).map(Option::unwrap_or_default)
}

/// Change the grants file under its lock. Refuses a file it cannot read rather than replacing it.
pub fn update_grants<R>(
    path: &Path,
    change: impl FnOnce(&mut Vec<Grant>) -> Result<R, String>,
) -> Result<R, String> {
    super::locks::update_json(path, change)
}

/// Whether `grant` was given to the box that has its name now, not to an earlier one.
pub fn is_for_this_box(home: &Path, grant: &Grant) -> bool {
    grant.made == super::declared::made(home, &grant.box_name)
}

/// Remove every grant whose box `gone` answers true for, and answer how many went. A file with
/// none of them is not written, and one that cannot be read is an error and is left as it is.
pub fn remove_grants(path: &Path, gone: impl Fn(&str) -> bool) -> Result<usize, String> {
    if !read_grants(path)?.iter().any(|g| gone(&g.box_name)) {
        return Ok(0);
    }
    update_grants(path, |all| {
        let before = all.len();
        all.retain(|g| !gone(&g.box_name));
        Ok(before - all.len())
    })
}

/// A box's token directory, inside its state directory: the one directory a credential skein
/// hands **to a box** is under (`secret::write_for_box` refuses any other, by this name).
pub fn tokens_dir(box_state: &Path) -> PathBuf {
    box_state.join("git-tokens")
}

/// A repository's token file in a box's token directory.
pub fn token_path(tokens: &Path, slug: &str) -> PathBuf {
    tokens.join(slug.replace('/', "%2F"))
}

/// Where the host says why a box holds no token for a repository: `why/` in the same directory.
pub fn reason_path(tokens: &Path, slug: &str) -> PathBuf {
    tokens.join("why").join(slug.replace('/', "%2F"))
}

/// The token a grant for reading only puts in a box: `read/<owner>%2F<name>`, beside the App's read
/// tokens, which are named for an owner alone and so never hold a `%2F`.
pub fn read_token_path(tokens: &Path, slug: &str) -> PathBuf {
    token_path(&tokens.join("read"), slug)
}

/// [`reason_path`] for a repository the box may only read: `why/read/<owner>%2F<name>`.
pub fn read_reason_path(tokens: &Path, slug: &str) -> PathBuf {
    token_path(&tokens.join("why").join("read"), slug)
}

/// Where the host says that a box gets no GitHub token because its own repository has no GitHub
/// identity: one line, for the box's credential helper to print. No repository's token file has
/// this name, since each holds a `%2F`.
pub fn no_identity_path(tokens: &Path) -> PathBuf {
    tokens.join("identity")
}

/// What the owner decided.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Declared {
    /// The grants file exists and skein cannot read it, so it does not know.
    Unreadable,
    /// No grant on record: it was withdrawn, or never made.
    Absent,
    Granted {
        live: bool,
    },
}

/// What is in the box's token file, from its metadata alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Token {
    Missing,
    /// Something is there, but not a private, non-empty file of skein's.
    NotAsPlaced,
    /// `expires` is `None` for a token whose lifetime skein does not know.
    Placed {
        expires: Option<DateTime<Utc>>,
    },
}

/// What skein found.
#[derive(Debug, Clone, PartialEq)]
pub struct Observed {
    pub token: Token,
    /// The refresher's reason, or the setup check's, for there being no token to place.
    pub why_none: Option<String>,
    /// GitHub turned down the stored token this repository would be given.
    pub turned_down: bool,
}

/// One box's access to one repository.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub declared: Declared,
    /// The grant is for reading only ([`Grant::reads_only`]).
    pub reads_only: bool,
    /// Whether this box takes per-repository tokens at all. One still running on the fleet-wide
    /// credential it was started with, before that scope was removed (SKEIN-1643), does not, so a
    /// grant it holds has no effect until it restarts.
    pub wanted: bool,
    /// The id of this box's repo when that repo is archived. skein keeps no token in such a box
    /// and places none (SKEIN-1667), so a grant it holds is not served until the repo is
    /// unarchived.
    pub archived: Option<String>,
    pub observed: Observed,
}

/// What people are shown for a [`Record`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shown {
    /// A stable word for code and tests.
    pub status: &'static str,
    /// The short word on the row.
    pub label: &'static str,
    /// What is wrong and what to do next. Empty when nothing is.
    pub says: String,
    /// There is a grant in force to take back.
    pub can_revoke: bool,
    /// The grant is for reading only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reads_only: bool,
}

/// Read a token file's metadata. **Never opens it.**
///
/// A link, a directory, an empty file, one another user owns or one others can read is not what
/// `secret::write` leaves, so it does not count as placed.
pub fn observe_token(path: &Path, lifetime: Option<Duration>) -> Token {
    use std::os::unix::fs::MetadataExt;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Token::Missing,
        Err(_) => return Token::NotAsPlaced,
    };
    // SAFETY: `geteuid` takes nothing, touches no memory and cannot fail.
    let me = unsafe { libc::geteuid() };
    if !meta.is_file() || meta.len() == 0 || meta.uid() != me || meta.mode() & 0o077 != 0 {
        return Token::NotAsPlaced;
    }
    let expires = match lifetime {
        None => None,
        Some(life) => match meta.modified() {
            Ok(at) => Some(DateTime::<Utc>::from(at) + life),
            Err(_) => return Token::NotAsPlaced,
        },
    };
    Token::Placed { expires }
}

/// The one status for a box's access to `repo`.
pub fn derive(repo: &str, record: &Record, now: DateTime<Utc>) -> Shown {
    let shown = |status, label, says: String, can_revoke| Shown {
        status,
        label,
        says,
        can_revoke,
        reads_only: record.reads_only,
    };
    // A token can outlast its grant by up to one refresh, and the owner should know it has.
    let leftover = match record.observed.token {
        Token::Missing => "",
        _ => " Its token is removed at the next refresh, within 20 minutes.",
    };
    match record.declared {
        Declared::Unreadable => {
            return shown(
                "unknown",
                "unknown",
                "skein cannot read its list of grants, so it cannot say whether this box has \
                 access. Fix or move git-grants.json in skein's home folder."
                    .into(),
                false,
            )
        }
        Declared::Absent => {
            return shown(
                "withdrawn",
                "withdrawn",
                format!(
                    "This access was withdrawn. The box can ask again if it still needs \
                     {repo}.{leftover}"
                ),
                false,
            )
        }
        Declared::Granted { live: false } => {
            return shown(
                "expired",
                "expired",
                format!(
                    "This access has expired. The box can ask again if it still needs \
                     {repo}.{leftover}"
                ),
                false,
            )
        }
        Declared::Granted { live: true } => {}
    }
    // Before every reading of the token: nothing below comes true while the repo is archived, so
    // "skein places it within 20 minutes" would be a promise skein does not keep (SKEIN-1684).
    if let Some(id) = &record.archived {
        return shown(
            "repo_archived",
            "not in use",
            format!(
                "This box's repo, {id}, is archived, so skein keeps no GitHub token in the box \
                 and this grant is not used. Unarchive {id} and start the box to use it.{leftover}"
            ),
            true,
        );
    }
    if !record.wanted {
        return shown(
            "not_in_use",
            "not in use",
            "This box is still running with the fleet-wide GitHub access it was started with, \
             so this grant has no effect. Restart the box to use it."
                .into(),
            true,
        );
    }
    // A reason for a grant for reading only carries its own step, because the step differs: a token
    // for reading to add, or another token of the box's to narrow.
    let store_step = format!(
        "Tick {repo} on a token of the identity that acts for it, or add one, under Settings → \
         GitHub identities"
    );
    if record.observed.turned_down {
        return shown(
            "token_refused",
            "token refused",
            format!("GitHub turned down the stored token for {repo}. {store_step}."),
            true,
        );
    }
    let token_live = match record.observed.token {
        Token::Placed { expires } => expires.is_none_or(|at| at > now),
        _ => false,
    };
    if token_live {
        let label = match record.reads_only {
            true => "read only",
            false => "granted",
        };
        return shown("granted", label, String::new(), true);
    }
    if let Some(why) = &record.observed.why_none {
        return shown(
            "no_token",
            "no token",
            match record.reads_only {
                true => format!(
                    "Granted for reading only, but this box has no token to read {repo} with: \
                     {why}"
                ),
                false => {
                    format!("Granted, but no token can be made for {repo}: {why}. {store_step}.")
                }
            },
            true,
        );
    }
    match record.observed.token {
        Token::Placed { .. } => shown(
            "token_expired",
            "token expired",
            format!(
                "The token in this box has expired, so it cannot {} {repo}. skein replaces \
                 it within 20 minutes. If this stays, check Settings → GitHub identities.",
                match record.reads_only {
                    true => "read",
                    false => "push to",
                }
            ),
            true,
        ),
        Token::NotAsPlaced => shown(
            "token_damaged",
            "token problem",
            format!(
                "The token file for {repo} in this box is not the one skein placed. skein \
                 replaces it within 20 minutes. If this stays, restart the box."
            ),
            true,
        ),
        Token::Missing => shown(
            "waiting",
            "waiting for token",
            format!(
                "Granted, but the token for {repo} is not in the box yet. skein places it within \
                 20 minutes. If this stays, check Settings → GitHub identities."
            ),
            true,
        ),
    }
}

/// What one box should hold, from what was decided about it: the half of a [`Record`] that does
/// not depend on what is in the box, for every repository at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wanted<'a> {
    /// skein keeps no token in this box at all: its repo is archived (SKEIN-1667), it still runs
    /// on the fleet-wide credential it was started with (SKEIN-1643), or its repo lives only on
    /// this machine and was given no identity (SKEIN-1660).
    pub holds_none: bool,
    /// The box's own repository as `owner/name`, empty when it has none on GitHub. Held without a
    /// grant.
    pub own: &'a str,
    /// The box's identity serves it for reading only, so no grant to push it holds is served. A
    /// grant for reading only is.
    pub reads_only: bool,
}

/// Repositories by what a box holds a token for: `push` to push to, and `read` to read and not
/// push to. No repository is in both of what [`reconcile`] says to hold.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Tokens {
    pub push: Vec<String>,
    pub read: Vec<String>,
}

/// What [`reconcile`] says to do about one box's tokens, those for single repositories.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// Take every token out of the box, reads and reasons included.
    WithdrawAll,
    /// Hold a token for each repository in `hold`, and take out the one for each in `remove`.
    Hold { hold: Tokens, remove: Tokens },
}

/// **The access noun's reconcile**: which repositories a box should hold a token for, to push or
/// to read only, and which of the tokens it has (`placed`, by repository) go. **A grant for
/// reading only never puts its repository among those to push to**, and a repository the box may
/// push to is not among those to read, since that token reads too. `grants` is every grant on record for
/// the box, expired ones included, so whether a grant is served is decided here, from its expiry
/// at `now`, and never from its row being there. The token refresher
/// (`gitgate::refresh_tokens`) carries the plan out, so what [`derive`] reads and what is placed
/// are moved by the same answer.
pub fn reconcile(wanted: &Wanted, grants: &[Grant], placed: &Tokens, now: DateTime<Utc>) -> Plan {
    if wanted.holds_none {
        return Plan::WithdrawAll;
    }
    let among = |all: &[String], slug: &str| {
        all.iter()
            .any(|h| !h.is_empty() && h.eq_ignore_ascii_case(slug))
    };
    let mut hold = Tokens::default();
    if !wanted.own.is_empty() {
        hold.push.push(wanted.own.to_string());
    }
    let live = || grants.iter().filter(|g| g.is_live(now));
    for g in live().filter(|g| !g.reads_only && !wanted.reads_only) {
        if !among(&hold.push, &g.repo) {
            hold.push.push(g.repo.clone());
        }
    }
    for g in live().filter(|g| g.reads_only) {
        if !among(&hold.push, &g.repo) && !among(&hold.read, &g.repo) {
            hold.read.push(g.repo.clone());
        }
    }
    let unheld = |placed: &[String], held: &[String]| -> Vec<String> {
        placed.iter().filter(|p| !among(held, p)).cloned().collect()
    };
    let remove = Tokens {
        push: unheld(&placed.push, &hold.push),
        read: unheld(&placed.read, &hold.read),
    };
    Plan::Hold { hold, remove }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-23T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn record(declared: Declared, wanted: bool, token: Token) -> Record {
        Record {
            declared,
            reads_only: false,
            wanted,
            archived: None,
            observed: Observed {
                token,
                why_none: None,
                turned_down: false,
            },
        }
    }

    const LIVE: Declared = Declared::Granted { live: true };

    fn status(r: &Record) -> &'static str {
        derive("acme/thing", r, now()).status
    }

    #[test]
    fn granted_needs_a_token_that_is_placed_and_unexpired() {
        // Fails if `derive` answers "granted" from the grant alone.
        assert_eq!(status(&record(LIVE, true, Token::Missing)), "waiting");
        // Fails if the expiry comparison is dropped or inverted.
        let past = Token::Placed {
            expires: Some(now() - Duration::minutes(1)),
        };
        assert_eq!(status(&record(LIVE, true, past)), "token_expired");
        // Fails if an unexpired token stops counting.
        let future = Token::Placed {
            expires: Some(now() + Duration::minutes(1)),
        };
        assert_eq!(status(&record(LIVE, true, future)), "granted");
        // Fails if a token of unknown lifetime (a stored PAT) is read as expired.
        let stored = Token::Placed { expires: None };
        assert_eq!(status(&record(LIVE, true, stored)), "granted");
        // Fails if a damaged file counts as placed.
        assert_eq!(
            status(&record(LIVE, true, Token::NotAsPlaced)),
            "token_damaged"
        );
    }

    #[test]
    fn a_placed_token_does_not_outrank_what_the_owner_decided() {
        let placed = Token::Placed { expires: None };
        // Fails if the token is checked before a withdrawn grant.
        let gone = derive("acme/thing", &record(Declared::Absent, true, placed), now());
        assert_eq!(gone.status, "withdrawn");
        assert!(gone.says.contains("next refresh"), "{}", gone.says);
        assert!(!gone.can_revoke);
        // Fails if the token is checked before an expired grant.
        let over = Declared::Granted { live: false };
        assert_eq!(status(&record(over, true, placed)), "expired");
        // Fails if an unreadable grants file reads as withdrawn, which it may not be.
        assert_eq!(
            status(&record(Declared::Unreadable, true, placed)),
            "unknown"
        );
        // Fails if a box on the fleet-wide credential is told its grant is working.
        assert_eq!(status(&record(LIVE, false, placed)), "not_in_use");
    }

    /// A live grant held by a box of an archived repo says the repo is archived and what undoes
    /// that, whatever the token file looks like, and never that a token is on its way (SKEIN-1684).
    #[test]
    fn a_grant_in_an_archived_repos_box_says_the_repo_is_archived() {
        let archived = |declared, wanted, token| Record {
            archived: Some("web".into()),
            ..record(declared, wanted, token)
        };
        // Fails if `derive` does not read `archived`: this is "waiting", with its 20 minutes.
        let shown = derive("acme/thing", &archived(LIVE, true, Token::Missing), now());
        assert_eq!(shown.status, "repo_archived");
        assert_eq!(shown.label, "not in use");
        assert_eq!(
            shown.says,
            "This box's repo, web, is archived, so skein keeps no GitHub token in the box and \
             this grant is not used. Unarchive web and start the box to use it."
        );
        // The grant is still on record, so it can still be taken back.
        assert!(shown.can_revoke);
        // Fails if a token not yet taken out reads as working, or its removal is not said.
        let placed = Token::Placed { expires: None };
        let shown = derive("acme/thing", &archived(LIVE, true, placed), now());
        assert_eq!(shown.status, "repo_archived");
        assert!(shown.says.ends_with("within 20 minutes."), "{}", shown.says);
        // Fails if the archive is asked after the reason for no token, or after `wanted`.
        let mut r = archived(LIVE, false, Token::Missing);
        r.observed.why_none = Some("the App is not installed".into());
        r.observed.turned_down = true;
        assert_eq!(status(&r), "repo_archived");
        // Fails if the archive outranks what the owner decided about the grant itself.
        assert_eq!(
            status(&archived(Declared::Absent, true, Token::Missing)),
            "withdrawn"
        );
        let over = Declared::Granted { live: false };
        assert_eq!(status(&archived(over, true, Token::Missing)), "expired");
    }

    #[test]
    fn a_token_github_turned_down_is_not_granted_and_a_reason_is_said() {
        let placed = Token::Placed { expires: None };
        let mut r = record(LIVE, true, placed);
        r.observed.turned_down = true;
        // Fails if `turned_down` is ignored.
        assert_eq!(status(&r), "token_refused");
        let mut r = record(LIVE, true, Token::Missing);
        r.observed.why_none = Some("the App is not installed".into());
        // Fails if the refresher's reason is dropped.
        let shown = derive("acme/thing", &r, now());
        assert_eq!(shown.status, "no_token");
        assert!(
            shown.says.contains("the App is not installed"),
            "{}",
            shown.says
        );
    }

    #[test]
    fn observing_reads_metadata_and_refuses_what_skein_did_not_place() {
        let dir = crate::testutil::tempdir();
        let dir: &Path = dir.as_ref();
        let path = dir.join("token");
        // Fails if a missing file is anything but missing.
        assert_eq!(observe_token(&path, None), Token::Missing);

        std::fs::write(&path, "fixture-value").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        // Fails if a private, non-empty file of ours is refused.
        assert_eq!(observe_token(&path, None), Token::Placed { expires: None });
        // Fails if the expiry is not the file's age plus the lifetime.
        let Token::Placed { expires: Some(at) } = observe_token(&path, Some(APP_TOKEN_LIFE)) else {
            panic!("a placed token with a lifetime has an expiry");
        };
        assert!(at > Utc::now() + Duration::minutes(59), "{at}");

        // Even unreadable it still counts, because only metadata is consulted. Fails if observing
        // ever opens the file. Root ignores the mode, so this proves nothing there.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(observe_token(&path, None), Token::Placed { expires: None });

        // Fails if the group/other mode check goes.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(observe_token(&path, None), Token::NotAsPlaced);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        // Fails if a link is followed.
        let link = dir.join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(observe_token(&link, None), Token::NotAsPlaced);

        // Fails if an empty file counts.
        let empty = dir.join("empty");
        std::fs::write(&empty, "").unwrap();
        std::fs::set_permissions(&empty, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(observe_token(&empty, None), Token::NotAsPlaced);
    }

    fn grant(repo: &str, expires: &str) -> Grant {
        Grant {
            box_name: "web".into(),
            repo: repo.into(),
            granted: "2026-11-20T12:00:00Z".into(),
            expires: expires.into(),
            ..Default::default()
        }
    }

    fn to_push(repos: &[&str]) -> Tokens {
        Tokens {
            push: repos.iter().map(|r| r.to_string()).collect(),
            read: Vec::new(),
        }
    }

    fn wanted(own: &str) -> Wanted<'_> {
        Wanted {
            holds_none: false,
            own,
            reads_only: false,
        }
    }

    /// **A grant whose row is still on record but whose expiry has passed is not served, and the
    /// box is never shown `granted` for it.** The row stays in `git-grants.json` after it runs out
    /// (the cockpit lists it as "had access until"), so a reconcile that read the row being there
    /// would keep the token placed, and [`derive`] would read that token as live access.
    ///
    /// What would make it fail: [`reconcile`] serving a grant without asking `is_live`, so the
    /// expired and the unreadable-date repositories are held and not removed; or [`derive`]
    /// reading the token left in the box without the grant's expiry, so their rows come out
    /// `granted` below.
    #[test]
    fn a_grant_whose_row_outlived_its_expiry_is_withdrawn_and_never_shown_granted() {
        let grants = [
            grant("acme/live", "2026-11-24T12:00:00Z"),
            grant("acme/forever", ""),
            grant("acme/ran-out", "2026-11-22T12:00:00Z"),
            grant("acme/garbled", "next tuesday"),
        ];
        // Every grant's token is in the box from before, and one nobody granted.
        let placed = to_push(&[
            "acme/web",
            "acme/live",
            "acme/forever",
            "acme/ran-out",
            "acme/garbled",
            "acme/stray",
        ]);
        let Plan::Hold { hold, remove } = reconcile(&wanted("acme/web"), &grants, &placed, now())
        else {
            panic!("a scoped box with an identity holds tokens");
        };
        assert_eq!(hold, to_push(&["acme/web", "acme/live", "acme/forever"]));
        assert_eq!(
            remove,
            to_push(&["acme/ran-out", "acme/garbled", "acme/stray"])
        );

        // What is left in the box once the plan is carried out, read back through the noun's own
        // derive: `granted` exactly where the grant is live now.
        for g in &grants {
            let left = placed.push.contains(&g.repo) && !remove.push.contains(&g.repo);
            let record = Record {
                declared: Declared::Granted {
                    live: g.is_live(now()),
                },
                reads_only: false,
                wanted: true,
                archived: None,
                observed: Observed {
                    token: match left {
                        true => Token::Placed { expires: None },
                        false => Token::Missing,
                    },
                    why_none: None,
                    turned_down: false,
                },
            };
            let shown = derive(&g.repo, &record, now());
            assert_eq!(
                shown.status == "granted",
                g.is_live(now()),
                "{}: {shown:?}",
                g.repo
            );
            assert_eq!(left, g.is_live(now()), "{}", g.repo);
        }
    }

    /// A box skein keeps no token in is emptied whatever it was granted, and one whose identity
    /// reads only holds its own repository and nothing granted.
    ///
    /// What would make it fail: `holds_none` not checked first, or `reads_only` not filtering
    /// grants, either of which leaves a live grant's token in the box.
    #[test]
    fn a_box_that_may_hold_nothing_is_emptied_and_a_read_only_one_keeps_only_its_own() {
        let grants = [grant("acme/live", "")];
        let placed = to_push(&["acme/web", "acme/live"]);
        let none = Wanted {
            holds_none: true,
            ..wanted("acme/web")
        };
        assert_eq!(reconcile(&none, &grants, &placed, now()), Plan::WithdrawAll);
        let reads = Wanted {
            reads_only: true,
            ..wanted("acme/web")
        };
        assert_eq!(
            reconcile(&reads, &grants, &placed, now()),
            Plan::Hold {
                hold: to_push(&["acme/web"]),
                remove: to_push(&["acme/live"]),
            }
        );
        // A grant for the box's own repository, in another case, is held once, as its own.
        assert_eq!(
            reconcile(
                &wanted("Acme/Web"),
                &[grant("acme/web", "")],
                &to_push(&["acme/web"]),
                now()
            ),
            Plan::Hold {
                hold: to_push(&["Acme/Web"]),
                remove: Tokens::default(),
            }
        );
    }

    fn reading(repo: &str, expires: &str) -> Grant {
        Grant {
            reads_only: true,
            ..grant(repo, expires)
        }
    }

    /// **A grant for reading only never has its repository held to push to**, and it runs out as
    /// any grant does. One to push outranks it, whichever was recorded first, and a box whose
    /// identity only reads is still served it.
    ///
    /// What would make it fail: [`reconcile`] not reading `reads_only` (the repository is among
    /// those to push to), not asking `is_live` of it, or holding one repository in both lists.
    #[test]
    fn a_grant_for_reading_only_is_never_held_to_push() {
        let grants = [
            reading("acme/lib", ""),
            reading("acme/ran-out", "2026-11-22T12:00:00Z"),
            reading("acme/both", ""),
            grant("Acme/Both", ""),
        ];
        // Tokens to push from grants that were in full before.
        let placed = Tokens {
            push: vec!["acme/web".into(), "acme/lib".into(), "acme/ran-out".into()],
            read: vec!["acme/lib".into(), "acme/ran-out".into(), "acme/both".into()],
        };
        assert_eq!(
            reconcile(&wanted("acme/web"), &grants, &placed, now()),
            Plan::Hold {
                hold: Tokens {
                    push: vec!["acme/web".into(), "Acme/Both".into()],
                    read: vec!["acme/lib".into()],
                },
                remove: Tokens {
                    push: vec!["acme/lib".into(), "acme/ran-out".into()],
                    read: vec!["acme/ran-out".into(), "acme/both".into()],
                },
            }
        );
        let reads = Wanted {
            reads_only: true,
            ..wanted("")
        };
        let Plan::Hold { hold, .. } = reconcile(&reads, &grants, &Tokens::default(), now()) else {
            panic!("a box whose identity only reads holds what it was given to read");
        };
        assert!(hold.push.is_empty(), "{hold:?}");
        assert_eq!(hold.read, ["acme/lib", "acme/both"]);
    }

    /// The grant as skein had it before reading only existed: the fields it read, and how.
    #[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
    struct GrantBefore {
        #[serde(default, rename = "box")]
        box_name: String,
        #[serde(default)]
        repo: String,
        #[serde(default)]
        granted: String,
        #[serde(default)]
        expires: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        made: String,
    }

    /// **The version before this one, put back, finds no grant where one was for reading only**, so
    /// it mints nothing for it; a grant to push it reads as it always did. What it leaves when it
    /// writes the file again is no grant to this version either.
    ///
    /// What would make it fail: `reads_only` stored as a field beside the others, which that
    /// version skips: it then reads a grant to push to `acme/lib`.
    #[test]
    fn the_version_before_reads_no_grant_where_one_is_for_reading_only() {
        let dir = crate::testutil::tempdir();
        let home: &Path = dir.as_ref();
        let path = home.join("git-grants.json");
        let push = Grant {
            made: "2026-11-01T00:00:00Z".into(),
            ..grant("acme/api", "")
        };
        let read = Grant {
            made: "2026-11-01T00:00:00Z".into(),
            ..reading("acme/lib", "")
        };
        update_grants(&path, |all| {
            all.extend([push.clone(), read.clone()]);
            Ok(())
        })
        .unwrap();
        assert_eq!(read_grants(&path).unwrap(), [push.clone(), read]);

        let before: Vec<GrantBefore> =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let served: Vec<&str> = before
            .iter()
            .filter(|g| g.box_name == "web")
            .map(|g| g.repo.as_str())
            .collect();
        assert_eq!(served, ["acme/api"]);
        assert!(
            before.iter().all(|g| g.repo != "acme/lib"),
            "the version before reads a grant to push: {before:?}"
        );
        // Nor is it one for a box of no name: that version keeps only grants whose `made` is the
        // box's, and a box never made has an empty one.
        assert!(before
            .iter()
            .filter(|g| g.box_name.is_empty())
            .all(|g| g.made != super::super::declared::made(home, "")));

        std::fs::write(&path, serde_json::to_vec(&before).unwrap()).unwrap();
        let after = read_grants(&path).unwrap();
        assert!(after.iter().all(|g| g.repo != "acme/lib"), "{after:?}");
        assert!(after.contains(&push));
    }

    /// A read-only grant's row says so, and none of its sentences speaks of pushing.
    #[test]
    fn a_grant_for_reading_only_is_shown_as_one() {
        let reads = |token| Record {
            reads_only: true,
            ..record(LIVE, true, token)
        };
        let shown = derive("acme/lib", &reads(Token::Placed { expires: None }), now());
        assert_eq!((shown.status, shown.label), ("granted", "read only"));
        assert!(shown.reads_only && shown.can_revoke);
        let past = Token::Placed {
            expires: Some(now() - Duration::minutes(1)),
        };
        let shown = derive("acme/lib", &reads(past), now());
        assert!(
            shown.says.contains("cannot read acme/lib"),
            "{}",
            shown.says
        );
        let mut none = reads(Token::Missing);
        none.observed.why_none = Some("no token of Personal can read it.".into());
        let shown = derive("acme/lib", &none, now());
        assert_eq!(
            shown.says,
            "Granted for reading only, but this box has no token to read acme/lib with: no token \
             of Personal can read it."
        );
    }
}

//! What a box asks for and what it is given — a `Request`, a `Grant`, the access a box has to
//! a repository — and the names a request may carry, down to the repository slug a remote
//! spells.

use super::*;

/// How long an approved cross-repo grant lasts when its approver does not say "keep it".
///
/// Deliberately unlike [`crate::substrate`]'s `remember`, which is permanent. A package that a fleet
/// approved once should survive a rebuild; **write access to someone else's repository should not**.
/// The usual reason to grant it is a single change in a sibling repo, and an approval that outlives
/// that reason is one nobody remembers giving.
pub const DEFAULT_GRANT_HOURS: i64 = 24;

/// What a box may do with a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Its own repo: push freely.
    Write,
    /// A repo it holds a live cockpit grant for.
    Granted,
    /// Anything else: the read token serves, and this box is given nothing to push with.
    Read,
}

/// One box's ask for write access to a repository that is not its own.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: String,
    /// The box that asked. `box` is a Rust keyword, so the field is renamed rather than the JSON.
    #[serde(default, rename = "box")]
    pub box_name: String,
    /// `owner/name`, as [`slug_from_url`] normalises it.
    #[serde(default)]
    pub repo: String,
    /// The box asked to read the repository and not to push to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_only: bool,
    /// The owner granted it for reading only, whichever was asked for. The host's, set by `decide`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub given_reads_only: bool,
    /// Whatever the box said it was for. Free text, shown to the approver and never executed.
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub asked: String,
    /// `pending` → `granted` | `denied`, or `refused` when skein closed it itself
    /// ([`super::decide::close_unanswerable`]). **As [`list`] returns it, this is the host's answer**, from
    /// [`decision_path`]; whatever the box's own file says here is thrown away (SKEIN-940).
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub decided: String,
    /// When the owner took back the grant this request was given (SKEIN-1517), written by
    /// [`super::grants::revoke`] onto the host's record. `state` stays `granted`, which is what was
    /// decided, and this says it no longer stands: the box's inbox answer reads `revoked` from it.
    /// **As [`list`] returns it, this is the host's**, like `state`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revoked: String,
    /// The id of the box's own withdrawal that gave the grant back (SKEIN-1517, slice 8), or empty
    /// when the owner revoked it. The box's inbox answer carries it as `by`, which is how the box
    /// tells what it did from what the owner did. **The host's**, like `revoked`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revoked_by: String,
    /// When skein began to take back the grant, written before the grant goes, with `revoked_by`: one
    /// with this, no `revoked` and no grant on record was cut short between the two
    /// ([`super::decide::finish_revokes`]). **The host's**, like `revoked`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ending: String,
    /// The later request whose grant took the place of this one's, and which the box kept when it
    /// withdrew this one. Empty for any other. **The host's**, like `revoked`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kept_by: String,
    /// Why a pending request cannot be granted yet: one sentence for the cockpit, empty when there
    /// is nothing to say. **Set by [`list`] from the host's own state and never read from the
    /// box's file**, which may say anything here.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blocked: String,
    /// Why a pending request cannot be granted for reading only now, with the step that fixes it, and
    /// empty when it can. **Set by [`list`] and never read from a file.**
    #[serde(skip_deserializing, skip_serializing_if = "String::is_empty")]
    pub read_blocked: String,
    /// The same refusal as `blocked`, in parts ([`GrantRefusal`]), for a page that names its own
    /// next step. **Set by [`list`] and never read from a file**, like `access`.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<GrantRefusal>,
    /// What this access is now, for a granted request: derived by [`crate::state::access`] from
    /// what is placed, because `state` stays `granted` for ever. **Set by [`list`] and never read
    /// from a file**, which is why it cannot be deserialized.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub access: Option<crate::state::access::Shown>,
    /// The agent session that asked, from the envelope (`outbox::Envelope::session`). The box's
    /// word, which only this box's own answer turns on. Empty for one that named none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// The owner's decision came after the turn or the session that asked had ended
    /// (`transcript::answered_late`, SKEIN-1566), and its answer says so. The host's, set by
    /// `decide`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub late: bool,
    /// Why skein closed it itself, for a `refused` one, as the box is told. The host's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// A decision as its file spells it: the request with its answer, and one granted for reading only
/// as `denied`, with the request whole under `reads`.
///
/// For the reason [`crate::state::access::Grant`] is stored so: the version before reading only,
/// put back, reads what it knows how to read, and that box has no grant there.
#[derive(Clone, Serialize, Deserialize)]
#[serde(from = "StoredDecision", into = "StoredDecision")]
pub(super) struct Decision(pub Request);

#[derive(Serialize, Deserialize)]
struct StoredDecision {
    #[serde(flatten)]
    top: Request,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reads: Option<Request>,
}

impl From<StoredDecision> for Decision {
    fn from(stored: StoredDecision) -> Decision {
        Decision(match stored.reads {
            Some(r) => Request {
                given_reads_only: true,
                ..r
            },
            None => stored.top,
        })
    }
}

impl From<Decision> for StoredDecision {
    fn from(Decision(r): Decision) -> StoredDecision {
        match r.given_reads_only {
            false => StoredDecision {
                top: r,
                reads: None,
            },
            true => StoredDecision {
                top: Request {
                    state: "denied".into(),
                    given_reads_only: false,
                    revoked: String::new(),
                    revoked_by: String::new(),
                    ending: String::new(),
                    ..r.clone()
                },
                reads: Some(r),
            },
        }
    }
}

impl Request {
    /// Why this request must not be acted on, or `None` if it may be.
    ///
    /// Returned as a reason rather than a bool for the same purpose as substrate's: a request the
    /// cockpit drops silently looks, to the box that filed it, exactly like one nobody got to.
    pub fn problem(&self) -> Option<String> {
        if !id_is_nameable(&self.id) {
            return Some(format!("unusable request id {:?}", self.id));
        }
        if !crate::util::valid_name(&self.box_name) {
            return Some(format!("unusable box name {:?}", self.box_name));
        }
        match slug_is_nameable(&self.repo) {
            true => None,
            false => Some(format!("{:?} is not a repository", self.repo)),
        }
    }

    pub fn is_pending(&self) -> bool {
        self.state == "pending"
    }
}

pub use crate::state::access::Grant;

/// Every request id skein is willing to act on.
///
/// An id is a **filename**, `<box>/<id>.json` on the host, where the owner's answer is kept
/// ([`super::decision_path`]), so `..` and a slash have to go. It is also held to the strict shape
/// every queue's ids have (`outbox::id_is_nameable`), so `;`, `$`, a backtick, a pipe, an
/// ampersand, a space and a newline are refused wherever an id ends up.
///
/// A whitelist of shapes rather than a blacklist of tricks, the same way [`slug_is_nameable`] and
/// [`crate::substrate`]'s package check are, and for the same reason: a blacklist is a list of the
/// attacks somebody thought of. Every id this fleet files is `w-` and eight hex digits
/// (`fleet::boxrequest`), or `date -u +%Y%m%d-%H%M%S-$$` in an older record, both
/// of which this admits with room to spare.
pub(super) fn id_is_nameable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Every repository name skein is willing to put in a URL or a token request.
///
/// GitHub's own rules are narrower than this; the shapes refused here are the ones that would stop
/// the string being a repository at all — an empty side, a path escape, or anything that could end
/// the path and start something else.
pub fn slug_is_nameable(slug: &str) -> bool {
    let Some((owner, name)) = slug.split_once('/') else {
        return false;
    };
    let ok = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && !s.contains("..")
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    ok(owner) && ok(name)
}

/// `owner/name` from any spelling of a GitHub remote, or `None` if it is not one.
///
/// Handles the four forms that actually appear in this fleet's remotes and in git's own credential
/// query: `git@github.com:owner/name.git`, `https://github.com/owner/name.git`,
/// `ssh://git@github.com/owner/name`, and the bare `owner/name` a grant record holds.
///
/// Non-GitHub hosts return `None` rather than a slug. They have no App installation and no token to
/// mint, so treating them as a repository would produce a grant that can never be honoured.
pub fn slug_from_url(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    // A filesystem path is not a remote. A `repos.json` can still hold one, such as
    // `/Users/…/code/thing`, in `repo.source`, and without this that parses to `Users/…`, a
    // repository that does not exist, which would be minted against and refused with a message
    // about the wrong thing.
    if url.starts_with('/') || url.starts_with('.') || url.starts_with('~') {
        return None;
    }
    // Strip a scheme and any userinfo, leaving host + path however it was spelled.
    let rest = url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(url)
        .rsplit_once('@')
        .map(|(_, r)| r)
        .unwrap_or_else(|| url.split_once("://").map(|(_, r)| r).unwrap_or(url));

    // `host:owner/name` (scp-like) or `host/owner/name`. The colon form is only scp-like when what
    // follows is not a port, which is the one ambiguity in the grammar.
    let (host, path) = if let Some((h, p)) = rest.split_once(':') {
        if p.chars()
            .take_while(|c| *c != '/')
            .all(|c| c.is_ascii_digit())
            && p.contains('/')
        {
            // host:port/path
            let p = p.split_once('/').map(|(_, r)| r).unwrap_or("");
            (h, p)
        } else {
            (h, p)
        }
    } else if let Some((h, p)) = rest.split_once('/') {
        (h, p)
    } else {
        // A bare `owner/name` has no host at all — the shape a grant record holds.
        return slug_is_nameable(rest).then(|| rest.to_string());
    };

    if !host.eq_ignore_ascii_case("github.com") && !host.is_empty() {
        // `owner/name` reaches here as host=`owner`, path=`name`; anything with a real non-GitHub
        // host does not, and must not.
        let whole = format!("{host}/{path}");
        return (host_is_not_a_host(host) && slug_is_nameable(&whole)).then_some(whole);
    }

    slug_from_path(path)
}

/// Does this look like an owner rather than a hostname?
///
/// The bare `owner/name` form and `host/owner/name` are the same shape with a different number of
/// segments, so one of them has to be decided by what the first segment looks like. A dot is the
/// tell: GitHub owners cannot contain one, hostnames of interest here always do.
fn host_is_not_a_host(first: &str) -> bool {
    !first.contains('.')
}

/// `url`, an address of the repository `was`, as the address of `now`, spelled as it was
/// otherwise. `None` when it is not an address of `was`.
pub fn readdressed(url: &str, was: &str, now: &str) -> Option<String> {
    if !same_repo(&slug_from_url(url)?, was) {
        return None;
    }
    let at = url.to_ascii_lowercase().rfind(&was.to_ascii_lowercase())?;
    let new = format!("{}{now}{}", &url[..at], &url[at + was.len()..]);
    same_repo(&slug_from_url(&new)?, now).then_some(new)
}

/// `owner/name` from the path part of a URL or git's credential query.
///
/// Exactly two segments, never a prefix of a longer path. Taking the first two would turn any deep
/// path into a plausible-looking repository — which is how `/Users/me/code/thing` became `Users/me`
/// and would have been minted against.
pub fn slug_from_path(path: &str) -> Option<String> {
    let path = path.trim().trim_start_matches('/');
    let (owner, name) = path.split_once('/')?;
    let name = name.trim_end_matches(".git");
    let slug = format!("{owner}/{name}");
    slug_is_nameable(&slug).then_some(slug)
}

/// Do these two names mean the same repository?
///
/// Case-insensitively, because GitHub preserves the case an owner typed but resolves without it —
/// so a remote saying `Acme/Thing` and a registry saying `acme/thing` are one repo, and
/// comparing them exactly would file an approval request for the box's *own* repository.
pub fn same_repo(a: &str, b: &str) -> bool {
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// What `box_name` may do with `target`, given its own repo and the live grants.
pub fn access(
    own: &str,
    target: &str,
    box_name: &str,
    grants: &[Grant],
    now: chrono::DateTime<chrono::Utc>,
) -> Access {
    if same_repo(own, target) {
        return Access::Write;
    }
    let granted = grants.iter().any(|g| {
        g.box_name == box_name && same_repo(&g.repo, target) && !g.reads_only && g.is_live(now)
    });
    if granted {
        Access::Granted
    } else {
        Access::Read
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitgate::testkit::*;

    fn grant(box_name: &str, repo: &str, expires: &str) -> Grant {
        Grant {
            box_name: box_name.into(),
            repo: repo.into(),
            granted: "2026-08-13T00:00:00Z".into(),
            expires: expires.into(),
            ..Default::default()
        }
    }

    #[test]
    fn every_spelling_of_a_github_remote_names_the_same_repository() {
        for url in [
            "git@github.com:acme/thing.git",
            "https://github.com/acme/thing.git",
            "https://github.com/acme/thing",
            "ssh://git@github.com/acme/thing.git",
            "acme/thing",
        ] {
            assert_eq!(slug_from_url(url).as_deref(), Some("acme/thing"), "{url}");
        }
    }

    #[test]
    fn a_repo_registered_from_a_local_path_is_not_mistaken_for_a_github_one() {
        // Registration refuses a path, but a `repos.json` can still carry one. Reading
        // `/Users/me/code/x` as the repository `Users/me` would have the host mint against a repo
        // that does not exist and refuse the box with a message about the wrong thing entirely.
        assert_eq!(slug_from_url("/Users/me/code/thing"), None);
        assert_eq!(slug_from_url("./relative/path"), None);
        assert_eq!(slug_from_url("~/code/thing"), None);
        // And the deep-path form, which is the same mistake reached through a URL.
        assert_eq!(slug_from_url("https://github.com/a/b/tree/main/src"), None);
    }

    #[test]
    fn a_remote_that_is_not_github_has_no_repository_to_grant() {
        // There is no App installation to mint against, so calling it a repo would produce a grant
        // that can never be honoured — a refusal that reads as a bug forever after.
        assert_eq!(slug_from_url("git@gitlab.com:a/b.git"), None);
        assert_eq!(slug_from_url("https://bitbucket.org/a/b.git"), None);
        assert_eq!(slug_from_url(""), None);
    }

    #[test]
    fn the_case_an_owner_typed_never_files_a_request_against_the_boxs_own_repo() {
        // GitHub preserves case and resolves without it. Comparing exactly would have a box whose
        // remote says `Acme/Thing` asking permission to push to itself.
        assert_eq!(
            access("acme/thing", "Acme/Thing", "b", &[], now()),
            Access::Write
        );
    }

    #[test]
    fn a_box_may_write_its_own_repo_and_only_read_any_other() {
        assert_eq!(access("a/own", "a/own", "b", &[], now()), Access::Write);
        assert_eq!(access("a/own", "a/other", "b", &[], now()), Access::Read);
    }

    #[test]
    fn a_live_grant_opens_one_repo_and_no_more() {
        let g = [grant("b", "a/other", "2026-08-14T00:00:00Z")];
        assert_eq!(access("a/own", "a/other", "b", &g, now()), Access::Granted);
        assert_eq!(access("a/own", "a/third", "b", &g, now()), Access::Read);
    }

    #[test]
    fn a_grant_belongs_to_the_box_it_was_given_to() {
        // Grants are keyed by box, not by repo: approving one box's ask must not quietly approve
        // every other box of the same repo.
        let g = [grant("b", "a/other", "")];
        assert_eq!(access("a/own", "a/other", "b", &g, now()), Access::Granted);
        assert_eq!(
            access("a/own", "a/other", "elsewhere", &g, now()),
            Access::Read
        );
    }

    #[test]
    fn an_expired_grant_is_not_a_grant() {
        let g = [grant("b", "a/other", "2026-08-13T11:59:00Z")];
        assert_eq!(access("a/own", "a/other", "b", &g, now()), Access::Read);
    }

    #[test]
    fn a_grant_with_no_expiry_is_the_permanent_one() {
        assert!(grant("b", "a/other", "").is_live(now()));
    }

    #[test]
    fn an_expiry_nothing_can_parse_counts_as_expired_rather_than_forever() {
        // The alternative fails open: a corrupted date would silently upgrade a 24-hour grant into
        // a permanent one, and nothing would ever report it.
        assert!(!grant("b", "a/other", "whenever").is_live(now()));
    }

    #[test]
    fn re_approving_replaces_the_grant_rather_than_stacking_a_second_one() {
        let all = merged(
            vec![grant("b", "a/other", "2026-01-01T00:00:00Z")],
            grant("b", "A/Other", ""),
        );
        assert_eq!(all.len(), 1, "one pair, one record: {all:?}");
        assert!(all[0].is_live(now()), "the newer grant is the live one");
    }

    #[test]
    fn a_repository_name_cannot_climb_out_of_itself() {
        // The slug reaches a URL and a token request. `..` in it would address something else.
        assert!(!slug_is_nameable("../../etc/shadow"));
        assert!(!slug_is_nameable("a/../b"));
        assert!(!slug_is_nameable("-flag/x"));
        assert!(!slug_is_nameable("only-one-part"));
        assert!(slug_is_nameable("acme/thing"));
        assert!(slug_is_nameable("a.b_c/d.e-f"));
    }

    #[test]
    fn a_request_naming_an_impossible_box_or_repo_is_refused() {
        let ok = Request {
            id: "20260813-1".into(),
            box_name: "example-work".into(),
            repo: "acme/thing".into(),
            state: "pending".into(),
            ..Default::default()
        };
        assert!(ok.problem().is_none(), "{:?}", ok.problem());

        let mut bad = ok.clone();
        bad.repo = "../../x".into();
        assert!(bad.problem().is_some());

        let mut bad = ok.clone();
        bad.id = "../../.skein/fleet-agent.token".into();
        assert!(bad.problem().is_some());

        let mut bad = ok;
        bad.box_name = "../elsewhere".into();
        assert!(bad.problem().is_some());
    }

    /// An id is a filename and can reach a shell, so it is checked like both.
    ///
    /// A path check alone ("not empty, no slash, no `..`") would leave `;`, `$`, a backtick, a
    /// pipe, a space and a newline all legal. The id is the field held to a strict shape, not only
    /// `box_name`.
    #[test]
    fn an_id_that_is_not_a_plain_name_is_refused() {
        let ok = Request {
            id: "20260813-143000-4210".into(),
            box_name: "web-main".into(),
            repo: "acme/thing".into(),
            ..Default::default()
        };
        assert!(ok.problem().is_none(), "{:?}", ok.problem());

        for bad in [
            "a;touch /tmp/x",
            "$(id)",
            "`id`",
            "a|b",
            "a&b",
            "a b",
            "a\nb",
            "a>b",
            "a'b",
            "a\"b",
            "-a",
            "..",
            "a/b",
            "",
        ] {
            let mut req = ok.clone();
            req.id = bad.into();
            assert!(
                req.problem().is_some(),
                "{bad:?} is not a request id, and this is the check between it and a path"
            );
            // And the refusal is on the acting path, not only in the struct: `decide` returns here
            // before it reads anything.
            assert!(
                decide(&req, false, None)
                    .unwrap_err()
                    .contains("refusing to act"),
                "{bad:?} must be refused by the call that decides, not merely describable"
            );
        }
    }
}

//! Minting: the App's JWT, installation tokens for one repository or for reading, and the
//! refresh that places every box's token files before the hour is out.

use super::*;

// ───────────────────────────── minting ─────────────────────────────

/// base64url without padding, which is the only encoding a JWT accepts.
///
/// Hand-rolled rather than pulled in: skein has no base64 dependency, and this is the whole of what
/// would be used from one. Twenty lines against a crate in the supply chain of a tool that holds a
/// signing key is the right trade.
pub fn b64url(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        let take = chunk.len() + 1;
        for i in 0..take {
            out.push(A[((n >> (18 - 6 * i)) & 0x3f) as usize] as char);
        }
    }
    out
}

/// The signed-input half of a GitHub App JWT: `base64url(header).base64url(payload)`.
///
/// `iat` is backdated a minute because GitHub rejects a token issued in its future, and a Mac whose
/// clock drifts forward by seconds is ordinary. `exp` is well inside the ten-minute maximum.
pub fn jwt_claim(app_id: &str, now: i64) -> String {
    let header = b64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    // Built by serde, not by `format!`. `app_credentials` already refuses a non-numeric App id, and
    // that guard is correct — but it is a guard at a DISTANCE: `jwt_claim` is `pub`, so a second
    // caller would not inherit it, and the claim would be rewritten around a quote rather than
    // merely carrying a wrong id. Escaping the value where it is serialised makes the function safe
    // on its own terms, and leaves the id check doing what it is actually good at: saying which
    // setting is wrong instead of letting GitHub answer 401.
    // A struct rather than `json!`, because serde emits struct fields in DECLARATION order while a
    // `json!` map sorts them — and sorting would silently change the bytes of every JWT skein has
    // ever minted. The claim is the same three fields in the same order the `format!` produced.
    #[derive(serde::Serialize)]
    struct Claim<'a> {
        iat: i64,
        exp: i64,
        iss: &'a str,
    }
    let payload = b64url(
        serde_json::to_string(&Claim {
            iat: now - 60,
            exp: now + 540,
            iss: app_id,
        })
        .unwrap_or_default()
        .as_bytes(),
    );
    format!("{header}.{payload}")
}

/// Sign a JWT claim with the App's private key, via `openssl`.
///
/// Shelling out rather than adding an RSA crate, for the same reason as [`b64url`]: this is one
/// `dgst` invocation, and openssl is on every machine skein runs on. The key is read by openssl
/// directly and never passes through skein's memory or a command line.
pub(super) fn sign_jwt(claim: &str, key_path: &str) -> Result<Secret, String> {
    sign_jwt_with("openssl", claim, key_path)
}

/// [`sign_jwt`], with the program named, so a test can stand a stub in without touching `$PATH`.
///
/// **A failed write to openssl's stdin is secondary to openssl's own exit** (SKEIN-1809). openssl
/// reads the key before it reads its input, so with a key it cannot use it exits at once, and
/// whether skein's write lands first is a race: lost, it reads "openssl: Broken pipe" and the
/// person is not told the one thing that helps. So the write's error is held, openssl is waited
/// for, and a non-zero exit is reported through the refusal that names the next step. The write's
/// own error is only what is left when openssl then succeeded on input it never got whole.
fn sign_jwt_with(openssl: &str, claim: &str, key_path: &str) -> Result<Secret, String> {
    use std::io::Write;
    let mut child = Command::new(openssl)
        .args(["dgst", "-sha256", "-sign", key_path, "-binary"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("openssl: {e}"))?;
    // Dropped at the end of this statement, so openssl sees end of input before it is waited for.
    let wrote = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(claim.as_bytes()).map_err(|e| e.to_string()),
        None => Err("it took no stdin".to_string()),
    };
    let out = child
        .wait_with_output()
        .map_err(|e| format!("openssl: {e}"))?;
    if out.status.success() {
        wrote.map_err(|e| format!("openssl: {e}"))?;
    } else {
        return Err(format!(
            "could not sign the App JWT: {}. The App's private key cannot be used: set the App up \
             again on its identity under Settings → GitHub identities, with a key its settings \
             page on GitHub makes under Private keys",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(Secret::new(format!("{claim}.{}", b64url(&out.stdout))))
}

/// Can this fleet produce a write token at all — by App, or by a stored PAT?
///
/// A credential with a problem does not count, and neither does one with no token behind it.
/// Half-configured is the misleading state: either would report the fleet as ready, and every box
/// would come up unable to push.
pub fn can_issue_write_tokens() -> bool {
    app_credentials().is_ok()
        || write_credentials()
            .iter()
            .any(|c| c.problem().is_none() && credential_has_token(&c.id))
}

/// Why no write token can be made for `slug` for box `box_name`, or `None` when one may be.
///
/// Asked before a person grants a box write access to `slug` ([`decide`]), and shown beside the
/// request ([`list`]), so an approval that could never place a token is refused rather than
/// recorded and then failed quietly in [`refresh_tokens`]. **No network call**: a usable stored
/// token that covers `slug`, or a GitHub App that is configured at all, counts as "may work". The
/// App may still not be installed on `slug`, which only a mint can say, and the refresher records
/// that answer for the box ([`token_reason_file`]).
///
/// The same sources [`mint_token`] tries, chosen by identity the same way ([`grant_identity`]), so
/// this cannot pass a repository the mint will refuse for want of a credential: only the
/// identity's own tokens count, and the App only when it is the identity's or there is none. For a
/// repository other than the box's own, the identity is the box's (SKEIN-1638; decision D: "write
/// access to another repo stays within one identity"), and a repository of another identity is
/// refused whatever credentials exist for it.
pub fn token_blocker(box_name: &str, slug: &str) -> Option<String> {
    blocked(box_name, slug).map(|b| match b {
        Blocked::Identity(why) | Blocked::Credential(why) | Blocked::Unread(why) => why,
        Blocked::Unassigned(why) | Blocked::Declined(why) => {
            let own = box_repo_slug(box_name).unwrap_or_default();
            format!("{why}. {}", choose_identity_step(&own))
        }
    })
}

/// Why a grant cannot be served, by kind: the fix for each is different.
enum Blocked {
    /// The box's identity may not act for the repository at all. No token stored fixes that.
    Identity(String),
    /// The identity that would act has no credential for it. Storing one does.
    Credential(String),
    /// The box's own repository has no identity yet. Choosing one for it does (SKEIN-1717).
    Unassigned(String),
    /// The owner said no identity acts for the box's own repository (SKEIN-2031). Choosing one
    /// for it takes that back.
    Declined(String),
    /// Whose the box is cannot be read ([`RepoIdentity::Unread`]). Mending the file does.
    Unread(String),
}

/// The identity that would serve box `box_name` for `slug`, to push or for reading only, or which
/// of the kinds of [`Blocked`] says none may.
fn serving_identity(box_name: &str, slug: &str, reads: bool) -> Result<RepoIdentity, Blocked> {
    grant_identity_for(box_name, slug, reads).map_err(|why| {
        // Empty when it cannot be told, which the first arm answers.
        let own = box_repo_slug(box_name).unwrap_or_default();
        match box_own_identity(box_name) {
            RepoIdentity::Unread(why) => Blocked::Unread(why),
            _ if own.is_empty() => Blocked::Identity(why),
            RepoIdentity::Unassigned => Blocked::Unassigned(unassigned_reason(box_name, &own)),
            RepoIdentity::Declined => Blocked::Declined(declined_reason(box_name, &own)),
            _ => Blocked::Identity(why),
        }
    })
}

fn blocked(box_name: &str, slug: &str) -> Option<Blocked> {
    let whose = match serving_identity(box_name, slug, false) {
        Ok(whose) => whose,
        Err(blocked) => return Some(blocked),
    };
    if let Some(why) = taken(slug) {
        return Some(Blocked::Credential(why));
    }
    if tokens_ticked_for(slug, &whose)
        .iter()
        .any(|c| credential_has_token(&c.id))
    {
        return None;
    }
    match &whose {
        RepoIdentity::Unknown(id) => {
            return Some(Blocked::Credential(format!(
                "it belongs to identity {id:?}, which skein no longer has"
            )));
        }
        RepoIdentity::Assigned(_) if !whose.owns_app() => {
            return Some(Blocked::Credential(format!(
                "{} has no token ticked for it, and no GitHub App{}",
                whose.named(),
                reached_only_by(slug, &whose)
            )));
        }
        _ => {}
    }
    let app = match app_credentials() {
        Ok(_) => return None,
        Err(_) if crate::config::load_config().github_app_id.trim().is_empty() => {
            "no GitHub App is set up".to_string()
        }
        Err(why) => why,
    };
    Some(Blocked::Credential(format!(
        "{app}, and no stored token covers it"
    )))
}

/// For a sentence about identity `whose` lacking a token for `slug`: the other identities that
/// have one ticked for it, if any — so a refusal names both sides. Empty when none does.
fn reached_only_by(slug: &str, whose: &RepoIdentity) -> String {
    let RepoIdentity::Assigned(mine) = whose else {
        return String::new();
    };
    let others: Vec<String> = load_identities()
        .map(|ids| ids.identities)
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.id != mine.id)
        .filter(|i| {
            flat_write_tokens(&Identities {
                identities: vec![i.clone()],
            })
            .iter()
            .any(|c| c.covers(slug))
        })
        .map(|i| RepoIdentity::Assigned(i).named())
        .collect();
    match others.as_slice() {
        [] => String::new(),
        _ => format!(
            " ({} has one, and write access to another repository stays within one identity)",
            others.join(" and ")
        ),
    }
}

/// **Whose credentials serve box `box_name` for repository `slug`**, or why none may (SKEIN-1638,
/// SKEIN-1643).
///
/// A box acts as the identity of its own repository and as no other (decision D: "a box acts as one
/// identity only"), so that identity serves the box's own repository and every grant, and nothing
/// serves a box whose own repository has no identity — not registered, registered before identities
/// and never assigned, or no GitHub repository at all. That box gets no GitHub access until the
/// owner chooses an identity (the owner's decision of 2026-12-10). A grant — another repository —
/// stays within the box's identity (decision D: "write access to another repo stays within one
/// identity"):
///
/// - the target belongs to another identity: refused, naming both;
/// - the target belongs to no identity, chosen or not: the box's identity serves it, so only its App or its token
///   ticked for the target can, and never a token another identity has ticked for it;
/// - the box's own repository belongs to an identity skein no longer has: refused.
///
/// A box of a repo that lives only on this machine acts as the identity the owner gave that repo,
/// by the same rules, when it was given one in full; one given for reading only, or none, is
/// refused every grant, with that reason (SKEIN-1605).
pub fn grant_identity(box_name: &str, slug: &str) -> Result<RepoIdentity, String> {
    grant_identity_for(box_name, slug, false)
}

/// "read access" or "write access", as a refusal names what was asked for.
fn access_named(reads: bool) -> &'static str {
    match reads {
        true => "read access",
        false => "write access",
    }
}

/// [`grant_identity`], for a grant to push or, with `reads`, for reading only: the same identities
/// by the same rules, but that a repo given its identity for reading only is refused the first
/// alone.
fn grant_identity_for(box_name: &str, slug: &str, reads: bool) -> Result<RepoIdentity, String> {
    let own = box_repo_slug(box_name)?;
    let access = access_named(reads);
    if own.is_empty() {
        return local_grant_identity(box_name, slug, reads);
    }
    let target = repo_identity(slug);
    match (box_own_identity(box_name), target) {
        (RepoIdentity::Unassigned, _) => Err(format!(
            "{}. {}",
            unassigned_reason(box_name, &own),
            choose_identity_step(&own)
        )),
        (RepoIdentity::Declined, _) => Err(format!(
            "{}. {}",
            declined_reason(box_name, &own),
            choose_identity_step(&own)
        )),
        (RepoIdentity::Unread(why), _) => Err(why),
        // Its own repository: its identity, or one skein no longer has, which the mint refuses
        // with the sentence for that.
        (mine, _) if same_repo(&own, slug) => Ok(mine),
        (RepoIdentity::Unknown(id), _) => Err(format!(
            "{box_name}'s own repository {own} belongs to identity {id:?}, which skein no longer \
             has, so its boxes can be given {access} to no other repository until {own} is \
             given an identity again"
        )),
        (mine @ RepoIdentity::Assigned(_), target) => {
            within_identity(box_name, &own, mine, target, slug, access)
        }
    }
}

/// A grant of `slug` to a box acting as `mine` for its own repository (`own`, its name in a
/// sentence): served by `mine`, or by the target's own identity when that is the same one, and
/// refused when the target belongs to another (decision D).
fn within_identity(
    box_name: &str,
    own: &str,
    mine: RepoIdentity,
    target: RepoIdentity,
    slug: &str,
    access: &str,
) -> Result<RepoIdentity, String> {
    match (mine, target) {
        (RepoIdentity::Assigned(mine), RepoIdentity::Assigned(theirs)) if mine.id != theirs.id => {
            Err(format!(
                "{box_name} acts as {} for its own repository {own}, and {slug} belongs to {}; \
                 {access} to another repository stays within one identity",
                RepoIdentity::Assigned(mine).named(),
                RepoIdentity::Assigned(theirs).named(),
            ))
        }
        (mine, RepoIdentity::Unassigned | RepoIdentity::Declined) => Ok(mine),
        (_, RepoIdentity::Unread(why)) => Err(why),
        (_, target) => Ok(target),
    }
}

/// [`grant_identity`] for a box whose own repository has no GitHub repository: one that lives only
/// on this machine, which acts as the identity the owner gave it on its page, if one in full
/// (SKEIN-1605), and any other box with no repository, which acts as none.
fn local_grant_identity(box_name: &str, slug: &str, reads: bool) -> Result<RepoIdentity, String> {
    let Some(repo) = crate::repos::repo_for_box(box_name)?.filter(|r| r.machine_only) else {
        return Err(format!(
            "{box_name} belongs to no GitHub repository, so it has no GitHub identity to act as"
        ));
    };
    let id = &repo.id;
    match box_own_identity(box_name) {
        RepoIdentity::Unassigned | RepoIdentity::Declined => Err(format!(
            "{box_name}'s repo {id} lives only on this machine and has no GitHub identity, so its \
             boxes have no GitHub access until one is given to it on its page"
        )),
        RepoIdentity::Unknown(which) => Err(format!(
            "{box_name}'s repo {id} was given identity {which:?}, which skein no longer has, so \
             its boxes have no GitHub access until it is given an identity again on its page"
        )),
        RepoIdentity::Unread(why) => Err(why),
        mine if !reads && box_reads_only(box_name) => Err(format!(
            "{box_name}'s repo {id} lives only on this machine and was given {} for reading only, \
             so its boxes may read GitHub but not write to it; give {id} that identity in full on \
             its page to let them",
            mine.named()
        )),
        mine => within_identity(
            box_name,
            id,
            mine,
            repo_identity(slug),
            slug,
            access_named(reads),
        ),
    }
}

/// Where a token for a repository is given to the identity that acts for it: a token of that
/// identity, ticked for `slug`, on the cockpit's GitHub identities page.
fn store_token_step(slug: &str) -> String {
    format!(
        "Tick {slug} on a token of the identity that acts for it, or add one, under Settings → \
         GitHub identities"
    )
}

/// Why a box whose own repository `own` has no identity is refused GitHub, with no step after it.
fn unassigned_reason(box_name: &str, own: &str) -> String {
    format!(
        "{box_name}'s own repository {own} has no GitHub identity, so its boxes have no GitHub \
         access until one is chosen for it"
    )
}

/// Why a box whose own repository `own` the owner set to no identity is refused GitHub.
fn declined_reason(box_name: &str, own: &str) -> String {
    format!(
        "{box_name}'s own repository {own} is set to No identity, so its boxes get no GitHub access"
    )
}

/// Why box `box_name`'s ask for write access is turned down without the owner being asked, with
/// where that is changed: the owner already said its repository's boxes get no GitHub access, or
/// its repository lives only on this machine and has no identity, so the owner could only deny it.
/// `None` for every other box, one whose repository is waiting for its identity included: choosing
/// one lets that ask be granted.
pub(super) fn no_identity_refusal(box_name: &str) -> Option<String> {
    let own = box_repo_slug(box_name).unwrap_or_default();
    match box_own_identity(box_name) {
        RepoIdentity::Declined => Some(format!(
            "{}. {}",
            declined_reason(box_name, &own),
            only_the_owner_chooses(&own)
        )),
        _ => local_refusal(box_name),
    }
}

/// [`no_identity_refusal`] for a box whose repository lives only on this machine and has no
/// identity, or that is visiting; `None` for every other box.
pub(super) fn local_refusal(box_name: &str) -> Option<String> {
    (box_own_identity(box_name) == RepoIdentity::Unassigned)
        .then(|| local_without_identity(box_name))
        .flatten()
        .map(|why| format!("{box_name} cannot have it: {why}"))
}

/// Who changes a repository set to no identity, and where, as a box is told it.
fn only_the_owner_chooses(own: &str) -> String {
    format!(
        "Only the owner can change that, by choosing an identity in the Identity column beside \
         {own}, under Settings → GitHub identities"
    )
}

/// Why a box whose repository lives only on this machine, and has no identity, gets no GitHub
/// access, with where one is given. A box visiting from another machine is said to be one: its
/// repository has no page here. `None` for a box of any other repository.
fn local_without_identity(box_name: &str) -> Option<String> {
    // While that cannot be read, neither can its repo below, so nothing is said of it.
    if matches!(crate::repos::visiting::for_box(box_name), Ok(Some(_))) {
        return Some(
            "it is visiting from another machine, and a visiting box gets no GitHub access here"
                .into(),
        );
    }
    let repo = crate::repos::repo_for_box(box_name)
        .ok()
        .flatten()
        .filter(|r| r.machine_only)?;
    Some(format!(
        "its repo {} lives only on this machine and has no GitHub identity, so its boxes get no \
         GitHub access. Only the owner can change that, by giving it one in the GitHub identity \
         row on its page",
        repo.id
    ))
}

/// What a box with no GitHub identity is told when `git` asks for a token
/// ([`crate::state::access::no_identity_path`]): whose choice that is and where it is made. A token
/// added or ticked would not reach it, so it is not told to ask for one. `None` for a box whose
/// repository has an identity, and for one holding no token for another reason. One whose identity
/// cannot be read is told that.
fn no_identity_note(box_name: &str) -> Option<String> {
    let own = box_repo_slug(box_name).unwrap_or_default();
    match box_own_identity(box_name) {
        RepoIdentity::Declined => Some(format!(
            "the owner set this box's own repository, {own}, to No identity, so its boxes get no \
             GitHub token, and adding or ticking one does not change that. {}.",
            only_the_owner_chooses(&own)
        )),
        RepoIdentity::Unassigned if !own.is_empty() => Some(format!(
            "no GitHub identity is chosen yet for this box's own repository, {own}, and its boxes \
             get no GitHub token until one is. Ask the person to choose one in the Identity column \
             beside {own}, under Settings → GitHub identities; adding or ticking a token does not \
             do it."
        )),
        RepoIdentity::Unassigned => local_without_identity(box_name).map(|why| format!("{why}.")),
        RepoIdentity::Unread(_) => Some(
            "skein cannot read the file it keeps the GitHub identities in, so it gives this box no \
             new GitHub token until it can, and adding or ticking one does not change that. The \
             person is told which file, and what to do, under Settings → GitHub identities."
                .into(),
        ),
        _ => None,
    }
}

/// Leave [`no_identity_note`]'s line in the box's token directory, or take it away.
fn place_identity_note(dir: &std::path::Path, note: Option<&str>) -> Result<(), String> {
    let path = crate::state::access::no_identity_path(dir);
    let Some(note) = note else {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", path.display()))
            }
            _ => Ok(()),
        };
    };
    let line = format!("{}\n", note.replace('\n', " "));
    if std::fs::read_to_string(&path).is_ok_and(|was| was == line) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    crate::util::write_atomic(&path, dir, line.as_bytes())
}

/// `problems`, what [`refresh_tokens`] answered for box `box_name`, as they go to the log: the
/// refusal of a repository nobody has chosen an identity for is said once while this process runs,
/// for all its boxes, and again only when the repository had one in between. The Inbox asks about
/// it meanwhile. Every other problem is kept. Not for an answer a person is waiting on, which says
/// what is so now.
pub fn unchosen_said_once(box_name: &str, mut problems: Vec<String>) -> Vec<String> {
    static SAID: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let Ok(Some(repo)) = crate::repos::repo_for_box(box_name) else {
        return problems;
    };
    let own = repo_slug(&repo).unwrap_or_default();
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if box_own_identity(box_name) != RepoIdentity::Unassigned {
        said.remove(&repo.id);
        return problems;
    }
    let refusal = unassigned_reason(box_name, &own);
    problems.retain(|p| !p.contains(&refusal) || said.insert(repo.id.clone()));
    problems
}

/// Where a repository's identity is chosen: the Identity column beside it in the GitHub identities
/// page's table of repos.
fn choose_identity_step(own: &str) -> String {
    format!("Choose one in the Identity column beside {own}, under Settings → GitHub identities")
}

/// What a pending request says beside its Grant control when [`token_blocker`] has an answer, and
/// what [`decide`] refuses with: [`grant_refusal_parts`]'s reason, then the step that fixes it
/// where storing a token or choosing an identity is one.
pub(super) fn grant_refusal(box_name: &str, slug: &str) -> Option<String> {
    grant_refusal_parts(box_name, slug).map(|r| match r.by.as_str() {
        "credential" => format!("{} {}, then grant this.", r.says, store_token_step(slug)),
        "unassigned" | "declined" => format!(
            "{} {}, then grant this.",
            r.says,
            choose_identity_step(&box_repo_slug(box_name).unwrap_or_default())
        ),
        _ => r.says,
    })
}

/// Why a pending request cannot be granted, said in parts: whether it is the box's identity that
/// cannot act for `slug` (no stored token fixes that), the box's own repository that has no
/// identity, not chosen yet or none on purpose (choosing one does), the identities that cannot be
/// read (mending their file does), or the identity that would act has no credential for it
/// (storing one does), and the reason as one sentence with no step after it.
///
/// For a page that names its own next step, which [`grant_refusal`] ends with (SKEIN-1706:
/// `/next`'s Inbox links to its identities page).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GrantRefusal {
    /// `identity`, `unassigned`, `declined`, `unread` or `credential`.
    pub by: String,
    pub says: String,
}

/// [`GrantRefusal`] for box `box_name` asking for `slug`, or `None` when the grant may be served.
pub fn grant_refusal_parts(box_name: &str, slug: &str) -> Option<GrantRefusal> {
    blocked(box_name, slug).map(|b| match b {
        Blocked::Identity(why) => GrantRefusal {
            by: "identity".into(),
            says: format!("{box_name} cannot be given write access to {slug}: {why}."),
        },
        Blocked::Credential(why) => GrantRefusal {
            by: "credential".into(),
            says: format!("No write token can be made for {slug}: {why}."),
        },
        Blocked::Unassigned(why) => GrantRefusal {
            by: "unassigned".into(),
            says: format!("{box_name} cannot be given write access to {slug}: {why}."),
        },
        Blocked::Declined(why) => GrantRefusal {
            by: "declined".into(),
            says: format!("{box_name} cannot be given write access to {slug}: {why}."),
        },
        Blocked::Unread(why) => GrantRefusal {
            by: "unread".into(),
            says: format!("{box_name} cannot be given write access to {slug} yet: {why}."),
        },
    })
}

/// **Why box `box_name` cannot be given reading only of `slug` now**, with the step that fixes it, or
/// `None` when it may be. Said on a pending request's card before anyone presses it, and what
/// [`decide`] refuses with.
///
/// No network call, as [`token_blocker`]: it goes by what skein has recorded about the tokens it
/// stores, and a token nothing is recorded against counts as "may work". GitHub is asked before one
/// is placed ([`token_to_read`]), and what it says is left for the box and shown on the grant.
///
/// Beside having no token to read `slug` with, two things refuse it, because the box could push to
/// `slug` all the same: a grant to push there that still stands, and another token this box holds
/// that GitHub lets push there too.
pub(super) fn read_refusal(box_name: &str, slug: &str) -> Option<String> {
    let whose = match serving_identity(box_name, slug, true) {
        Ok(whose) => whose,
        Err(Blocked::Unassigned(why) | Blocked::Declined(why)) => {
            let step = choose_identity_step(&box_repo_slug(box_name).unwrap_or_default());
            return Some(format!("{why}. {step}."));
        }
        Err(Blocked::Identity(why) | Blocked::Credential(why) | Blocked::Unread(why)) => {
            return Some(format!("{why}."))
        }
    };
    if box_reads(box_name).read_token {
        if let RepoIdentity::Assigned(mine) = &whose {
            let any = mine.credentials.iter().find(|c| c.id == READ_CREDENTIAL_ID);
            if any.is_some_and(|c| known_to_push(c, slug)) {
                return Some(another_token_pushes(None, slug));
            }
        }
    }
    let to_push: Vec<String> = match plan_now(box_name, &Default::default()) {
        Ok(crate::state::access::Plan::WithdrawAll) => Vec::new(),
        Ok(crate::state::access::Plan::Hold { hold, .. }) => hold.push,
        Err(why) => return Some(format!("{why}.")),
    };
    if to_push.iter().any(|held| same_repo(held, slug)) {
        return Some(
            match same_repo(&box_repo_slug(box_name).unwrap_or_default(), slug) {
                true => {
                    format!("{slug} is this box's own repository, which it can push to already.")
                }
                false => format!(
                    "{box_name} may push to {slug} already. Withdraw that access first, under \
                 Settings → GitHub identities."
                ),
            },
        );
    }
    // An App's token is for the one repository it was made for. A stored one is whatever its owner
    // made on GitHub, and the box can use it for all of that.
    if !whose.owns_app() {
        for held in &to_push {
            let Ok(serves) = grant_identity(box_name, held) else {
                continue;
            };
            if credential_of(held, &serves).is_some_and(|(c, _)| known_to_push(&c, slug)) {
                return Some(another_token_pushes(Some(held), slug));
            }
        }
    }
    let app = whose.owns_app() && app_credentials().is_ok();
    let stored = tokens_to_read(slug, &whose)
        .into_iter()
        .any(|(_, c, _)| !c.can_push_somewhere());
    (!app && !stored).then(|| no_token_to_read(slug, &whose))
}

/// Whether what is recorded of stored token `c` says it can push to `slug`: it is ticked for it as
/// one to push, GitHub was found to let it, or it is a classic token, which reaches all its account
/// can push to.
fn known_to_push(c: &WriteCredential, slug: &str) -> bool {
    c.covers(slug)
        || c.reaches_all
        || c.kind == CredentialKind::Classic
        || c.reaches_more.iter().any(|r| same_repo(r, slug))
}

/// Why a box holding a token for `held` that can push to `slug` is not given `slug` for reading
/// only, and what changes that. `None` for its identity's read-only token.
fn another_token_pushes(held: Option<&str>, slug: &str) -> String {
    let Some(held) = held else {
        return format!(
            "The read-only token this box holds can push to {slug}. Replace it with a \
             fine-grained token with Contents: Read-only, under Settings → GitHub identities."
        );
    };
    format!(
        "The token this box holds for {held} can push to {slug} too, so reading only would not \
         keep it from pushing. Give {held} a token that covers {held} alone, under Settings → \
         GitHub identities."
    )
}

/// Why nothing of identity `whose` can read `slug`, and what to add.
fn no_token_to_read(slug: &str, whose: &RepoIdentity) -> String {
    format!(
        "{} has no token for reading {slug}. Add one under Settings → GitHub identities, marked \
         for reading only: a fine-grained token with Contents: Read-only on {slug}.",
        whose.named()
    )
}

/// The stored tokens box `box_name` could be given to read `slug` with, for its identity `whose`,
/// each with what a sentence calls it: those ticked for reading it, then the identity's read-only
/// token, which is ticked for nothing. A token stored for pushing is never one of them.
fn tokens_to_read(slug: &str, whose: &RepoIdentity) -> Vec<(String, WriteCredential, Secret)> {
    let RepoIdentity::Assigned(mine) = whose else {
        return Vec::new();
    };
    let ticked = mine.credentials.iter().filter(|c| c.covers_reading(slug));
    let any = mine
        .credentials
        .iter()
        .filter(|c| c.id == READ_CREDENTIAL_ID);
    ticked
        .chain(any)
        .filter_map(|c| {
            let (named, token) = match c.id == READ_CREDENTIAL_ID {
                true => ("the read-only token".to_string(), read_pat()),
                false => (
                    format!("the token {}", named(c)),
                    crate::secret::read(&credential_token_path(&c.id))
                        .ok()
                        .flatten(),
                ),
            };
            Some((named, c.clone(), token?))
        })
        .collect()
}

/// What [`token_to_read`] found for one repository a box may only read.
enum ToRead {
    /// Place this one. `from_app` for one the App minted.
    Place { token: Secret, from_app: bool },
    /// GitHub could not say, and the token the box has was found unable to push when it was placed:
    /// leave it. Why GitHub could not.
    Keep(String),
    /// Nothing may be placed, and one that is goes: why, with the step that fixes it.
    None(String),
}

/// **The token box `box_name` is given to read `slug` with, and never one that can push there.**
///
/// The App's comes first when the identity has it, minted for this repository alone with Contents:
/// read. A stored one is asked about each time: it is placed only when GitHub says both that it can
/// fetch `slug` and that it cannot push to it ([`crate::github::cannot_push`]). A token GitHub will
/// not say that of is taken for one that can.
///
/// `held` is every stored token the box has for something else ([`stored_tokens_held`]). One of them
/// that can push to `slug` leaves the box able to whatever is placed here, through the broker too:
/// GitHub's GraphQL address names no repository, so the broker cannot hold a token to one there.
///
/// `placed` is the token the box has for reading `slug` now, and whether the App minted it. It was found unable to push when it was
/// placed, so GitHub not answering leaves it where it is, and GitHub saying it can push takes it
/// away.
fn token_to_read(
    slug: &str,
    whose: &RepoIdentity,
    held: &[(Option<String>, Secret)],
    placed: Option<(&Secret, bool)>,
) -> ToRead {
    for (what, token) in held {
        match crate::github::cannot_push(slug, token) {
            Ok(true) => {}
            Ok(false) => return ToRead::None(another_token_pushes(what.as_deref(), slug)),
            Err(_) if placed.is_some() => {}
            Err(e) => {
                let which = match what {
                    Some(what) => format!("the token this box holds for {what}"),
                    None => "the read-only token this box holds".to_string(),
                };
                return ToRead::None(format!(
                    "GitHub could not say whether {which} can push to \
                     {slug} too ({e}), so {slug} is not given for reading only yet. skein asks \
                     again within 20 minutes."
                ));
            }
        }
    }
    if let Some(why) = taken(slug) {
        return ToRead::None(format!("{why}."));
    }
    let mut unsaid: Vec<String> = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    // The token it has stays only where GitHub was asked about that very one and did not answer.
    let mut keeps = false;
    if whose.owns_app() {
        match mint_app_read_token(slug) {
            Ok(token) => {
                return ToRead::Place {
                    token,
                    from_app: true,
                }
            }
            Err(e) if crate::github::unreachable_for_now(&e) => {
                keeps |= placed.is_some_and(|(_, from_app)| from_app);
                unsaid.push(e);
            }
            Err(e) => refused.push(e),
        }
    }
    for (named, c, token) in tokens_to_read(slug, whose) {
        if !c.reaches_more.is_empty() {
            refused.push(format!(
                "{named} can push to {}",
                c.reaches_more.join(" and ")
            ));
            continue;
        }
        if c.reaches_all || token_kind(&token, false) == CredentialKind::Classic {
            refused.push(format!(
                "{named} is a classic token, which can push wherever its account can"
            ));
            continue;
        }
        let said = crate::github::can_read_by_git(slug, &token).and_then(|reads| match reads {
            true => crate::github::cannot_push(slug, &token).map(|safe| (true, safe)),
            false => Ok((false, false)),
        });
        match said {
            Ok((true, true)) => {
                return ToRead::Place {
                    token,
                    from_app: false,
                }
            }
            Ok((true, false)) => refused.push(format!("{named} can push to it")),
            Ok((false, _)) => refused.push(format!("{named} cannot read it")),
            Err(e) => {
                keeps |= placed.is_some_and(|(p, _)| p.is(&token));
                unsaid.push(format!("{named}: {e}"));
            }
        }
    }
    let why = unsaid.join("; ");
    if keeps {
        return ToRead::Keep(why);
    }
    ToRead::None(match (unsaid.is_empty(), refused.is_empty()) {
        (true, true) => no_token_to_read(slug, whose),
        (true, false) => format!("{}. {}", refused.join("; "), no_token_to_read(slug, whose)),
        (false, _) => format!(
            "GitHub could not say that a token for reading {slug} cannot push to it ({why}), so \
             none is given. skein asks again within 20 minutes."
        ),
    })
}

/// What this box's access to `repo` is now, as the cockpit shows it. `on_record` is every grant,
/// or `None` when the file could not be read. Reads metadata only, and makes no network call.
pub fn shown_access(
    box_name: &str,
    repo: &str,
    on_record: Option<&[Grant]>,
    now: chrono::DateTime<chrono::Utc>,
) -> crate::state::access::Shown {
    use crate::state::access::{derive, observe_token, Declared, Observed, Record, APP_TOKEN_LIFE};
    let grant = on_record
        .into_iter()
        .flatten()
        .find(|g| g.box_name == box_name && same_repo(&g.repo, repo));
    let declared = match (on_record, grant) {
        (None, _) => Declared::Unreadable,
        (_, None) => Declared::Absent,
        (_, Some(g)) => Declared::Granted {
            live: g.is_live(now),
        },
    };
    let reads_only = grant.is_some_and(|g| g.reads_only);
    if reads_only {
        let name = crate::util::Name::new(box_name);
        let from_app = name
            .as_ref()
            .is_some_and(|name| app_minted_to_read(&box_tokens_dir(name), repo).is_file());
        let lifetime = from_app.then_some(APP_TOKEN_LIFE);
        let record = Record {
            declared,
            reads_only,
            wanted: box_takes_tokens(box_name),
            archived: archived_repo_of(box_name),
            observed: Observed {
                token: name.map_or(crate::state::access::Token::Missing, |name| {
                    observe_token(&read_token_file(&name, repo), lifetime)
                }),
                why_none: recorded_reason_to_read(box_name, repo)
                    .or_else(|| read_refusal(box_name, repo)),
                // GitHub is asked about it before it is placed, so one turned down is not there.
                turned_down: false,
            },
        };
        return derive(repo, &record, now);
    }
    // The refresher's own record says when the token in the box is the App's, good for an hour from
    // when it was written; a stored one has no lifetime skein knows. With no stored token for the
    // repo it can be no other's, record or not. A stored token that is ticked for the repo and is
    // not the one placed says nothing about this box.
    let stored = write_credentials()
        .into_iter()
        .find(|c| c.covers(repo) && credential_has_token(&c.id));
    let from_app = stored.is_none()
        || crate::util::Name::new(box_name)
            .is_some_and(|name| app_minted(&box_tokens_dir(&name), repo).is_file());
    let stored = stored.filter(|_| !from_app);
    let lifetime = from_app.then_some(APP_TOKEN_LIFE);
    let record = Record {
        declared,
        reads_only,
        wanted: box_takes_tokens(box_name),
        archived: archived_repo_of(box_name),
        observed: Observed {
            // No token can have been placed for a name skein would not take (SKEIN-1841).
            token: crate::util::Name::new(box_name)
                .map_or(crate::state::access::Token::Missing, |name| {
                    observe_token(std::path::Path::new(&token_file(&name, repo)), lifetime)
                }),
            why_none: recorded_token_reason(box_name, repo)
                .or_else(|| token_blocker(box_name, repo)),
            turned_down: stored.is_some_and(|c| !c.turned_down.is_empty()),
        },
    };
    derive(repo, &record, now)
}

/// Whether this box uses per-repository tokens: every box does, except one still running as it was
/// started before the fleet-wide scope was removed (SKEIN-1643), which holds the account-wide
/// credential until it restarts and so has no use for a grant.
fn box_takes_tokens(box_name: &str) -> bool {
    !crate::fleet::unstopped_record(box_name).is_some_and(|rec| rec.scoped == Some(false))
}

/// Whether this box's repo is archived ([`crate::repos::Repo::archived`]). Such a box holds no
/// token (SKEIN-1667): it is stopped and may not start, so a token in its directory serves nothing
/// in it and is only a credential on disk, in reach of a privileged box and of a box that would
/// not stop. Read off the registry on every call, so unarchiving ends it with no second step.
fn box_repo_is_archived(box_name: &str) -> bool {
    archived_repo_of(box_name).is_some()
}

/// The id of this box's repo when that repo is archived: what [`shown_access`] names, so a grant
/// such a box holds says which repo to unarchive (SKEIN-1684). `None` too when its repo cannot be
/// told, which withdraws nothing ([`plan_now`]).
fn archived_repo_of(box_name: &str) -> Option<String> {
    crate::repos::repo_for_box(box_name)
        .ok()
        .flatten()
        .filter(|r| r.archived)
        .map(|r| r.id)
}

/// The reason the refresher recorded for `box_name` having no token for `slug`, if it did. Read by
/// [`crate::boxfile::read_in`]'s rules, because it is in a box's state directory: a link or an
/// oversized file there reads as nothing.
fn recorded_token_reason(box_name: &str, slug: &str) -> Option<String> {
    let name = crate::util::Name::new(box_name)?;
    reason_in(&std::path::PathBuf::from(token_reason_file(&name, slug)))
}

/// [`recorded_token_reason`] for a repository the box may only read.
fn recorded_reason_to_read(box_name: &str, slug: &str) -> Option<String> {
    let name = crate::util::Name::new(box_name)?;
    reason_in(&crate::state::access::read_reason_path(
        &box_tokens_dir(&name),
        slug,
    ))
}

fn reason_in(file: &std::path::Path) -> Option<String> {
    let text =
        crate::boxfile::read_in(file.parent()?, &file.file_name()?.to_string_lossy(), 4096).ok()?;
    let line = text.lines().next().unwrap_or("").trim().to_string();
    (!line.is_empty()).then_some(line)
}

/// The App this fleet mints write tokens with, or why it cannot.
///
/// The id is in `config.json` and the key is a path, because that file is written 0644 and
/// round-trips through the browser on every settings save — a private key has no business in it.
/// The key itself sits beside it at 0600 and is only ever read by openssl.
pub fn app_credentials() -> Result<(String, String), String> {
    let config = crate::config::load_config();
    let id = config.github_app_id.trim().to_string();
    let key = match config.github_app_key.trim() {
        "" => app_key_default().to_string_lossy().into_owned(),
        p => crate::util::expand_tilde(p),
    };
    if id.is_empty() {
        return Err(
            "no GitHub App configured: set one up on an identity under Settings → GitHub identities"
                .into(),
        );
    }
    // An App id is a number, and [`jwt_claim`] interpolates it straight into a JSON claim. Checked
    // rather than trusted: `config.json` is an ordinary file that can be hand-edited, and an `id`
    // holding a quote would rewrite the claim around it rather than merely being a wrong id. The
    // resulting JWT is signed, so GitHub would refuse it either way — this turns an obscure refusal
    // into a message that names the actual problem, and closes the injection on its own terms.
    if !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!(
            "the GitHub App ID must be the numeric id, not {id:?} — set the App up again on its identity \
             under Settings → GitHub identities"
        ));
    }
    if !std::path::Path::new(&key).exists() {
        return Err(format!(
            "the GitHub App key is not at {key}: set the App up again on its identity under \
             Settings → GitHub identities, with its private key"
        ));
    }
    Ok((id, key))
}

/// Where the App's private key is kept when the settings name no other path: beside them, 0600.
/// [`set_up_app`] writes it here.
pub(super) fn app_key_default() -> std::path::PathBuf {
    crate::config::private_dir().join("github-app.pem")
}

/// Where a write token [`mint_token_from`] gave came from.
#[derive(Debug, Clone, PartialEq)]
pub enum Minted {
    /// An installation token of the GitHub App, scoped to the one repository.
    App,
    /// A stored token ticked for the repository, returned as stored. `app_failed` is why the App
    /// was passed over when the repository's identity owns it and it was tried first: the token is
    /// then the fallback, and the reason is what says so.
    Token {
        /// Boxed: an entry is several hundred bytes of description, and `App` carries nothing.
        credential: Box<WriteCredential>,
        app_failed: Option<String>,
    },
}

/// A write token for `slug`, for a box to push with. See [`mint_token_from`] for which.
pub fn mint_token(slug: &str) -> Result<Secret, String> {
    mint_token_from(slug).map(|(token, _)| token)
}

/// **A write token for `slug`, and where it came from — chosen by the repository's identity**
/// (SKEIN-1600; docs/decisions/one-identity.md).
///
/// - A repository whose identity owns the GitHub App: **the App first**, a token ticked for it in
///   that identity as the fallback (the owner's decision of 2026-12-09). The App is tried on every
///   call, because only a mint can say whether it is installed on the repository; any failure —
///   not installed, a bad key, GitHub unreachable — falls back to the token, and that is not silent:
///   the reason travels in [`Minted::Token`]'s `app_failed`, the server log says it once per
///   repository and reason ([`note_app_fallback`]), and the credential check names it. With no
///   token to fall back to, the App's failure is the error.
/// - A repository whose identity has no App: that identity's token ticked for it, else an error
///   naming the identity and the missing tick. Another identity's App or token is never used.
/// - A repository the owner said no identity acts for: an error, whatever is ticked for it.
/// - A repository in no identity (not registered, or registered before identities and never
///   assigned): a stored token ticked for it first, then the App.
pub fn mint_token_from(slug: &str) -> Result<(Secret, Minted), String> {
    mint_token_as(slug, &repo_identity(slug))
}

/// [`mint_token_from`], with the identity whose credentials serve `slug` already chosen — the
/// repository's own, or for a write grant the box's ([`grant_identity`]).
pub(super) fn mint_token_as(slug: &str, whose: &RepoIdentity) -> Result<(Secret, Minted), String> {
    if !slug_is_nameable(slug) {
        return Err(format!("{slug:?} is not a repository"));
    }
    let stored = credential_of(slug, whose);
    if let Some(why) = taken(slug) {
        return Err(why);
    }
    match whose {
        RepoIdentity::Declined => Err(format!(
            "{slug} is set to No identity, so skein gives out no token for it"
        )),
        RepoIdentity::Unread(why) => Err(why.clone()),
        RepoIdentity::Unknown(id) => Err(format!(
            "{slug} belongs to identity {id:?}, which skein no longer has — choose its identity \
             again in the Identity column beside it, under Settings → GitHub identities"
        )),
        RepoIdentity::Assigned(_) if whose.owns_app() => match mint_app_token(slug) {
            Ok(token) => {
                forget_app_fallback(slug);
                Ok((token, Minted::App))
            }
            Err(why) => match stored {
                Some((credential, token)) => {
                    note_app_fallback(slug, &credential, &why);
                    Ok((
                        token,
                        Minted::Token {
                            credential: Box::new(credential),
                            app_failed: Some(why),
                        },
                    ))
                }
                None => Err(format!(
                    "{why}, and {} has no token ticked for {slug} — tick one under Settings → \
                     GitHub identities",
                    whose.named()
                )),
            },
        },
        RepoIdentity::Assigned(_) => match stored {
            Some((credential, token)) => Ok((
                token,
                Minted::Token {
                    credential: Box::new(credential),
                    app_failed: None,
                },
            )),
            None => Err(format!(
                "{} has no token ticked for {slug}, and no GitHub App — tick one under Settings → \
                 GitHub identities",
                whose.named()
            )),
        },
        // In no identity, a PAT its owner stored for this repository wins over the App: the order
        // from before identities, kept for repositories nobody has assigned yet.
        RepoIdentity::Unassigned => match stored {
            Some((credential, token)) => Ok((
                token,
                Minted::Token {
                    credential: Box::new(credential),
                    app_failed: None,
                },
            )),
            None => {
                let (app_id, key_path) = app_credentials().map_err(|e| {
                    format!(
                        "{e}, and no stored token covers {slug} — add one under Settings → \
                         GitHub identities"
                    )
                })?;
                mint_app_token_with(slug, &app_id, &key_path).map(|t| (t, Minted::App))
            }
        },
    }
}

/// The App's reason for not minting, last said in the server log, per lowercased slug — so a
/// repository the App is not installed on, refreshed on every tick, is reported once and again
/// only when the reason changes or the App starts working.
static APP_FALLBACKS: std::sync::Mutex<std::collections::BTreeMap<String, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Say, once per reason, that `slug`'s boxes are pushing with a stored token because the App its
/// identity owns could not mint. Names the token by its label and id, never its value.
fn note_app_fallback(slug: &str, credential: &WriteCredential, why: &str) {
    let Ok(mut said) = APP_FALLBACKS.lock() else {
        return;
    };
    if said.get(&slug.to_ascii_lowercase()).map(String::as_str) == Some(why) {
        return;
    }
    said.insert(slug.to_ascii_lowercase(), why.to_string());
    let named = match credential.label.trim() {
        "" => credential.id.clone(),
        label => format!("{label} ({})", credential.id),
    };
    eprintln!(
        "skein: the GitHub App could not give {slug} a token ({why}); its boxes use the stored \
         token {named} instead"
    );
}

fn forget_app_fallback(slug: &str) {
    if let Ok(mut said) = APP_FALLBACKS.lock() {
        said.remove(&slug.to_ascii_lowercase());
    }
}

/// A GitHub App installation token scoped to exactly one repository.
///
/// Two calls: the installation that covers the repo, then a token restricted to it. The restriction
/// is the point — an installation token defaults to *every* repository the App is installed on, which
/// would rebuild the blast radius this module exists to remove.
fn mint_app_token(slug: &str) -> Result<Secret, String> {
    let (app_id, key_path) = app_credentials()?;
    mint_app_token_with(slug, &app_id, &key_path)
}

/// Is the GitHub App installed on `slug`? `Ok(false)` when GitHub says it is not (404), `Err` when
/// there is no usable App or GitHub could not be asked. Mints nothing: one signed `GET`, as the
/// first half of [`mint_app_token_with`]. What [`choose_identity`] asks of an identity holding the
/// App.
pub(super) fn app_installed_on(slug: &str) -> Result<bool, String> {
    let (app_id, key_path) = app_credentials()?;
    let jwt = sign_jwt(
        &jwt_claim(&app_id, chrono::Utc::now().timestamp()),
        &key_path,
    )?;
    match crate::github::get_json(
        &format!("{}/installation", crate::github::repo_path(slug)),
        &jwt,
    ) {
        Ok(_) => Ok(true),
        Err(e) if crate::github::answered_status(&e) == Some(404) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The App's JWT and the installation that covers `slug`.
fn installation_of(slug: &str, app_id: &str, key_path: &str) -> Result<(Secret, i64), String> {
    let jwt = sign_jwt(&jwt_claim(app_id, chrono::Utc::now().timestamp()), key_path)?;
    let installation = crate::github::get_json(
        &format!("{}/installation", crate::github::repo_path(slug)),
        &jwt,
    )
    .map_err(|e| app_unreachable(slug, e, |e| lookup_refused(slug, e)))?;
    let id = installation
        .get("id")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| format!("no installation id for {slug}"))?;
    Ok((jwt, id))
}

/// **An App token that reads `slug` and nothing else**: minted for that one repository, with
/// Contents: read, so GitHub refuses it a push there and anything at all elsewhere.
fn mint_app_read_token(slug: &str) -> Result<Secret, String> {
    if !slug_is_nameable(slug) {
        return Err(format!("{slug:?} is not a repository"));
    }
    let (app_id, key_path) = app_credentials()?;
    let (jwt, id) = installation_of(slug, &app_id, &key_path)?;
    let mut body = only_this_repository(slug);
    body["permissions"] = serde_json::json!({ "contents": "read", "metadata": "read" });
    crate::github::installation_token(id, &jwt, &body)
        .map_err(|e| app_unreachable(slug, e, |e| e))?
        .get("token")
        .and_then(|v| v.as_str())
        .map(Secret::new)
        .ok_or_else(|| format!("GitHub returned no token for {slug}"))
}

/// A token request for `slug` alone: by GitHub's number for it once skein has learned that, so a name
/// another repository has taken gives no token, and by its name until then.
fn only_this_repository(slug: &str) -> serde_json::Value {
    match number_of(slug) {
        Some(id) => serde_json::json!({ "repository_ids": [id] }),
        None => {
            let name = slug.split_once('/').map_or(slug, |(_, name)| name);
            serde_json::json!({ "repositories": [name] })
        }
    }
}

fn mint_app_token_with(slug: &str, app_id: &str, key_path: &str) -> Result<Secret, String> {
    let (jwt, id) = installation_of(slug, app_id, key_path)?;

    // `issues: write` alongside `pull_requests: write`, because a comment on a PR is posted through
    // the *issues* endpoint — `POST /repos/{o}/{r}/issues/{n}/comments`. Without it `gh pr comment`
    // fails on a token that can already open the PR it cannot talk about, which reads as a bug.
    // `checks: read` and `actions: read` so an agent can see whether CI passed (`gh pr checks`, a
    // check run, a workflow run) instead of meeting a 403 (SKEIN-1344). Still nothing else: no
    // `administration`, no `members`, no `workflows`.
    //
    // **The two reads are asked for, and never the price of a push** (the owner's decision of
    // 2026-10-26). An App not granted them answers 422 to a token request that names them, so each
    // request that 422s is asked again with fewer, down to none, and the first token GitHub gives
    // is used. What was left out is recorded ([`note_app_reads`]) for the repo card and the
    // GitHub & keys status to name, and cleared by the next token minted with both.
    let mut last = String::new();
    for reads in [&APP_READS[..], &APP_READS[..1], &APP_READS[1..], &[]] {
        let mut permissions = serde_json::json!({
            "contents": "write",
            "pull_requests": "write",
            "issues": "write",
        });
        for (key, _) in reads {
            permissions[*key] = "read".into();
        }
        let mut body = only_this_repository(slug);
        body["permissions"] = permissions;
        match crate::github::installation_token(id, &jwt, &body) {
            Ok(token) => {
                let missing: Vec<&str> = APP_READS
                    .iter()
                    .filter(|r| !reads.contains(r))
                    .map(|(_, said)| *said)
                    .collect();
                if let Err(why) = note_app_reads(slug, &missing) {
                    eprintln!(
                        "skein: could not record what the GitHub App cannot read on {slug}: {why}"
                    );
                }
                return token
                    .get("token")
                    .and_then(|v| v.as_str())
                    .map(Secret::new)
                    .ok_or_else(|| format!("GitHub returned no token for {slug}"));
            }
            Err(why) if unprocessable(&why) && !reads.is_empty() => last = why,
            Err(why) => return Err(app_unreachable(slug, why, |why| why)),
        }
    }
    Err(last)
}

/// **GitHub failing to answer the App's mint is said as that, never as the App being absent**
/// (SKEIN-1859).
///
/// A connection that died is not a missing App, and saying it was would send the person to
/// reinstall an App that is installed and working. When [`crate::github::unreachable_for_now`]
/// reads `why` as GitHub not answering, the sentence says so; anything GitHub did answer goes to
/// `answered`, which words it for its own call. The outage sentence keeps `why` whole, so
/// `unreachable_for_now` still reads it as an outage further up ([`keeps_through`]). Whether the
/// box keeps a token is not said here: that depends on what it holds, which only [`refresh_tokens`]
/// knows.
fn app_unreachable(slug: &str, why: String, answered: impl FnOnce(String) -> String) -> String {
    if crate::github::unreachable_for_now(&why) {
        format!("GitHub could not be reached to mint {slug}'s App token ({why})")
    } else {
        answered(why)
    }
}

/// **Only GitHub's 404 says the App is not installed** (SKEIN-1864): the sentence for an
/// installation lookup GitHub answered and refused.
///
/// A 401 is GitHub turning down the App's own JWT, not a missing App, so it points at the App's key
/// rather than at installing an App that is installed; any other answer says only that GitHub would
/// not tell, with what it said. The status is read with [`crate::github::answered_status`], from
/// the sentence that module wrote.
fn lookup_refused(slug: &str, why: String) -> String {
    match crate::github::answered_status(&why) {
        Some(404) => format!("the App is not installed on {slug}: {why}"),
        Some(401) => format!(
            "GitHub refused the App's own credentials while looking up {slug} ({why}); the App's \
             key in Settings → GitHub identities may be wrong or replaced"
        ),
        _ => format!("GitHub would not say whether the App is installed on {slug} ({why})"),
    }
}

/// The read permissions an App-minted write token asks for beyond pushing, as GitHub names them in
/// a token request and as its settings page shows them (SKEIN-1344).
const APP_READS: [(&str, &str); 2] = [("checks", "Checks: read"), ("actions", "Actions: read")];

/// Whether `why` is [`crate::github`]'s sentence for a 422: the answer GitHub gives a token request
/// that names a permission the App was not granted.
fn unprocessable(why: &str) -> bool {
    crate::github::answered_status(why) == Some(422)
}

/// Where skein records, per repository, which of [`APP_READS`] the GitHub App could not be given a
/// token with. Host-only, beside the App's key, and describing the App rather than holding any of
/// its secrets.
fn app_reads_path() -> std::path::PathBuf {
    crate::state::home::github_app_reads(&crate::config::skein_home())
}

/// Record what the App could not read on `slug` at its last token, or clear it when nothing.
fn note_app_reads(slug: &str, missing: &[&str]) -> Result<(), String> {
    let key = slug.to_ascii_lowercase();
    let known = app_cannot_read();
    let now: Vec<String> = missing.iter().map(|m| m.to_string()).collect();
    if known.get(&key).cloned().unwrap_or_default() == now {
        return Ok(());
    }
    // Lossy: every entry is learned again at the App's next token for that repository, so a file
    // that will not parse holds nothing anybody would miss.
    crate::state::locks::update_json_lossy(
        &app_reads_path(),
        |all: &mut std::collections::BTreeMap<String, Vec<String>>| {
            match now.is_empty() {
                true => all.remove(&key),
                false => all.insert(key.clone(), now.clone()),
            };
            Ok(())
        },
    )
}

/// What the App could not read on `was` is what it cannot read on `now`, the name it has since.
pub(super) fn rename_app_reads(was: &str, now: &str) -> Result<(), String> {
    match app_cannot_read().get(&was.to_ascii_lowercase()) {
        None => Ok(()),
        Some(missing) => {
            let missing: Vec<&str> = missing.iter().map(String::as_str).collect();
            note_app_reads(now, &missing)?;
            note_app_reads(was, &[])
        }
    }
}

/// Each repository the GitHub App's last token for could not read, with the permissions to grant
/// it, by lowercased slug (SKEIN-1344). Empty when the App was granted both, or has minted nothing.
pub fn app_cannot_read() -> std::collections::BTreeMap<String, Vec<String>> {
    std::fs::read_to_string(app_reads_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Take every token out of a box's token directory.
///
/// The files, not the directory: the box's launcher creates it either way, and removing it under a
/// running box would leave the helper reading through a path that no longer exists. Nor the line
/// saying the box has no identity, which is no token and is [`place_identity_note`]'s.
fn discard_tokens(dir: &std::path::Path) -> Result<(), String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut failed = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path == crate::state::access::no_identity_path(dir) {
            continue;
        }
        let outcome = match path.is_dir() {
            true => std::fs::remove_dir_all(&path), // `read/`, one token per installation owner
            false => std::fs::remove_file(&path),
        };
        if let Err(e) = outcome {
            failed.push(format!("{}: {e}", path.display()));
        }
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "could not withdraw {}. skein tries again each time it refreshes the box's tokens, \
             which the server does every twenty minutes. Delete those files by hand to have them \
             gone sooner: until they go, the box can still use them",
            failed.join("; ")
        )),
    }
}

/// [`discard_tokens`] for a box that may hold none, as [`refresh_tokens`] answers: what could not
/// be removed, and one line in the host audit log when there was something to take. Such a box is
/// refreshed on every pass and has nothing on all but the first, so an empty directory says nothing.
fn withdraw_everything(box_name: &str, dir: &std::path::Path) -> Vec<String> {
    let had = std::fs::read_dir(dir)
        .map(|e| {
            e.flatten()
                .filter(|e| e.path() != crate::state::access::no_identity_path(dir))
                .count()
        })
        .unwrap_or(0);
    match discard_tokens(dir) {
        Err(e) => vec![e],
        Ok(()) => {
            if had > 0 {
                report(box_name, "push", &[], &["every repository".to_string()]);
            }
            Vec::new()
        }
    }
}

/// What box `box_name` should hold now, decided by the access noun from what was decided about it
/// and the tokens in its directory, `placed` ([`crate::state::access::reconcile`]). Reads files
/// alone, so it is asked again where an answer from before a call to GitHub may be old.
///
/// An archived repo's box keeps nothing (SKEIN-1667): its own repository's token, every granted
/// one, the read tokens and the reasons all go, and nothing is minted for it. Its grants stay on
/// record and are not served, so they run out on their own dates; unarchiving the repo makes
/// this false, and the box's next start places its tokens as any start does. Nothing is revoked
/// at GitHub: a token is shared by every box its identity covers, so a push the box had already
/// handed its token to finishes, and the next `git` or `gh` in it finds no file.
///
/// Nor does a box still running unscoped, as it was started before the fleet-wide scope was
/// removed (SKEIN-1643): it holds the account-wide credential until it restarts, and a token
/// left in its state directory would outlive the grant behind it. Nor a box of a repo the owner
/// said no identity acts for (SKEIN-2031), nor of one that
/// lives only on this machine and was given no identity (SKEIN-1660, SKEIN-1605): no token for
/// a repository of its own, since it has none on GitHub, none for a repository it was granted,
/// and no read token. One given an identity is served below as that identity: never a token of
/// its own repository (it has no slug), its grants to push only when the identity is in full, and
/// the identity's read tokens and its grants for reading only either way.
///
/// **`Err` when the box's repo cannot be told** (SKEIN-2174). It then has no repository of its own to
/// go by, and every token it was given for that one would read as one it should not hold.
fn plan_now(
    box_name: &str,
    placed: &crate::state::access::Tokens,
) -> Result<crate::state::access::Plan, String> {
    let own = box_repo_slug(box_name)?;
    let holds_none = box_repo_is_archived(box_name)
        || !box_takes_tokens(box_name)
        || box_goes_without_identity(box_name);
    let wanted = crate::state::access::Wanted {
        holds_none,
        own: &own,
        // A box given its identity for reading only is given write access to nothing, so a grant
        // it holds from when that identity was in full is not served, and its token goes.
        reads_only: !holds_none && box_reads_only(box_name),
    };
    // Every grant this box has on record, expired ones too: whether one is served is the noun's
    // to say, from its expiry.
    let on_record: Vec<Grant> = grants()
        .into_iter()
        .filter(|g| g.box_name == box_name)
        .collect();
    let now = chrono::Utc::now();
    Ok(crate::state::access::reconcile(
        &wanted, &on_record, placed, now,
    ))
}

/// Take out of box `box_name`'s token directory, `dir`, what [`plan_now`] says it should not hold,
/// asking GitHub nothing. The repositories it should hold a token for, `None` when it should hold
/// no token at all or that cannot be told, and what could not be done.
fn withdraw_unheld(
    box_name: &str,
    dir: &std::path::Path,
) -> (Option<crate::state::access::Tokens>, Vec<String>) {
    // The write tokens in the directory now, by repository. `read/`, `why/` and `app/` are each
    // pruned against their own list.
    let files: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    !["read", "why", "app", "identity"]
                        .iter()
                        .any(|d| e.file_name() == *d)
                })
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().replace("%2F", "/"),
                        e.path(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    // The read tokens for one repository each: every other one is named for an owner, or `_any`.
    let read: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(dir.join("read"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((slug_in(&e.file_name())?, e.path())))
        .collect();
    // A file named for a name the repository had before is that repository's still.
    let names = crate::state::github_names::read(&crate::config::skein_home());
    let named = |files: &[(String, std::path::PathBuf)]| -> Vec<String> {
        files.iter().map(|(slug, _)| names.present(slug)).collect()
    };
    let placed = crate::state::access::Tokens {
        push: named(&files),
        read: named(&read),
    };
    match plan_now(box_name, &placed) {
        // Everything goes, which is the largest withdrawal there is — so it is reported, and
        // only when there was something to take: such a box is refreshed on every pass and has
        // no tokens on all but the first.
        Ok(crate::state::access::Plan::WithdrawAll) => (None, withdraw_everything(box_name, dir)),
        Err(why) => (None, vec![keeps_what_it_has(box_name, &why)]),
        Ok(crate::state::access::Plan::Hold { hold, remove }) => {
            let take = |files: &[(String, std::path::PathBuf)], remove: &[String]| -> Vec<String> {
                files
                    .iter()
                    .filter(|(slug, _)| remove.contains(&names.present(slug)))
                    .filter(|(_, path)| std::fs::remove_file(path).is_ok())
                    .map(|(slug, _)| slug.clone())
                    .collect()
            };
            report(box_name, "push", &[], &take(&files, &remove.push));
            report(box_name, "read", &[], &take(&read, &remove.read));
            (Some(hold), Vec::new())
        }
    }
}

/// **Take out of box `box_name`, now and asking GitHub nothing, every token it may not have**: one for a
/// repository it is no longer given, and a stored one that skein no longer has. For a decision that has
/// to hold before a refresh, which waits for GitHub, comes to this box. What could not be done.
///
/// A refresh under way is not waited for: it looks again before it writes.
pub fn withdraw_now(box_name: &str) -> Vec<String> {
    let Some(name) = crate::util::Name::new(box_name) else {
        return vec![crate::util::box_name_refusal(box_name)];
    };
    let home = crate::config::skein_home();
    let dir = box_tokens_dir(&name);
    if let Some(why) = linked_away(box_name, &dir) {
        return vec![why];
    }
    let (_, mut problems) = withdraw_unheld(box_name, &dir);
    let mut withdrawn = Vec::new();
    for rel in crate::ghbroker::book::files_under(&dir) {
        let path = dir.join(&rel);
        let file = rel.to_string_lossy().replace("%2F", "/");
        let of_the_app = match rel.strip_prefix("read").map(|one| slug_in(one.as_os_str())) {
            Ok(Some(slug)) => app_minted_to_read(&dir, &slug).is_file(),
            Ok(None) => file != "read/_any",
            Err(_) => app_minted(&dir, &file).is_file(),
        };
        let forgotten = !of_the_app
            && path != crate::state::access::no_identity_path(&dir)
            && crate::ghbroker::book::token_behind(&home, &name, &path)
                .is_some_and(|token| !still_stored(&token));
        if !forgotten {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => withdrawn.push(file),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => problems.push(format!("{file}: could not withdraw the token: {e}")),
        }
    }
    report(box_name, "push", &[], &withdrawn);
    problems.extend(crate::ghbroker::book::sweep(&home, &name));
    problems
}

/// What is said of box `box_name` while its repo cannot be told, `why`: no token is given and none
/// taken out, a grant ended meanwhile included.
fn keeps_what_it_has(box_name: &str, why: &str) -> String {
    format!(
        "{why}, so skein cannot tell what {box_name} may reach: it keeps the GitHub tokens it has, \
         ones withdrawn since included, until that file reads again"
    )
}

/// The repository a file is named for, `<owner>%2F<name>`, or `None` when it is named for none.
fn slug_in(file: &std::ffi::OsStr) -> Option<String> {
    let name = file.to_string_lossy();
    name.contains("%2F").then(|| name.replace("%2F", "/"))
}

/// Why nothing is written or removed at `dir`, box `box_name`'s token directory: it is a link.
///
/// **Not through a link** (docs/decisions/a-box-is-covered-not-enumerated.md, R8). `create_dir_all` follows a symlink at this path, and so
/// does the one inside `crate::secret::write` — so a `git-tokens` that is a link to somewhere
/// else is a directory the host creates through and places credentials in. The write itself is
/// already safe: `crate::secret::write` renames into place, and `rename` replaces a link rather
/// than following it. The directory is the half this check is for.
///
/// An ordinary box cannot make one — 4a binds its state read-only in its own namespace — which
/// is exactly why finding one means something is wrong rather than something is missing, and why
/// this refuses and names the path instead of repairing it. A privileged box may see every box's
/// files, deliberately; the resize archive and anything that ever wrote outside the cover are
/// the other ways.
///
/// **Before the unscoped check, not after.** The unscoped path does not write — it DELETES, every
/// file in the directory — and through a link that is skein emptying a directory somebody else
/// chose. The dangerous half of this site is the half that looks like cleanup.
fn linked_away(box_name: &str, dir: &std::path::Path) -> Option<String> {
    std::fs::symlink_metadata(dir)
        .is_ok_and(|how| how.file_type().is_symlink())
        .then(|| {
            format!(
                "{}: this box's token directory is a symbolic link, so placing a credential in it \
                 would write somewhere skein did not choose. Nothing was written. Remove the link \
                 and let {box_name} start again.",
                dir.display()
            )
        })
}

/// Name each file in box `name`'s token directory `dir` as the repository it is for is spelled in
/// `want` now. GitHub's names are one whatever their case, so a file in another case is that
/// repository's: beside one placed under the new spelling it would be a second token that nothing
/// refreshes or withdraws.
fn spell_as_wanted(
    home: &std::path::Path,
    name: &crate::util::Name,
    dir: &std::path::Path,
    want: &crate::state::access::Tokens,
    names: &crate::state::github_names::Names,
) -> Vec<String> {
    let mut problems = Vec::new();
    for (under, want) in [
        ("", &want.push),
        ("app", &want.push),
        ("why", &want.push),
        ("read", &want.read),
        ("app/read", &want.read),
        ("why/read", &want.read),
    ] {
        let there = dir.join(under);
        // Listed rather than asked about: on a disk that takes no notice of case, each spelling
        // answers for the other.
        let listed: Vec<String> = std::fs::read_dir(&there)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| slug_in(&e.file_name()).is_some())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let before = want.iter().flat_map(|slug| names.before(slug));
        for slug in want.iter().cloned().chain(before) {
            let wanted = slug.replace('/', "%2F");
            let other = |file: &&String| **file != wanted && file.eq_ignore_ascii_case(&wanted);
            let mut placed = listed.contains(&wanted);
            for file in listed.iter().filter(other) {
                let (from, to) = (there.join(file), there.join(&wanted));
                let done = match placed {
                    true => crate::secret::forget(&from),
                    false => crate::ghbroker::book::rename(home, name, &from, &to),
                };
                placed = true;
                if let Err(e) = done {
                    problems.push(format!("{slug}: {}: {e}", from.display()));
                }
            }
        }
    }
    problems
}

/// Put the tokens a box may hold into its state directory, and take away the ones it may not.
///
/// Called on the server's tick, well inside the hour an installation token lives. Both halves matter
/// and the second more than the first: minting is how a grant starts working, but **removing** is
/// how a revoked or expired one stops. A refresher that only added would leave the last token it
/// wrote valid for up to an hour after the grant behind it was withdrawn.
///
/// Errors are per-repository and collected rather than propagated. One repo the App is not installed
/// on must not stop a box's own token being placed — that failure mode would take a box from
/// "cannot push to one repo" to "cannot push at all", which is the same outage the switch exists to
/// avoid causing.
///
/// A repository GitHub says has another name now is followed there, and the box refreshed again.
pub fn refresh_tokens(box_name: &str) -> Vec<String> {
    let problems = refresh_once(box_name);
    match follow_moved(box_name, &problems) {
        true => refresh_once(box_name),
        false => problems,
    }
}

fn refresh_once(box_name: &str) -> Vec<String> {
    // The token directory is joined onto the name, so the name is checked before anything is
    // written under it (SKEIN-1841).
    let Some(name) = crate::util::Name::new(box_name) else {
        return vec![crate::util::box_name_refusal(box_name)];
    };
    let name = &name;
    // The home, for the GitHub broker's half of a box's tokens (`crate::ghbroker::book`), which
    // reads the box's token directory and its own `private/ghbroker/` both.
    let home = crate::config::skein_home();
    // Before anything beside the tokens is touched either: the notes on why one is missing.
    if let Err(why) = box_repo_slug(box_name) {
        return vec![keeps_what_it_has(box_name, &why)];
    }
    let mut problems = Vec::new();
    // What changed about what this box can reach, for the host audit log (docs/decisions/the-warden-is-a-separate-host-service.md, R6). **Changes
    // only**: this runs on a cadence and rewrites every token as it rotates, so reporting each
    // write would be a line a minute per box and a log nobody reads. A credential arriving and a
    // credential being taken away are the two things worth a permanent record.
    let mut granted: Vec<String> = Vec::new();
    let mut withdrawn: Vec<String> = Vec::new();
    let dir = box_tokens_dir(name);

    if let Some(why) = linked_away(box_name, &dir) {
        return vec![why];
    }

    // **One refresh of a box at a time** (SKEIN-2069). Two at once each read what was decided, ask
    // GitHub for seconds, then write: one that began before a revoke, or before a stored token was
    // forgotten, put the token back after the refresh that followed the decision had taken it out.
    // Each now reads what was decided only once it has the box to itself, and every decision is
    // followed by one. Across processes, as `skein start` refreshes too.
    //
    // What the box may no longer hold is taken out before the wait, since the refresh ahead may be
    // waiting on GitHub, and that one looks again before it writes (`write` below). Whatever this
    // could not take out is met again, and said, once the lock is held.
    withdraw_unheld(box_name, &dir);
    let _turn = match crate::state::locks::take(&crate::state::locks::box_tokens(&home, name)) {
        Ok(held) => Some(held),
        // Gone on without: a full disk must not be what keeps a token in a box.
        Err(e) => {
            problems.push(format!(
                "could not wait for another refresh of this box: {e}"
            ));
            None
        }
    };
    if let Some(why) = linked_away(box_name, &dir) {
        return vec![why];
    }

    // Whose the box is cannot be read: what it holds stays unless it was taken back by something
    // skein can read ([`still_given`]), and nothing new is placed.
    let unread = box_identity_unread(box_name);
    // Not said to an archived repo's box or an unscoped one, whose missing tokens have another cause.
    let note = (!box_repo_is_archived(box_name) && box_takes_tokens(box_name))
        .then(|| no_identity_note(box_name))
        .flatten();
    if let Err(e) = place_identity_note(&dir, note.as_deref()) {
        problems.push(format!("could not tell the box it has no identity: {e}"));
    }
    // Before minting, so a revoke takes effect even if GitHub is unreachable this tick.
    let (want, unfinished) = withdraw_unheld(box_name, &dir);
    problems.extend(unfinished);
    let Some(want) = want else {
        problems.extend(crate::ghbroker::book::sweep(&home, name));
        return problems;
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return vec![format!("{}: {e}", dir.display())];
    }

    // A reason left for a repository this box no longer wants goes with it, so a revoked grant does
    // not leave git explaining why a token it should not want is missing. The same for the record
    // that a token came from the App ([`app_minted`]).
    let names = crate::state::github_names::read(&home);
    problems.extend(spell_as_wanted(&home, name, &dir, &want, &names));
    let why_dir = dir.join("why");
    let app_dir = dir.join("app");
    for (kept_beside, want) in [
        (&why_dir, &want.push),
        (&app_dir, &want.push),
        (&why_dir.join("read"), &want.read),
        (&app_dir.join("read"), &want.read),
    ] {
        for entry in std::fs::read_dir(kept_beside)
            .into_iter()
            .flatten()
            .flatten()
        {
            let kept = slug_in(&entry.file_name())
                .is_none_or(|slug| want.iter().any(|w| same_repo(w, &names.present(&slug))));
            if !kept {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    // **What the box is told when a granted repository gets no token**: `problems` is read only by
    // the server log, and git alone would tell a box granted access that it had no token and to ask
    // for access it already has. So the reason goes in the box's own token directory, which it
    // reads and cannot write, and the credential helper says it. Not for the box's own repository:
    // that one was never asked for, and its failure is the fleet's setup, which the cockpit already
    // shows.
    let own_slug = box_repo_slug(box_name).unwrap_or_default();
    let explain = |path: &std::path::Path, why: Option<&str>| -> Result<(), String> {
        match why {
            None => match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(format!("{}: {e}", path.display()))
                }
                _ => Ok(()),
            },
            Some(why) => {
                let beside = path.parent().unwrap_or(&why_dir);
                std::fs::create_dir_all(beside).map_err(|e| e.to_string())?;
                let line = why.replace('\n', " ");
                crate::util::write_atomic(path, beside, format!("{line}\n").as_bytes())
            }
        }
    };

    // 0600 is not a boundary *between boxes* — they share a uid — and this does not pretend
    // otherwise. It keeps the token out of anything that walks the tree without meaning to, and out
    // of the reach of anything on the host running as another user. The ordering that makes that
    // true is `crate::secret::write`'s, which is the only writer of a credential file in the crate.
    //
    // **Or a placeholder, for a box whose "GitHub through the broker" switch is on** (SKEIN-2002,
    // `crate::ghbroker::on_for`): the token goes under `private/ghbroker/`, which no box reads, and
    // the box's file holds a placeholder the broker swaps back at GitHub's door. Decided by the
    // switch and not by whether the broker answers this second, so a broker that is down fails the
    // box's GitHub requests rather than putting the tokens back in it. Asked once a refresh, so one
    // refresh never mixes the two; a box with the switch off is given its tokens as before.
    //
    // **And only once the box runs behind the broker** (SKEIN-2024, `ghbroker::places_placeholders`):
    // the switch applies from the box's next whole start, and until its launcher has given it the
    // broker's route, its requests go straight to GitHub, where a placeholder is refused. Going by
    // the switch alone, turning it on made every running box's next refresh break its `gh` and its
    // pushes, an agent-only restart did not mend it, and nothing said why.
    let brokered = crate::ghbroker::places_placeholders(&home, name.as_str());
    // **Only while the box may still hold it.** GitHub took seconds to give it, and one withdrawn
    // meanwhile is not put back. The answer is whether it was written.
    let write = |to: Placing, path: &std::path::Path, token: &Secret| -> Result<bool, String> {
        let among = |held: &[String], slug: &str| held.iter().any(|h| same_repo(h, slug));
        let held = match (plan_now(box_name, &Default::default()), to) {
            (Ok(crate::state::access::Plan::WithdrawAll) | Err(_), _) => false,
            (_, Placing::Identitys) => true,
            (Ok(crate::state::access::Plan::Hold { hold, .. }), Placing::Push(slug)) => {
                among(&hold.push, slug)
            }
            (Ok(crate::state::access::Plan::Hold { hold, .. }), Placing::Read(slug)) => {
                among(&hold.read, slug)
            }
        };
        if !held {
            return Ok(false);
        }
        let parent = path.parent().unwrap_or(&dir).to_path_buf();
        std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
        match brokered {
            true => crate::ghbroker::book::place(&home, name, path, token),
            false => crate::secret::write_for_box(path, token),
        }
        .map(|()| true)
    };

    for slug in &want.push {
        let path = std::path::PathBuf::from(token_file(name, slug));
        // Whether this box already had a credential for this repo. A token is rewritten on every
        // refresh — App tokens last an hour — so writing one is not an event. Being given one for a
        // repo it did not have is.
        let had = path.exists();
        // By the identity that may serve this box for it: a granted repository stays within the
        // box's own identity (SKEIN-1638), so a grant made before that rule, or one whose
        // repositories have changed identity since, is not served by another identity's token.
        let minted = grant_identity(box_name, slug).and_then(|whose| mint_token_as(slug, &whose));
        let from_app = app_minted(&dir, slug);
        // A token kept through GitHub being out of reach (SKEIN-1496) is a token the box still
        // has, so it is not told why it has none.
        let given =
            unread && minted.is_err() && still_given(&home, name, &path, from_app.is_file());
        let kept = given || matches!(&minted, Err(e) if keeps_through(e, &from_app));
        let why = match &minted {
            Err(e) if !kept && !same_repo(slug, &own_slug) => {
                Some(token_blocker(box_name, slug).unwrap_or(e.clone()))
            }
            _ => None,
        };
        let reason = std::path::PathBuf::from(token_reason_file(name, slug));
        if let Err(e) = explain(&reason, why.as_deref()) {
            problems.push(format!(
                "{slug}: could not tell the box why it has no token: {e}"
            ));
        }
        match minted {
            // The record of where the token came from moves with it, ordered so that a failure
            // between the two steps leaves no record rather than a wrong one: an App token is
            // written before its record, and a stored token only once the App's record is gone. A
            // missing record withdraws on the next failed mint (SKEIN-1496); a stale one
            // beside a stored token would keep that token through an outage after Forget.
            Ok((token, how)) => {
                let record = match how {
                    Minted::App => None,
                    Minted::Token { .. } => match std::fs::remove_file(&from_app) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Some(format!(
                            "{slug}: {}: {e}; the stored token was not placed beside it",
                            from_app.display()
                        )),
                        _ => None,
                    },
                };
                if let Some(e) = record {
                    problems.push(e);
                    continue;
                }
                // Forgotten since it was read, while GitHub was asked about the App's.
                if how != Minted::App && !still_stored(&token) {
                    continue;
                }
                match write(Placing::Push(slug), &path, &token) {
                    Err(e) => problems.push(format!("{slug}: {e}")),
                    Ok(false) => {}
                    Ok(true) => {
                        if !had {
                            granted.push(slug.clone());
                        }
                        if how == Minted::App {
                            if let Err(e) = write_app_record(&from_app) {
                                problems.push(format!("{slug}: {e}"));
                            }
                        }
                    }
                }
            }
            // The old token goes when a new one cannot be had, and this is the whole of revocation
            // for a stored PAT. Forgetting a credential leaves the repo still *wanted* — it is the
            // box's own — so the prune above does not touch it, and leaving the file because the
            // mint failed meant "Forget" reported success while every box kept pushing with the
            // token its owner had just withdrawn. A stored PAT does not expire on its own, so
            // nothing else would ever have taken it away.
            //
            // Failing closed is the right direction here: the cost is a box that cannot push until
            // its credential is fixed, and it can ask. The cost the other way is a live credential
            // its owner believes is gone.
            //
            // **Except an App token while GitHub cannot be reached** (SKEIN-1496): a network blip
            // or a rate limit must not take a working token away until the next tick. See
            // [`keeps_through`] for why that one is safe to keep and nothing else is.
            // **And except while the identities cannot be read**: that no token could be chosen says
            // nothing about whether this one was withdrawn.
            Err(e) if given => {
                problems.push(format!("{slug}: {e}; the box keeps the token it has"))
            }
            Err(e) if kept => problems.push(format!(
                "{slug}: {e}; the box keeps the App token it has, which GitHub expires within the \
                 hour on its own, and skein tries again at the next refresh"
            )),
            Err(e) => {
                problems.push(format!("{slug}: {e}"));
                let _ = std::fs::remove_file(&from_app);
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        withdrawn.push(slug.clone());
                        problems.push(format!(
                            "{slug}: the token this box was holding has been withdrawn"
                        ))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        problems.push(format!("{slug}: could not withdraw the old token: {e}"))
                    }
                }
            }
        }
    }

    // **And beside each, the same token under every name its repository had before**, while GitHub
    // sends that name on to it. git asks for a token by the name in the address it was given, and a
    // clone, a submodule or a command under way in the box may have the old one.
    let under_former = |slug: &str, reads: bool| -> Vec<String> {
        let mut problems = Vec::new();
        let (tokens, record): (_, fn(&std::path::Path, &str) -> std::path::PathBuf) = match reads {
            true => (dir.join("read"), app_minted_to_read),
            false => (dir.clone(), app_minted),
        };
        let path = crate::state::access::token_path(&tokens, slug);
        for was in names.before(slug) {
            let beside = crate::state::access::token_path(&tokens, &was);
            let done = match crate::ghbroker::book::token_behind(&home, name, &path) {
                None => crate::secret::forget(&record(&dir, &was))
                    .and_then(|()| crate::secret::forget(&beside)),
                Some(token) => {
                    let from_app = record(&dir, slug).is_file();
                    let to = match reads {
                        true => Placing::Read(slug),
                        false => Placing::Push(slug),
                    };
                    let cleared = match from_app {
                        true => Ok(()),
                        false => crate::secret::forget(&record(&dir, &was)),
                    };
                    cleared
                        .and_then(|()| write(to, &beside, &token))
                        .and_then(|written| match (written && from_app, modified(&path)) {
                            (true, Some(at)) => {
                                set_modified(&beside, at)?;
                                write_app_record(&record(&dir, &was))
                            }
                            _ => Ok(()),
                        })
                }
            };
            if let Err(e) = done {
                problems.push(format!("{slug}, by its name before, {was}: {e}"));
            }
        }
        problems
    };
    for slug in &want.push {
        problems.extend(under_former(slug, false));
    }

    // Reads: one token per installation, keyed by the owner it belongs to, plus the optional PAT.
    //
    // Failing to mint a read token is reported and never fatal. Reads degrade to what a box can
    // get with no credential of its own, which still covers every public repository — a box with
    // no read token is working with less, not broken, and must not lose the write token it already
    // has over it. (Degrade, not fail closed: see the module note on SKEIN-548 for why "no read
    // token" is not the same as "cannot read".)
    //
    // **Only the read credentials of the box's own identity** (SKEIN-1601): the App's read tokens
    // when its identity holds the App, the read-only token when it holds that. Whatever it does not
    // hold is pruned below like any other read file no longer wanted.
    //
    // **An App's read token stays while GitHub cannot be reached**, as its write token does
    // ([`keeps_through`], SKEIN-2069): the one for an owner whose mint got no answer, and every
    // owner's when the installations could not be listed. `out_of_reach` is whose, `None` for all.
    // Only one still inside its hour, and never one GitHub answered about.
    let mut out_of_reach: Vec<Option<String>> = Vec::new();
    let keeps = "; a read token the App gave this box stays until GitHub expires it";
    let read_dir = dir.join("read");
    let mut want_read: Vec<String> = Vec::new();
    let reads = box_reads(box_name);
    if reads.app && app_credentials().is_ok() {
        match installations() {
            Ok(found) => {
                for (id, owner) in found {
                    // The owner becomes a filename, so a login that could climb out of the directory
                    // is skipped rather than trusted because GitHub is unlikely to send one.
                    if owner.is_empty() || owner.contains('/') || owner.contains("..") {
                        continue;
                    }
                    match mint_read_token(id) {
                        Ok(token) => {
                            match write(Placing::Identitys, &read_dir.join(&owner), &token) {
                                Ok(_) => want_read.push(owner),
                                Err(e) => problems.push(format!("read {owner}: {e}")),
                            }
                        }
                        Err(e) if crate::github::unreachable_for_now(&e) => {
                            problems.push(format!("read {owner}: {e}{keeps}"));
                            out_of_reach.push(Some(owner));
                        }
                        Err(e) => problems.push(format!("read {owner}: {e}")),
                    }
                }
            }
            Err(e) if crate::github::unreachable_for_now(&e) => {
                problems.push(format!("listing installations: {e}{keeps}"));
                out_of_reach.push(None);
            }
            Err(e) => problems.push(format!("listing installations: {e}")),
        }
    }
    // Read here, just before it is placed, so one forgotten meanwhile is not.
    if let Some(pat) = read_pat().filter(|_| reads.read_token) {
        match write(Placing::Identitys, &read_dir.join("_any"), &pat) {
            Ok(_) => want_read.push("_any".into()),
            Err(e) => problems.push(format!("read token: {e}")),
        }
    }
    if let Ok(entries) = std::fs::read_dir(&read_dir) {
        for entry in entries.flatten() {
            // One for a single repository is a grant's, not the identity's, and is seen to below.
            if slug_in(&entry.file_name()).is_some() {
                continue;
            }
            let file = entry.file_name().to_string_lossy().into_owned();
            let from_app = file != "_any";
            let unasked = from_app
                && out_of_reach
                    .iter()
                    .any(|whose| whose.as_ref().is_none_or(|owner| *owner == file));
            let kept = (unread || unasked) && still_given(&home, name, &entry.path(), from_app);
            if !want_read.contains(&file) && !kept {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    report(box_name, "push", &granted, &withdrawn);

    // **What the box may read and not push to**, last, once every other token it holds is in place:
    // whether one of those can push there is asked of the ones it has now ([`token_to_read`]).
    let (mut granted, mut withdrawn) = (Vec::new(), Vec::new());
    let held = match want.read.is_empty() {
        true => Vec::new(),
        false => stored_tokens_held(&home, name, &dir),
    };
    for slug in &want.read {
        let path = read_token_file(name, slug);
        let from_app = app_minted_to_read(&dir, slug);
        let placed = crate::ghbroker::book::token_behind(&home, name, &path)
            .filter(|_| still_given(&home, name, &path, from_app.is_file()));
        let found = match grant_identity_for(box_name, slug, true) {
            Ok(whose) => {
                let placed = placed.as_ref().map(|token| (token, from_app.is_file()));
                token_to_read(slug, &whose, &held, placed)
            }
            Err(e) if unread && placed.is_some() => ToRead::Keep(e),
            Err(e) => ToRead::None(format!("{e}.")),
        };
        let reason = crate::state::access::read_reason_path(&dir, slug);
        let why = match &found {
            ToRead::None(why) => Some(why.as_str()),
            _ => None,
        };
        if let Err(e) = explain(&reason, why) {
            problems.push(format!(
                "{slug}: could not tell the box why it cannot read it: {e}"
            ));
        }
        match found {
            // The App's record goes before a stored token is placed and comes after an App's, as
            // for a token to push.
            ToRead::Place {
                token,
                from_app: of_the_app,
            } => {
                if !of_the_app {
                    if let Err(e) = crate::secret::forget(&from_app) {
                        problems.push(format!("{slug}: {e}; the stored token was not placed"));
                        continue;
                    }
                    if !still_stored(&token) {
                        continue;
                    }
                }
                match write(Placing::Read(slug), &path, &token) {
                    Err(e) => problems.push(format!("{slug}: {e}")),
                    Ok(false) => {}
                    Ok(true) => {
                        if placed.is_none() {
                            granted.push(slug.clone());
                        }
                        if of_the_app {
                            if let Err(e) = write_app_record(&from_app) {
                                problems.push(format!("{slug}: {e}"));
                            }
                        }
                    }
                }
            }
            ToRead::Keep(why) => problems.push(format!(
                "{slug}: {why}; the box keeps the token it has for reading it"
            )),
            ToRead::None(why) => {
                problems.push(format!("{slug}, for reading only: {why}"));
                let _ = std::fs::remove_file(&from_app);
                match std::fs::remove_file(&path) {
                    Ok(()) => withdrawn.push(slug.clone()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => problems.push(format!(
                        "{slug}: could not withdraw the token for reading it: {e}"
                    )),
                }
            }
        }
    }
    report(box_name, "read", &granted, &withdrawn);
    for slug in &want.read {
        problems.extend(under_former(slug, true));
    }
    // A token kept while GitHub is out of reach was not written above, and may be in the kind the
    // box's last route took.
    problems.extend(fit_held(&home, name, &dir, brokered));
    // The broker's copies of tokens whose files are gone or hold a token again, removed so none
    // outlives the file it stood behind.
    problems.extend(crate::ghbroker::book::sweep(&home, name));
    problems
}

/// What a refresh places a token for.
enum Placing<'a> {
    /// To push to this repository.
    Push(&'a str),
    /// To read this repository and not push to it, by a grant for that.
    Read(&'a str),
    /// The box's identity's own read tokens, which no grant is behind.
    Identitys,
}

/// Every stored token box `name` holds for something other than a repository it may only read, with
/// the repository it pushes to with it, or `None` for its identity's read-only token. Not an App's, which
/// GitHub holds to the repository or to the reading it was minted for.
fn stored_tokens_held(
    home: &std::path::Path,
    name: &crate::util::Name,
    dir: &std::path::Path,
) -> Vec<(Option<String>, Secret)> {
    crate::ghbroker::book::files_under(dir)
        .into_iter()
        .filter_map(|rel| {
            let what = match rel.strip_prefix("read") {
                Ok(file) if file == std::path::Path::new("_any") => None,
                Ok(_) => return None,
                Err(_) => {
                    let slug = slug_in(rel.as_os_str())?;
                    // The same token as is under the name the repository has now.
                    if app_minted(dir, &slug).is_file() || present_name(&slug) != slug {
                        return None;
                    }
                    Some(slug)
                }
            };
            Some((
                what,
                crate::ghbroker::book::token_behind(home, name, &dir.join(rel))?,
            ))
        })
        .collect()
}

/// **Put what box `box_name` holds already in the kind the route it is on takes** (SKEIN-2116): its
/// tokens, or placeholders for them ([`crate::ghbroker::places_placeholders`]). For a box somebody is
/// waiting at a terminal to have opened again: nothing is asked of GitHub, and a refresh of this box
/// that is under way is not waited for. The refresh that follows does the rest.
///
/// It gives a box nothing [`refresh_tokens`] would not. What the box may no longer hold goes first,
/// and a placeholder becomes the token behind it only where the box's identity would be given that
/// token for that file now ([`gives_now`]). Any other is left as it is, worth nothing off the
/// broker's route. An App's token keeps its age, which is what says when GitHub expires it.
pub fn fit_tokens_to_route(box_name: &str) -> Vec<String> {
    let Some(name) = crate::util::Name::new(box_name) else {
        return vec![crate::util::box_name_refusal(box_name)];
    };
    let name = &name;
    let home = crate::config::skein_home();
    let dir = box_tokens_dir(name);
    if let Some(why) = linked_away(box_name, &dir) {
        return vec![why];
    }
    let lock = crate::state::locks::box_tokens(&home, name);
    let _turn = match crate::state::locks::take_within(&lock, std::time::Duration::ZERO) {
        Ok(Some(held)) => held,
        Ok(None) => return Vec::new(),
        Err(e) => return vec![format!("could not look at the tokens this box holds: {e}")],
    };
    let brokered = crate::ghbroker::places_placeholders(&home, name.as_str());
    let mut problems = fit_held(&home, name, &dir, brokered);
    problems.extend(crate::ghbroker::book::sweep(&home, name));
    problems
}

/// Put each token in box `name`'s token directory `dir` in the kind it takes now, a placeholder when
/// `brokered`: [`fit_tokens_to_route`], with the box's tokens already locked.
fn fit_held(
    home: &std::path::Path,
    name: &crate::util::Name,
    dir: &std::path::Path,
    brokered: bool,
) -> Vec<String> {
    let (_, mut problems) = withdraw_unheld(name, dir);
    for rel in crate::ghbroker::book::files_under(dir) {
        let path = dir.join(&rel);
        if path == crate::state::access::no_identity_path(dir) {
            continue;
        }
        let Ok(held) = std::fs::read_to_string(&path) else {
            continue;
        };
        if crate::ghbroker::book::is_placeholder(held.trim()) == brokered {
            continue;
        }
        let Some(token) = crate::ghbroker::book::token_behind(home, name, &path) else {
            continue;
        };
        if !brokered && !gives_now(home, name, dir, &rel, &token) {
            continue;
        }
        let since = modified(&path);
        let done = match brokered {
            true => crate::ghbroker::book::place(home, name, &path, &token),
            false => crate::secret::write_for_box(&path, &token),
        }
        .and_then(|()| since.map_or(Ok(()), |at| set_modified(&path, at)));
        if let Err(e) = done {
            problems.push(format!("{}: {e}", rel.display()));
        }
    }
    problems
}

/// Whether a refresh would give box `name` the token `held` at `rel` in its token directory `dir`,
/// as far as this machine can say without asking GitHub: by the box's identity as it is now, and
/// for an App's token, while GitHub still takes it.
fn gives_now(
    home: &std::path::Path,
    name: &crate::util::Name,
    dir: &std::path::Path,
    rel: &std::path::Path,
    held: &Secret,
) -> bool {
    let of_the_app = || still_given(home, name, &dir.join(rel), true);
    let reads = box_reads(name);
    let file = rel.to_string_lossy();
    match file.strip_prefix("read/") {
        Some("_any") => reads.read_token && read_pat().is_some_and(|pat| pat.is(held)),
        Some(one) if one.contains("%2F") => {
            let slug = one.replace("%2F", "/");
            let now = present_name(&slug);
            grant_identity_for(name, &now, true).is_ok_and(|whose| {
                match app_minted_to_read(dir, &slug).is_file() {
                    true => whose.owns_app() && of_the_app(),
                    false => tokens_to_read(&now, &whose)
                        .iter()
                        .any(|(_, _, token)| token.is(held)),
                }
            })
        }
        Some(_) => reads.app && of_the_app(),
        None => {
            let slug = file.replace("%2F", "/");
            let now = present_name(&slug);
            grant_identity(name, &now).is_ok_and(|whose| match app_minted(dir, &slug).is_file() {
                true => whose.owns_app() && of_the_app(),
                false => credential_of(&now, &whose).is_some_and(|(_, token)| token.is(held)),
            })
        }
    }
}

fn modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

fn set_modified(path: &std::path::Path, at: std::time::SystemTime) -> Result<(), String> {
    std::fs::File::open(path)
        .and_then(|file| file.set_modified(at))
        .map_err(|e| format!("its age could not be kept: {e}"))
}

/// **Whether a failed mint leaves the token a box already holds in place** (SKEIN-1496): only
/// when GitHub failed to answer ([`crate::github::unreachable_for_now`]) AND the token placed was
/// minted by the GitHub App, by the record `from_app` ([`app_minted`]).
///
/// Both halves are needed. The first alone would keep a forgotten stored token: on an identity that
/// owns the App, a repository the App is not installed on is served the stored token, and once that
/// is forgotten the mint fails with the App's error, which is transient if GitHub happened to be
/// unreachable on that tick — so Forget would leave the token in every box. A stored token does not
/// expire on its own, so the file going is its whole revocation, and it must go whatever the error.
/// GitHub saying the repository has another name now says nothing against the token either: it is
/// for that same repository, and skein follows the name ([`super::names`]).
/// An installation token is the one kind GitHub itself expires within the hour, so keeping it
/// through an outage can extend nothing past that hour.
fn keeps_through(why: &str, from_app: &std::path::Path) -> bool {
    (crate::github::unreachable_for_now(why) || crate::github::has_moved(why)) && from_app.is_file()
}

/// Whether the token at `path` in box `name`'s directory is still one skein gives out, asked while
/// the identities that chose it cannot be read, or GitHub cannot be reached for an App's read token. One the App minted (`from_app`) is, until GitHub
/// expires it. A stored one is while its own file is still there, so forgetting a token takes it
/// from every box in this state too. A stored token that cannot be read either is not one that was
/// forgotten.
fn still_given(
    home: &std::path::Path,
    name: &crate::util::Name,
    path: &std::path::Path,
    from_app: bool,
) -> bool {
    use crate::state::access::{observe_token, Token, APP_TOKEN_LIFE};
    if from_app {
        return matches!(
            observe_token(path, Some(APP_TOKEN_LIFE)),
            Token::Placed { expires: Some(at) } if at > chrono::Utc::now()
        );
    }
    crate::ghbroker::book::token_behind(home, name, path).is_some_and(|held| still_stored(&held))
}

/// Whether skein still has `held` among the tokens stored in it. One that cannot be read may be it.
fn still_stored(held: &Secret) -> bool {
    let stored = match std::fs::read_dir(credential_tokens_dir()) {
        Ok(entries) => entries.flatten().map(|e| e.path()).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return true,
    };
    stored
        .into_iter()
        .chain([read_pat_path()])
        .any(|file| match crate::secret::read(&file) {
            Ok(Some(token)) => token.is(held),
            Ok(None) => false,
            Err(_) => true,
        })
}

/// Where refresh records that the token it placed for `slug` was minted by the App: an empty file
/// under `app/` in the token directory, beside `why/`. Read by the host only. The box can see it
/// and cannot write it (its token directory is bound read-only), and it holds no token bytes.
fn app_minted(dir: &std::path::Path, slug: &str) -> std::path::PathBuf {
    dir.join("app").join(slug.replace('/', "%2F"))
}

/// [`app_minted`] for the token the box reads `slug` with by a grant for reading only.
fn app_minted_to_read(dir: &std::path::Path, slug: &str) -> std::path::PathBuf {
    dir.join("app").join("read").join(slug.replace('/', "%2F"))
}

fn write_app_record(path: &std::path::Path) -> Result<(), String> {
    let parent = path.parent().unwrap_or(path);
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    crate::util::write_atomic(path, parent, b"")
}

/// What changed about what a box can `push` to or `read`, into the log skein does not own (docs/decisions/the-warden-is-a-separate-host-service.md, R6).
///
/// **Silent when nothing changed**, which is most refreshes: a rotation is not an event, and a log
/// that recorded one per box per hour would be a log nobody reads at the moment they need to.
///
/// Reported after the files moved, so the entry describes what is on disk rather than what was
/// intended. Two entries rather than one when both happened, because "granted" and "withdrawn" are
/// answers to different questions and somebody grepping for one should not have to parse the other.
fn report(box_name: &str, access: &str, granted: &[String], withdrawn: &[String]) {
    for (what, which) in [("granted", granted), ("withdrew", withdrawn)] {
        if which.is_empty() {
            continue;
        }
        crate::warden_client::reported(
            &format!("git-tokens-{box_name}"),
            &format!("{what} a box {access} credentials"),
            &format!("{box_name}: {}", which.join(", ")),
        );
    }
}

/// Every account or org this App is installed on, as `(installation id, owner login)`.
///
/// One installation per account, so an App on your personal account and on an org is two of them —
/// and an installation token belongs to exactly one. That is why reads are keyed by owner rather
/// than held as a single token: there is no such thing as one token spanning both.
pub fn installations() -> Result<Vec<(i64, String)>, String> {
    let (app_id, key_path) = app_credentials()?;
    let jwt = sign_jwt(
        &jwt_claim(&app_id, chrono::Utc::now().timestamp()),
        &key_path,
    )?;
    let list = crate::github::get_json("/app/installations", &jwt)?;
    Ok(list
        .as_array()
        .map(|v| v.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|i| {
            let id = i.get("id")?.as_i64()?;
            let login = i.get("account")?.get("login")?.as_str()?.to_string();
            Some((id, login))
        })
        .collect())
}

/// A read-only token covering everything one installation reaches.
///
/// The difference from [`mint_token`] is a single field: no `repositories`, so the token is not
/// restricted to one repo. That is the whole of "read any repo you installed the App on" — the
/// installation list *is* the control, maintained in one place and live, so adding a repo there
/// makes it readable with nothing to re-mint and no second credential to keep in step.
///
/// Read-only by construction, not by convention: `contents: read` is the strongest thing in it.
pub fn mint_read_token(installation: i64) -> Result<Secret, String> {
    let (app_id, key_path) = app_credentials()?;
    let jwt = sign_jwt(
        &jwt_claim(&app_id, chrono::Utc::now().timestamp()),
        &key_path,
    )?;
    let body = serde_json::json!({
        "permissions": { "contents": "read", "metadata": "read" },
    });
    let token = crate::github::installation_token(installation, &jwt, &body)?;
    token
        .get("token")
        .and_then(|v| v.as_str())
        .map(Secret::new)
        .ok_or_else(|| format!("GitHub returned no read token for installation {installation}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitgate::testkit::*;

    /// A GitHub App installation for `a/one` that grants every permission but those named in
    /// `ungranted`: a token request naming one of them is answered 422, as GitHub answers it, and
    /// any other gets a token spelling which reads it carries. Hands back the base URL and each
    /// token request's permissions, in order.
    fn app_installation(
        ungranted: &'static [&'static str],
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>) {
        use std::io::{Read as _, Write as _};
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                // The whole request: headers, then as much body as they say there is.
                let (head, body) = loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).into_owned();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let want = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        if body.len() >= want || n == 0 {
                            break (head.to_string(), body.to_string());
                        }
                    } else if n == 0 {
                        break (text, String::new());
                    }
                };
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let (status, reply) = if path == "/repos/a/one/installation" {
                    (200, r#"{"id":7}"#.to_string())
                } else if path == "/repos/d/four/installation" {
                    // GitHub's answer to a JWT it does not accept (SKEIN-1864).
                    (401, r#"{"message":"Bad credentials"}"#.to_string())
                } else if path == "/repos/e/five/installation" {
                    (
                        403,
                        r#"{"message":"Resource not accessible by integration"}"#.to_string(),
                    )
                } else if path == "/app/installations" {
                    (200, r#"[{"id":7,"account":{"login":"a"}}]"#.to_string())
                } else if path == "/app/installations/7/access_tokens" {
                    let asked: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                    let perms: Vec<String> = asked["permissions"]
                        .as_object()
                        .map(|m| m.keys().cloned().collect())
                        .unwrap_or_default();
                    seen.lock().unwrap().push(perms.clone());
                    if perms.iter().any(|p| ungranted.contains(&p.as_str())) {
                        (
                            422,
                            r#"{"message":"The permissions requested are not granted to this installation."}"#
                                .to_string(),
                        )
                    } else {
                        let reads: Vec<&str> = ["checks", "actions"]
                            .into_iter()
                            .filter(|r| perms.iter().any(|p| p == r))
                            .collect();
                        (
                            200,
                            format!(r#"{{"token":"skein-test-app[{}]"}}"#, reads.join(",")),
                        )
                    }
                } else {
                    (404, r#"{"message":"Not Found"}"#.to_string())
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: \
                         {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .as_bytes(),
                );
            }
        });
        (format!("http://127.0.0.1:{port}"), asked)
    }

    /// **An App-minted write token asks for Checks: read and Actions: read, and an App not granted
    /// them still mints one that pushes, and says which to grant** (SKEIN-1344, the owner's
    /// decision of 2026-10-26).
    ///
    /// What would make it fail: the reads not requested (the first token carries none, and the
    /// first request names neither); a 422 returned as the mint's failure, which takes pushing
    /// away (`expect` panics); a retry that drops both reads when one would do (the token carries
    /// no `checks`); nothing recorded for the repo card (`app_cannot_read` empty); or a record
    /// kept after the App is granted both.
    #[test]
    fn an_app_without_ci_reads_still_mints_and_says_which_to_grant() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let key = home.join("app.pem");
        let made = Command::new("openssl")
            .args(["genrsa", "-out"])
            .arg(&key)
            .arg("2048")
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        std::fs::write(
            crate::state::home::config(&home),
            serde_json::json!({ "github_app_id": "123", "github_app_key": key }).to_string(),
        )
        .unwrap();

        let (api, asked) = app_installation(&[]);
        env.set("SKEIN_GITHUB_API", &api);
        let token = mint_token("a/one").expect("an App granted everything did not mint");
        assert_eq!(token.expose(), "skein-test-app[checks,actions]");
        assert_eq!(asked.lock().unwrap().len(), 1, "asked more than once");
        assert!(app_cannot_read().is_empty());

        let (api, asked) = app_installation(&["actions"]);
        env.set("SKEIN_GITHUB_API", &api);
        let token = mint_token("a/one").expect("an App without Actions: read stopped minting");
        assert_eq!(token.expose(), "skein-test-app[checks]");
        assert_eq!(asked.lock().unwrap().len(), 2);
        assert_eq!(
            app_cannot_read().get("a/one"),
            Some(&vec!["Actions: read".to_string()])
        );

        let (api, _) = app_installation(&["checks", "actions"]);
        env.set("SKEIN_GITHUB_API", &api);
        let token = mint_token("a/one").expect("an App without either read stopped minting");
        assert_eq!(token.expose(), "skein-test-app[]");
        assert_eq!(
            app_cannot_read().get("a/one"),
            Some(&vec![
                "Checks: read".to_string(),
                "Actions: read".to_string()
            ])
        );

        // Granted both on GitHub: the next token clears the flag.
        let (api, _) = app_installation(&[]);
        env.set("SKEIN_GITHUB_API", &api);
        mint_token("a/one").unwrap();
        assert!(app_cannot_read().is_empty(), "{:?}", app_cannot_read());
    }

    /// A configured GitHub App with a real throwaway key (openssl), answering through
    /// [`app_installation`]: installed on `a/one` only, GitHub refusing the lookup with 401 for
    /// `d/four` and 403 for `e/five`, and every other repository "not installed" (404). The fake
    /// GitHub's address is set as `SKEIN_GITHUB_API`.
    fn fake_app(home: &std::path::Path, env: &mut crate::testutil::EnvPins) {
        let key = home.join("app.pem");
        let made = Command::new("openssl")
            .args(["genrsa", "-out"])
            .arg(&key)
            .arg("2048")
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let mut config = crate::config::load_config();
        config.github_app_id = "123".into();
        config.github_app_key = key.to_string_lossy().into_owned();
        crate::config::save_config(&config).unwrap();
        let (api, _) = app_installation(&[]);
        env.set("SKEIN_GITHUB_API", &api);
    }

    /// One identity for [`identities_and_repos`]: id, name, its tokens with their ticks, and
    /// whether it owns the App.
    type FakeIdentity<'a> = (&'a str, &'a str, &'a [(&'a str, &'a [&'a str])], bool);

    /// `identities.json` as given, each token's (fake) secret in its file, and each repository
    /// registered under the identity named beside it.
    fn identities_and_repos(identities: &[FakeIdentity], repos: &[(&str, &str)]) {
        let mut file = Identities::default();
        std::fs::create_dir_all(crate::config::private_dir().join("github-pats")).unwrap();
        for (id, name, tokens, owns_app) in identities {
            let mut credentials: Vec<WriteCredential> = tokens
                .iter()
                .map(|(cid, ticks)| {
                    crate::secret::write(
                        &credential_token_path(cid),
                        &Secret::new(format!("skein-test-pat-{cid}")),
                    )
                    .unwrap();
                    WriteCredential {
                        id: cid.to_string(),
                        label: cid.to_string(),
                        repos: ticks.iter().map(|t| t.to_string()).collect(),
                        ..Default::default()
                    }
                })
                .collect();
            if *owns_app {
                credentials.push(WriteCredential {
                    id: APP_CREDENTIAL_ID.into(),
                    label: "GitHub App 123".into(),
                    kind: CredentialKind::App,
                    ..Default::default()
                });
            }
            file.identities.push(Identity {
                id: id.to_string(),
                name: name.to_string(),
                credentials,
                ..Default::default()
            });
        }
        std::fs::write(
            crate::state::home::identities(&crate::config::skein_home()),
            serde_json::to_string(&file).unwrap(),
        )
        .unwrap();
        let registered: Vec<crate::repos::Repo> = repos
            .iter()
            .map(|(slug, identity)| crate::repos::Repo {
                id: slug.replace('/', "-"),
                source: format!("https://github.com/{slug}.git"),
                identity: Some(identity.to_string()),
                ..Default::default()
            })
            .collect();
        crate::repos::save_repos(&registered).unwrap();
    }

    /// **Inside an identity that has both, the App goes before the token, and the token is the
    /// fallback — visibly** (SKEIN-1600, the owner's decision of 2026-12-09).
    ///
    /// What fails it: the stored token first gives `a/one` the token instead of the App's token;
    /// ignoring the repository's identity does the same (an unassigned repository puts the stored
    /// token first); taking the fallback away turns `b/two`, where the App is not
    /// installed, into an error; and a fallback that says nothing leaves `app_failed` empty and
    /// the credential check without the App's reason.
    #[test]
    fn inside_an_identity_the_app_goes_before_its_token_and_the_token_is_the_fallback() {
        let (_lock, home, mut env) = fresh_home();
        fake_app(&home, &mut env);
        identities_and_repos(
            &[("me", "Personal", &[("me-tok", &["a/one", "b/two"])], true)],
            &[("a/one", "me"), ("b/two", "me"), ("c/three", "me")],
        );

        let (token, from) = mint_token_from("a/one").expect("the App did not mint for a/one");
        assert_eq!(
            (token.expose(), &from),
            ("skein-test-app[checks,actions]", &Minted::App),
            "the App is installed on a/one and goes before the token ticked for it"
        );

        let (token, from) = mint_token_from("b/two").expect("no fallback to the ticked token");
        assert_eq!(token.expose(), "skein-test-pat-me-tok");
        let Minted::Token {
            credential,
            app_failed,
        } = from
        else {
            panic!("b/two was not served by its token: {from:?}");
        };
        assert_eq!(credential.id, "me-tok");
        let why = app_failed.expect("the fallback did not say the App failed");
        assert!(why.contains("not installed on b/two"), "{why}");

        // And the credential check says so, rather than reporting a healthy token alone.
        let checked = probe_credentials().unwrap();
        let b = checked.iter().find(|p| p.repo == "b/two").unwrap();
        assert!(
            b.detail.contains("the GitHub App could not") && b.detail.contains("b/two"),
            "{b:?}"
        );
        let a = checked.iter().find(|p| p.repo == "a/one").unwrap();
        assert!(a.ok && a.detail.contains("GitHub App"), "{a:?}");

        // No token to fall back to: the App's failure is the error, and it names the identity.
        let why = mint_token_from("c/three").unwrap_err();
        assert!(
            why.contains("not installed on c/three") && why.contains("Personal"),
            "{why}"
        );
    }

    /// **A repository GitHub says the App is not on is told to install it** (SKEIN-1859): the
    /// install sentence is kept for GitHub's own 404, and nothing in it speaks of an outage.
    ///
    /// What fails it: reading every failure of the installation lookup as GitHub out of reach,
    /// or swapping the two branches of [`app_unreachable`].
    #[test]
    fn a_repository_the_app_is_not_on_gets_the_install_sentence() {
        let (_lock, home, mut env) = fresh_home();
        fake_app(&home, &mut env);
        identities_and_repos(&[("me", "Personal", &[], true)], &[("c/three", "me")]);
        let why = mint_token_from("c/three").unwrap_err();
        if !crate::testutil::pinned_refusal(
            &why,
            &["the App is not installed on c/three: GitHub", "404"],
            &[crate::testutil::NO_CURL],
            "a repository the App is not on gets the install sentence",
        ) {
            return;
        }
        assert!(
            why.starts_with("the App is not installed on c/three: GitHub")
                && why.contains("404")
                && !why.contains("could not be reached"),
            "{why}"
        );
    }

    /// **GitHub turning down the App's own JWT points at the App's key, not at installing it**
    /// (SKEIN-1864). The lookup's 401 is about the App's credentials, and says nothing about
    /// whether it is on the repository.
    ///
    /// What fails it: wording every refused lookup as "not installed".
    #[test]
    fn a_refused_app_key_gets_the_credentials_sentence() {
        let (_lock, home, mut env) = fresh_home();
        fake_app(&home, &mut env);
        identities_and_repos(&[("me", "Personal", &[], true)], &[("d/four", "me")]);
        let why = mint_token_from("d/four").unwrap_err();
        if !crate::testutil::pinned_refusal(
            &why,
            &[
                "GitHub refused the App's own credentials while looking up d/four (",
                "401",
            ],
            &[crate::testutil::NO_CURL],
            "a refused App key gets the credentials sentence",
        ) {
            return;
        }
        assert!(
            why.starts_with("GitHub refused the App's own credentials while looking up d/four (")
                && why.contains("401")
                && why.contains("Settings → GitHub identities")
                && !why.contains("not installed"),
            "{why}"
        );
    }

    /// **Any other refusal says GitHub would not tell, never that the App is absent**
    /// (SKEIN-1864): a 403 on the lookup is not GitHub saying the App is not there.
    ///
    /// What fails it: wording every refused lookup as "not installed" again, or reading every
    /// non-404 as the App's key being wrong.
    #[test]
    fn another_refused_lookup_says_github_would_not_say() {
        let (_lock, home, mut env) = fresh_home();
        fake_app(&home, &mut env);
        identities_and_repos(&[("me", "Personal", &[], true)], &[("e/five", "me")]);
        let why = mint_token_from("e/five").unwrap_err();
        if !crate::testutil::pinned_refusal(
            &why,
            &[
                "GitHub would not say whether the App is installed on e/five (",
                "403",
            ],
            &[crate::testutil::NO_CURL],
            "another refused lookup says GitHub would not say",
        ) {
            return;
        }
        assert!(
            why.starts_with("GitHub would not say whether the App is installed on e/five (")
                && why.contains("403")
                && !why.contains("not installed")
                && !why.contains("credentials"),
            "{why}"
        );
    }

    /// **A dying connection is said as GitHub out of reach, never as the App being absent**
    /// (SKEIN-1859). The connection dies on a repository the App is installed on, so telling the
    /// person to install it would be wrong.
    ///
    /// What fails it: wrapping the outage in the install sentence, or
    /// swapping the two branches of [`app_unreachable`]; and an outage sentence that drops why,
    /// which refresh would then read as an answer and withdraw the box's App token on.
    #[test]
    fn a_dying_connection_gets_the_outage_sentence() {
        let (_lock, home, mut env) = fresh_home();
        fake_app(&home, &mut env);
        identities_and_repos(&[("me", "Personal", &[], true)], &[("a/one", "me")]);
        // Nothing listens here, so the installation lookup fails as a connection that died.
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        let why = mint_token_from("a/one").unwrap_err();
        assert!(
            why.starts_with("GitHub could not be reached to mint a/one's App token (")
                && crate::github::connection_died(&why)
                && !why.contains("not installed"),
            "{why}"
        );
        assert!(crate::github::unreachable_for_now(&why), "{why}");
    }

    /// **A repository is served only by its own identity's credentials** (SKEIN-1600;
    /// one-identity.md: "a call about a repository of identity A never carries a credential of
    /// identity B").
    ///
    /// `a/one` belongs to Work, which has a token ticked for it; Personal, earlier in the file, has
    /// both a token ticked for `a/one` and the App installed on it. What fails it: ignoring the
    /// identity hands `a/one` Personal's token (first in the file) and `w/two` Personal's token
    /// where Work has none; trying any App before an identity's tokens hands `a/one` Personal's
    /// App; and a repository whose identity is gone being served by whoever has a tick.
    #[test]
    fn a_repo_is_served_only_by_its_own_identitys_credentials() {
        let (_lock, home, mut env) = fresh_home();
        fake_app(&home, &mut env);
        identities_and_repos(
            &[
                (
                    "me",
                    "Personal",
                    &[("me-tok", &["a/one", "w/two", "x/gone"])],
                    true,
                ),
                ("work", "Work", &[("work-tok", &["a/one"])], false),
            ],
            &[("a/one", "work"), ("w/two", "work"), ("x/gone", "nobody")],
        );

        let (token, from) = mint_token_from("a/one").expect("Work's token was not used");
        assert_eq!(token.expose(), "skein-test-pat-work-tok");
        assert!(
            matches!(&from, Minted::Token { credential, app_failed: None } if credential.id == "work-tok"),
            "{from:?}"
        );
        assert_eq!(credential_for("a/one").unwrap().0.id, "work-tok");

        assert!(
            credential_for("w/two").is_none(),
            "Personal's token served Work's repo"
        );
        let why = mint_token_from("w/two").unwrap_err();
        assert!(
            why.contains("Work") && why.contains("no token ticked"),
            "{why}"
        );
        let blocked =
            token_blocker("w-two-main", "w/two").expect("a grant for w/two would be approved");
        assert!(blocked.contains("Work"), "{blocked}");

        assert!(credential_for("x/gone").is_none());
        let why = mint_token_from("x/gone").unwrap_err();
        assert!(why.contains("nobody") && why.contains("no longer"), "{why}");
        assert!(token_blocker("nobox", "x/gone").is_some());
    }

    /// Standard base64 with padding, for the `Authorization: Basic` header git's push endpoint is
    /// sent: [`b64url`]'s alphabet with the two characters it changes put back.
    fn base64(bytes: &[u8]) -> String {
        let mut out = b64url(bytes).replace('-', "+").replace('_', "/");
        while !out.len().is_multiple_of(4) {
            out.push('=');
        }
        out
    }

    /// A GitHub that answers the two questions [`choose_identity`] asks: whether the App is
    /// installed on a repository (`installed`), and whether a token may push to one, at git's push
    /// endpoint (`pushes`, as `(slug, token)`; any other pair is a 403). Anything else is a 404.
    fn reach_github(
        installed: &'static [&'static str],
        pushes: &'static [(&'static str, &'static str)],
    ) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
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
                let url = asked.split_whitespace().nth(1).unwrap_or("/");
                let path = url.split('?').next().unwrap_or("").to_string();
                let auth = asked
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                    .map(|l| l[14..].trim().to_string())
                    .unwrap_or_default();
                let not_found = r#"{"message":"Not Found"}"#;
                let (status, body) = if let Some(slug) = path
                    .strip_prefix("/repos/")
                    .and_then(|p| p.strip_suffix("/installation"))
                {
                    match installed.contains(&slug) {
                        true => (200, r#"{"id":7}"#),
                        false => (404, not_found),
                    }
                } else if let Some(slug) = path
                    .strip_prefix('/')
                    .and_then(|p| p.strip_suffix(".git/info/refs"))
                {
                    let lets_in = pushes.iter().any(|(s, t)| {
                        *s == slug
                            && auth
                                == format!(
                                    "Basic {}",
                                    base64(format!("x-access-token:{t}").as_bytes())
                                )
                    });
                    match lets_in {
                        true => (200, ""),
                        false => (403, ""),
                    }
                } else {
                    (404, not_found)
                };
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

    /// **A repository added with no identity is given the one identity that reaches it, more than
    /// one is a question, and none — or a GitHub that will not answer — is said** (SKEIN-1638; the
    /// owner's decision D: "picked automatically from which identity can reach it; asked only when
    /// two can").
    ///
    /// Each identity reaches by a different road: Personal holds only the App, installed on
    /// `a/one`; Work has a token ticked for `w/job` and `both/x`, and GitHub lets it push to
    /// `c/asked` though nothing ticks it there; Spare was measured to reach `m/measured`. What
    /// fails it: not asking the App (`a/one` is undecided); ignoring ticks, measured reach, or the
    /// push endpoint (`w/job`, `m/measured`, `c/asked`); choosing the first that reaches when two
    /// do (`both/x`); and choosing on one reach while another identity could not be asked.
    #[test]
    fn a_repo_added_with_no_identity_is_given_the_one_that_reaches_it_and_two_are_asked() {
        let (_lock, home, mut env) = fresh_home();
        fake_app(&home, &mut env);
        env.set(
            "SKEIN_GITHUB_API",
            reach_github(
                &["a/one", "both/x"],
                &[("c/asked", "skein-test-pat-work-tok")],
            ),
        );
        identities_and_repos(
            &[
                ("me", "Personal", &[], true),
                ("work", "Work", &[("work-tok", &["w/job", "both/x"])], false),
                ("spare", "Spare", &[("spare-tok", &["s/own"])], false),
            ],
            &[],
        );
        update_identities(|ids| {
            for c in ids
                .identities
                .iter_mut()
                .flat_map(|i| i.credentials.iter_mut())
            {
                if c.id == "spare-tok" {
                    c.reaches_more = vec!["m/measured".into()];
                }
            }
            Ok(())
        })
        .unwrap();

        for (slug, chosen, road) in [
            ("a/one", "me", "the App installed on it"),
            ("w/job", "work", "a token ticked for it"),
            ("m/measured", "spare", "a token measured to push there"),
            ("c/asked", "work", "a token GitHub lets push there"),
        ] {
            assert_eq!(
                choose_identity(slug),
                IdentityChoice::One(chosen.into()),
                "{slug} was not given the identity reaching it by {road}"
            );
        }

        match choose_identity("both/x") {
            IdentityChoice::Several { ids, why } => {
                assert_eq!(ids, ["me", "work"]);
                assert!(
                    why.contains("Personal and Work") && why.contains("both/x"),
                    "{why}"
                );
            }
            other => panic!("two identities reach both/x and one was chosen: {other:?}"),
        }
        match choose_identity("n/none") {
            IdentityChoice::Undecided(why) => assert!(
                why.contains("none of your GitHub identities") && why.contains("n/none"),
                "{why}"
            ),
            other => panic!("nothing reaches n/none: {other:?}"),
        }

        // GitHub out of reach: Work's tick still answers, but Personal's App and Spare's token
        // could not be asked, so one reach is not "exactly one".
        // Port 1 refuses, and nothing in a test can take it (SKEIN-1963): a number bound and
        // dropped was back in the ephemeral range, for a sibling's server to answer on.
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        match choose_identity("w/job") {
            IdentityChoice::Undecided(why) => assert!(
                why.contains("Work can reach w/job") && why.contains("could not ask"),
                "{why}"
            ),
            other => panic!("chosen while two identities could not be asked: {other:?}"),
        }
    }

    /// **The question goes to the owner as a row of the Inbox and a warning on the scope check, and
    /// goes once it is answered** (SKEIN-1638, SKEIN-2031).
    ///
    /// What fails it: the scope check not reading [`identity_questions`] (the line does not ask), or
    /// calling the question a fault; choosing a token on the repo's card not clearing the question (it stays asked).
    #[test]
    fn two_identities_reaching_a_repo_ask_the_owner_until_it_is_given_one() {
        let (_lock, _home, _env) = fresh_home();
        identities_and_repos(
            &[
                ("me", "Personal", &[("me-tok", &["p/mine"])], false),
                ("work", "Work", &[("work-tok", &["w/job"])], false),
            ],
            &[],
        );
        let asked = "Personal and Work can each reach both/x, so skein did not choose";
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "x".into(),
            source: "https://github.com/both/x.git".into(),
            identity_candidates: vec!["me".into(), "work".into()],
            identity_note: asked.into(),
            ..Default::default()
        }])
        .unwrap();

        let line = crate::health::git_scope_health();
        assert!(
            !line.is_fault() && line.detail.contains(asked) && line.fix.contains("No identity"),
            "the owner is not asked: {line:?}"
        );

        // Answered on its card: a token of its own, which records its identity.
        store_repo_token("both/x", "skein-test-pat-x").unwrap();
        let repo = crate::repos::load_repos().unwrap().remove(0);
        assert!(repo.identity.is_some(), "{repo:?}");
        assert!(
            repo.identity_candidates.is_empty() && repo.identity_note.is_empty(),
            "the answered question stayed on the repo: {repo:?}"
        );
        assert!(identity_questions().is_empty());
        assert!(!crate::health::git_scope_health().detail.contains(asked));
    }

    /// **A GitHub repository with no identity is a question in the Inbox, because its boxes now get
    /// nothing** (SKEIN-1643; the owner's decision of 2026-12-10). A repository nobody reaches, or
    /// one registered before identities and never assigned, is asked about as well as one two
    /// identities reach.
    ///
    /// What fails it: `identity_questions` asking only when several identities reach a repository,
    /// (the first assertion: nothing is asked about `o/lone`); asking about a repository
    /// with no GitHub remote, which no identity could ever act for (`local` is asked about too).
    #[test]
    fn a_github_repo_with_no_identity_is_asked_about_and_a_local_one_is_not() {
        let (_lock, home, _env) = fresh_home();
        identities_and_repos(
            &[("me", "Personal", &[("me-tok", &["p/mine"])], false)],
            &[],
        );
        // Registered by path, with no mirror: no remote anywhere, so no GitHub repository.
        let work = (home.as_ref() as &std::path::Path).join("code/local");
        crate::repos::save_repos(&[
            crate::repos::Repo {
                id: "lone".into(),
                source: "https://github.com/o/lone.git".into(),
                ..Default::default()
            },
            crate::repos::Repo {
                id: "local".into(),
                source: work.to_string_lossy().into_owned(),
                ..Default::default()
            },
        ])
        .unwrap();

        let asked = identity_questions();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert!(
            asked[0].repo == "lone" && asked[0].says == "No GitHub identity is chosen for lone",
            "{asked:?}"
        );
        let line = crate::health::git_scope_health();
        assert!(
            !line.is_fault()
                && line
                    .detail
                    .contains("No GitHub identity is chosen for lone"),
            "the owner is not asked, or is told of a fault: {line:?}"
        );
        assert!(
            line.if_declined.contains("cannot push") && line.fix.contains("or No identity"),
            "it does not say what is lost and both choices: {line:?}"
        );
    }

    /// **A write grant stays within the box's own identity** (SKEIN-1638; decision D: "write
    /// access to another repo (C3) stays within one identity").
    ///
    /// A box of `p/mine` acts as Personal. `w/two` is Work's; `u/theirs` is in no identity and
    /// only Work has a token ticked for it; `u/both` is in no identity and both have, Work's first
    /// in the file. What fails it: the target's identity deciding alone (a grant to `w/two` or
    /// `u/theirs` passes, as Work has a token for each); the refusal not naming both identities;
    /// the "tick it on a token" step offered for a refusal no token fixes; the refresher minting a
    /// granted repository by the target's identity (`u/both` gets Work's token, and a grant to
    /// `w/two` recorded before the rule gets one at all).
    #[test]
    fn a_write_grant_is_refused_when_the_boxs_identity_cannot_reach_the_repo() {
        let (_lock, _home, _env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        let _crossing = crate::place::seam::expecting(&[]);
        identities_and_repos(
            &[
                (
                    "work",
                    "Work",
                    &[("work-tok", &["w/two", "u/theirs", "u/both"])],
                    false,
                ),
                (
                    "me",
                    "Personal",
                    &[("me-tok", &["p/mine", "u/both"])],
                    false,
                ),
            ],
            &[("p/mine", "me"), ("w/two", "work")],
        );
        let asked = |repo: &str, id: &str| Request {
            id: id.into(),
            box_name: "p-mine".into(),
            repo: repo.into(),
            state: "pending".into(),
            ..Default::default()
        };

        for target in ["w/two", "u/theirs"] {
            let why = token_blocker("p-mine", target)
                .unwrap_or_else(|| panic!("a box of Personal may be granted {target}"));
            assert!(
                why.contains("Personal") && why.contains("Work"),
                "{target}: {why}"
            );
        }
        let said = decide(&filed(&asked("w/two", "20261210-100505-1")), true, None)
            .expect_err("a grant to another identity's repository was recorded");
        assert!(
            said.contains("p-mine")
                && said.contains("w/two")
                && said.contains("Personal")
                && said.contains("Work"),
            "{said}"
        );
        assert!(!said.contains("Tick w/two on a token"), "{said}");
        assert!(grants().is_empty(), "{:?}", grants());
        assert_eq!(token_blocker("p-mine", "u/both"), None);

        // Served by the box's identity: Personal's token for u/both, never Work's.
        record(&asked("u/both", "20261210-100505-2"), Some(24)).unwrap();
        // And a grant to w/two recorded before the rule is not served at all.
        record(&asked("w/two", "20261210-100505-3"), Some(24)).unwrap();
        refresh_tokens("p-mine");
        let placed = |slug: &str| {
            crate::secret::read(std::path::Path::new(&token_file(
                &crate::util::Name::new("p-mine").unwrap(),
                slug,
            )))
            .ok()
            .flatten()
            .map(|t| t.expose().to_string())
        };
        assert_eq!(placed("u/both").as_deref(), Some("skein-test-pat-me-tok"));
        assert_eq!(placed("p/mine").as_deref(), Some("skein-test-pat-me-tok"));
        assert_eq!(
            placed("w/two"),
            None,
            "Work's token was placed in a box of Personal"
        );
        let reason = std::fs::read_to_string(token_reason_file(
            &crate::util::Name::new("p-mine").unwrap(),
            "w/two",
        ))
        .unwrap();
        assert!(reason.contains("Work"), "{reason}");
    }

    /// **A box is given only its own identity's read credentials, and commits as that identity**
    /// (SKEIN-1601; one-identity.md: "a box acts as one identity only").
    ///
    /// Personal holds the App and the read-only token; Work holds only a token for its own
    /// repository. What fails it: placing every read credential in every box hands `w-two-main`
    /// Personal's App read token and read token; a prune that keeps a read file its identity no
    /// longer holds leaves `_any` in `a-one-main` after the read token moves to Work; giving a box
    /// of a repository in no identity any reads at all (the owner's decision of 2026-12-10,
    /// SKEIN-1643) hands `u-free-main` both; and a committer chosen without the identity leaves
    /// `a-one-main` committing as the fleet's default, or lets the identity outrank a box's own
    /// choice.
    #[test]
    fn a_box_reads_and_commits_only_as_its_own_identity() {
        let (_lock, home, mut env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        fake_app(&home, &mut env);
        identities_and_repos(
            &[
                ("me", "Personal", &[("me-tok", &["a/one"])], true),
                ("work", "Work", &[("work-tok", &["w/two"])], false),
            ],
            &[("a/one", "me"), ("w/two", "work"), ("u/free", "")],
        );
        crate::secret::write(
            &crate::config::private_dir().join("github-read-token"),
            &Secret::new("skein-test-pat-read"),
        )
        .unwrap();
        let read_token = || WriteCredential {
            id: READ_CREDENTIAL_ID.into(),
            label: "read-only token".into(),
            reads_only: true,
            ..Default::default()
        };
        let mut file = load_identities().unwrap();
        file.identities[0].commit_name = "Pat Personal".into();
        file.identities[0].commit_email = "pat@personal.example".into();
        file.identities[0].credentials.push(read_token());
        let write_file = |file: &Identities| {
            std::fs::write(
                crate::state::home::identities(&crate::config::skein_home()),
                serde_json::to_string(file).unwrap(),
            )
            .unwrap()
        };
        write_file(&file);
        // This host's git config, which a box whose identity has no committer falls back to.
        let gitconfig = crate::state::home::gitconfig(&crate::config::skein_home());
        std::fs::write(
            &gitconfig,
            "[user]\n\tname = Host\n\temail = host@example.com\n",
        )
        .unwrap();
        // Handed to the one `git` that reads it, never set for the process: there, every other
        // test's `git` read it while this one ran, and `env_lock` holds off only the tests that
        // take it (SKEIN-1865).
        let git_env: &[(&str, &std::path::Path)] = &[("GIT_CONFIG_GLOBAL", &gitconfig)];

        let read = |box_name: &str, which: &str| {
            let dir = box_tokens_dir(&crate::util::Name::new(box_name).unwrap()).join("read");
            crate::secret::read(&dir.join(which))
                .ok()
                .flatten()
                .map(|t| t.expose().to_string())
        };
        for b in ["a-one-main", "w-two-main", "u-free-main"] {
            refresh_tokens(b);
        }
        assert_eq!(read("a-one-main", "a").as_deref(), Some("skein-test-app[]"));
        assert_eq!(
            read("a-one-main", "_any").as_deref(),
            Some("skein-test-pat-read")
        );
        assert_eq!(
            read("w-two-main", "a"),
            None,
            "a box of Work was given Personal's App read token"
        );
        assert_eq!(
            read("w-two-main", "_any"),
            None,
            "a box of Work was given Personal's read token"
        );
        assert!(
            std::path::Path::new(&token_file(
                &crate::util::Name::new("w-two-main").unwrap(),
                "w/two"
            ))
            .exists(),
            "Work's box lost its own write token"
        );
        assert_eq!(
            read("u-free-main", "a"),
            None,
            "a box of a repository in no identity was given the App's read token"
        );
        assert_eq!(
            read("u-free-main", "_any"),
            None,
            "a box of a repository in no identity was given the read-only token"
        );
        assert!(
            !std::path::Path::new(&token_file(
                &crate::util::Name::new("u-free-main").unwrap(),
                "u/free"
            ))
            .exists(),
            "a box of a repository in no identity was given a write token"
        );

        // The read token moves to Work: it follows, and the box of Personal loses it.
        file.identities[0]
            .credentials
            .retain(|c| c.id != READ_CREDENTIAL_ID);
        file.identities[1].credentials.push(read_token());
        write_file(&file);
        refresh_tokens("a-one-main");
        refresh_tokens("w-two-main");
        assert_eq!(
            read("a-one-main", "_any"),
            None,
            "a read token Personal no longer holds stayed in its box"
        );
        assert_eq!(
            read("w-two-main", "_any").as_deref(),
            Some("skein-test-pat-read")
        );
        assert_eq!(read("w-two-main", "a"), None);

        // The committer: the identity's, under the box's own choice, over this host's git config.
        assert_eq!(
            crate::fleet::box_identity_with(
                &crate::util::Name::new("a-one-main").unwrap(),
                git_env
            ),
            ("Pat Personal".into(), "pat@personal.example".into()),
            "a box of Personal does not commit as Personal"
        );
        assert_eq!(
            crate::fleet::box_identity_with(
                &crate::util::Name::new("w-two-main").unwrap(),
                git_env
            ),
            ("Host".into(), "host@example.com".into()),
            "an identity with no committer of its own is this host's git config"
        );
        crate::fleet::set_box_identity(
            &crate::util::Name::new("a-one-main").unwrap(),
            Some(("Client A", "a@client.example")),
        )
        .unwrap();
        assert_eq!(
            crate::fleet::box_identity_with(
                &crate::util::Name::new("a-one-main").unwrap(),
                git_env
            ),
            ("Client A".into(), "a@client.example".into()),
            "the identity outranked the box's own choice"
        );
    }

    /// **A box whose "GitHub through the broker" switch is on is placed a placeholder and never the
    /// token, and the box beside it with the switch off is placed the token** (SKEIN-2002); the
    /// broker resolves the placeholder to that token, **even while nothing answers on the broker's
    /// port**: a broker that is down is a box whose GitHub requests fail, not one handed its tokens.
    /// Fails if `refresh_tokens` goes by anything but the box's own switch (`ghbroker::on_for`)
    /// and the route its launcher gave it (`ghbroker::routed`, SKEIN-2024): the fleet's listen
    /// file, or the broker answering.
    #[test]
    fn a_box_with_the_broker_switch_on_is_placed_a_placeholder_and_one_beside_it_the_token() {
        let (_lock, home, _env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "worker".into(),
            source: "https://github.com/a/one.git".into(),
            ..Default::default()
        }])
        .unwrap();
        set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        set_credential_token("mine", "skein-test-pat-BROKERED").unwrap();
        let mine =
            crate::gitgate::identity_of_credential("mine").expect("the token has an identity");
        crate::repos::update_repos(|repos| {
            repos[0].identity = Some(mine);
            Ok(())
        })
        .unwrap();
        let worker = crate::util::Name::new("worker").unwrap();
        let file = token_file(&worker, "a/one");

        // A broker started, its listen file naming a port; the switch on for this box only.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let listen = crate::ghbroker::listen_path(&home);
        std::fs::create_dir_all(listen.parent().unwrap()).unwrap();
        std::fs::write(&listen, format!("{port} 1\n")).unwrap();
        crate::ghbroker::set_for(&home, &worker, true).unwrap();

        // **SKEIN-2024, 2026-12-22**: the switch turned on while the box runs the
        // namespace its launcher made before it, on the direct route. Its next refresh must leave
        // it the token: a placeholder there goes straight to GitHub, which answered `gh api user`
        // with 401 Bad credentials and `git push` with "Invalid username or token". Fails if
        // `refresh_tokens` goes by the switch alone.
        let route = crate::state::boxes::gh_broker_route(&home, "worker");
        std::fs::create_dir_all(route.parent().unwrap()).unwrap();
        std::fs::write(&route, "direct\n").unwrap();
        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "skein-test-pat-BROKERED",
            "a box running on the direct route was given a placeholder nothing will swap back"
        );
        // A box whose launcher left no word at all, and no broker CA bundle: the same.
        std::fs::remove_file(&route).unwrap();
        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "skein-test-pat-BROKERED",
            "a box with no route on record was given a placeholder"
        );

        // Its launcher put it behind the broker: from then on, a placeholder.
        std::fs::write(&route, "broker\n").unwrap();
        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        let held = std::fs::read_to_string(&file).unwrap();
        assert!(
            crate::ghbroker::book::is_placeholder(&held) && !held.contains("BROKERED"),
            "the box was given {held:?} with its switch on"
        );
        let resolved = crate::ghbroker::book::resolve(&home, &worker, &held).unwrap();
        assert_eq!(resolved.token.expose(), "skein-test-pat-BROKERED");

        // The box beside it, of the same repo, with its switch off: today's path, the token.
        let beside = crate::util::Name::new("worker-beside").unwrap();
        assert_eq!(refresh_tokens("worker-beside"), Vec::<String>::new());
        assert_eq!(
            std::fs::read_to_string(token_file(&beside, "a/one")).unwrap(),
            "skein-test-pat-BROKERED",
            "a box with its switch off was not given its token"
        );

        // The broker down, and its listen file gone too: a placeholder still, the same one.
        drop(listener);
        std::fs::remove_file(&listen).unwrap();
        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            held,
            "the box was handed something else while its broker was down"
        );

        // The switch off: the token, and the broker's copy goes.
        crate::ghbroker::set_for(&home, &worker, false).unwrap();
        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "skein-test-pat-BROKERED"
        );
        assert!(crate::ghbroker::book::resolve(&home, &worker, &held).is_none());
    }

    /// **A granted repository the host cannot mint for tells the box why, and the box's own
    /// repository never does.** The reason sits beside the box's tokens, where the credential
    /// helper reads it; it goes when the grant goes, and when a token is placed.
    #[test]
    fn a_granted_repo_with_no_token_leaves_the_box_a_reason_and_its_own_repo_never_does() {
        let (_lock, _home, _env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "worker".into(),
            source: "https://github.com/a/one.git".into(),
            ..Default::default()
        }])
        .unwrap();
        set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        set_credential_token("mine", "skein-test-pat-ONE").unwrap();
        // A box of a repository with no identity is given nothing at all (SKEIN-1643); this one's
        // repository is the identity's the token went to.
        let mine =
            crate::gitgate::identity_of_credential("mine").expect("the token has an identity");
        crate::repos::update_repos(|repos| {
            repos[0].identity = Some(mine);
            Ok(())
        })
        .unwrap();
        let grant = Request {
            id: "20261113-100505-1".into(),
            box_name: "worker".into(),
            repo: "b/two".into(),
            ..Default::default()
        };
        record(&grant, Some(24)).unwrap();
        let reason = |slug: &str| {
            std::fs::read_to_string(token_reason_file(
                &crate::util::Name::new("worker").unwrap(),
                slug,
            ))
            .ok()
        };
        let token = |slug: &str| {
            std::path::Path::new(&token_file(
                &crate::util::Name::new("worker").unwrap(),
                slug,
            ))
            .exists()
        };

        refresh_tokens("worker");
        assert_eq!(
            reason("b/two").as_deref(),
            Some("GitHub has no token ticked for it, and no GitHub App\n")
        );
        assert!(!token("b/two") && token("a/one"));
        assert_eq!(reason("a/one"), None);

        revoke("worker", "b/two").unwrap();
        refresh_tokens("worker");
        assert_eq!(
            reason("b/two"),
            None,
            "a revoked grant left its reason behind"
        );

        record(&grant, Some(24)).unwrap();
        refresh_tokens("worker");
        assert!(reason("b/two").is_some());
        store_repo_token("b/two", "skein-test-pat-TWO").unwrap();
        refresh_tokens("worker");
        assert!(token("b/two"));
        assert_eq!(
            reason("b/two"),
            None,
            "a placed token left its reason behind"
        );

        // The box's own repository can no longer be minted for, and is not a grant.
        remove_write_credential("mine").unwrap();
        refresh_tokens("worker");
        assert!(!token("a/one"));
        assert_eq!(
            reason("a/one"),
            None,
            "the box's own repo was explained as a grant"
        );
    }

    /// **An archived repo's box holds no token: what was placed is taken out, nothing is placed
    /// while it is archived, and unarchiving brings its tokens back at the next refresh**
    /// (SKEIN-1667). Its grant stays on record throughout, and while the repo is archived it is
    /// shown as not in use for that reason, not as waiting for a token (SKEIN-1684).
    ///
    /// What fails it: [`refresh_tokens`] not asking [`box_repo_is_archived`] (the tokens are
    /// rewritten, not removed); the withdrawal keeping `read/` or `why/`; the grant deleted by the
    /// archive, so unarchiving brings back the box's own token and not the granted one; a box of
    /// another repo losing its tokens to this repo's archive.
    #[test]
    fn an_archived_repos_box_holds_no_token_until_the_repo_is_unarchived() {
        let (_lock, _home, _env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        tokens_for(&["a/one", "b/two", "c/three"]);
        repo_has_an_identity("worker", "a/one");
        repo_has_an_identity("other", "c/three");
        let grant = Request {
            id: "20261210-100505-1".into(),
            box_name: "worker".into(),
            repo: "b/two".into(),
            ..Default::default()
        };
        record(&grant, Some(24)).unwrap();
        let token = |name: &str, slug: &str| {
            std::path::Path::new(&token_file(&crate::util::Name::new(name).unwrap(), slug)).exists()
        };
        let dir = box_tokens_dir(&crate::util::Name::new("worker").unwrap());
        let held = || -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&dir)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        };

        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        assert_eq!(refresh_tokens("other-main"), Vec::<String>::new());
        assert!(token("worker", "a/one") && token("worker", "b/two"));
        assert!(token("other-main", "c/three"));
        // What a refresh can leave besides the two write tokens: a read token and a reason.
        std::fs::create_dir_all(dir.join("read")).unwrap();
        std::fs::write(dir.join("read/_any"), "skein-test-read-token").unwrap();
        std::fs::create_dir_all(dir.join("why")).unwrap();
        std::fs::write(dir.join("why/d%2Ffour"), "a reason\n").unwrap();

        crate::repos::set_archived("worker", true).unwrap();
        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        assert_eq!(
            held(),
            Vec::<String>::new(),
            "an archived repo's box still holds something"
        );
        assert!(
            dir.is_dir(),
            "the directory itself stays, as the launcher made it"
        );
        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        assert_eq!(held(), Vec::<String>::new(), "a later pass placed a token");
        assert_eq!(refresh_tokens("other-main"), Vec::<String>::new());
        assert!(
            token("other-main", "c/three"),
            "another repo's box lost its token to this archive"
        );
        assert_eq!(
            grants().iter().filter(|g| g.box_name == "worker").count(),
            1,
            "the archive deleted the grant instead of not serving it"
        );
        // Fails if `shown_access` does not tell `derive` the repo is archived: "waiting".
        let shown =
            |name: &str, slug: &str| shown_access(name, slug, Some(&grants()), chrono::Utc::now());
        let while_archived = shown("worker", "b/two");
        assert_eq!(while_archived.status, "repo_archived");
        assert!(
            while_archived.says.contains("worker, is archived"),
            "{}",
            while_archived.says
        );

        crate::repos::set_archived("worker", false).unwrap();
        assert_eq!(refresh_tokens("worker"), Vec::<String>::new());
        assert!(
            token("worker", "a/one") && token("worker", "b/two"),
            "unarchiving did not bring the box's tokens back: {:?}",
            held()
        );
        assert_eq!(shown("worker", "b/two").status, "granted");
    }

    /// **A withdrawal that could not finish is finished by the next refresh, unasked** (SKEIN-1827).
    /// "could not withdraw" names the files to delete by hand, and says skein tries again: every
    /// refresh of the box's tokens withdraws whatever is still there, and the server refreshes every
    /// box every twenty minutes (`refresh_every_box_for_the_log`, on its tick in `skein-server`'s `main`). So a
    /// person who fixes the permission, or does nothing, is not left with a token that stays.
    ///
    /// What would make this fail: a withdrawal tried once and remembered as done (the second
    /// assertion still finds `read/`), or the archived box's refresh not withdrawing at all (the
    /// first assertion finds no problem to report).
    #[test]
    fn a_withdrawal_that_could_not_finish_is_finished_by_the_next_refresh() {
        let (_lock, _home, _env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        tokens_for(&["a/one"]);
        repo_has_an_identity("worker", "a/one");
        let dir = box_tokens_dir(&crate::util::Name::new("worker").unwrap());
        std::fs::create_dir_all(dir.join("read")).unwrap();
        std::fs::write(dir.join("read/_any"), "skein-test-read-token").unwrap();
        crate::repos::set_archived("worker", true).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode =
            |m| std::fs::set_permissions(dir.join("read"), std::fs::Permissions::from_mode(m));
        mode(0o500).unwrap();
        let first = refresh_tokens("worker");
        mode(0o700).unwrap();
        assert!(
            first.iter().any(|p| p.contains("could not withdraw")),
            "the withdrawal did not fail, so nothing below shows it being finished: {first:?}"
        );
        refresh_tokens("worker");
        assert!(
            !dir.join("read").exists(),
            "the next refresh left behind what the first could not withdraw"
        );
    }

    /// A token directory that is a symbolic link stops the placement, rather than redirecting it.
    ///
    /// The rule is R8 of docs/decisions/a-box-is-covered-not-enumerated.md: no privileged actor follows a path a box can influence. The host mints
    /// a write credential and places it at `<box state>/git-tokens/<repo>`, and `create_dir_all`
    /// follows a link at that path — so a `git-tokens` pointing somewhere else is a directory the
    /// host would create through and drop a live token into.
    ///
    /// **The refusal is the fix, not a repair.** An ordinary box cannot make this link — 4a binds
    /// its own state read-only inside its namespace — so finding one means something is wrong, and
    /// the honest response to "something is wrong here" is to stop and say where, not to delete
    /// somebody's link and carry on.
    #[test]
    fn a_token_directory_that_is_a_link_is_refused_rather_than_followed() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &home);

        // Somewhere the token must not land: a directory outside the box entirely.
        let elsewhere = home.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let state = crate::state::boxes::of_box(&crate::config::skein_home(), "web-main");
        std::fs::create_dir_all(&state).unwrap();
        std::os::unix::fs::symlink(&elsewhere, state.join("git-tokens")).unwrap();

        // Something the link points at, so the *deletion* half is visible. This box is not scoped,
        // which is the path that empties the directory rather than filling it — and emptying one
        // through a link is skein deleting files somebody else chose.
        std::fs::write(elsewhere.join("not-skeins"), b"someone else's file").unwrap();

        let problems = refresh_tokens("web-main");
        std::env::remove_var("SKEIN_HOME");

        assert!(
            problems.iter().any(|p| p.contains("symbolic link")),
            "a linked token directory was not refused: {problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("git-tokens")),
            "the refusal does not name the path somebody has to go and look at: {problems:?}"
        );
        assert!(
            elsewhere.join("not-skeins").exists(),
            "skein deleted through the link — the unscoped path empties the directory, and that is \
             the half of this site that looks like cleanup"
        );
        assert_eq!(
            std::fs::read_dir(&elsewhere).unwrap().count(),
            1,
            "the host wrote through the link, into a directory it did not choose"
        );
    }

    /// An App id is interpolated straight into a signed JSON claim, so it is checked like input.
    #[test]
    fn an_app_id_that_is_not_a_number_is_refused_before_it_reaches_the_claim() {
        let (_lock, _home, _env) = fresh_home();
        let mut cfg = crate::config::load_config();
        cfg.github_app_id = "12\",\"iss\":\"999".into();
        crate::config::save_config(&cfg).unwrap();
        let why = app_credentials().unwrap_err();
        assert!(
            why.contains("numeric"),
            "the id must be refused by name, not left to produce a puzzling 401: {why}"
        );
    }

    /// **GitHub out of reach keeps a box's App token, and never a stored token its owner forgot**
    /// (SKEIN-1496).
    ///
    /// Personal owns the App, installed on `a/one` only, and ticks a stored token for `b/two`, so
    /// `a-one-main` holds an App token and `b-two-main` the stored one. Then nothing listens where
    /// GitHub was. What fails it: withdrawing on any failed mint (the App token is
    /// gone after a blip); and keeping on a transient failure without asking where the token came
    /// from (forgetting the stored token while GitHub is out of reach leaves it in `b-two-main`,
    /// because the App's failure there is the same connection failure); and leaving the App's
    /// record when a stored token replaces its token (the stored token survives Forget).
    #[test]
    fn an_unreachable_github_keeps_the_app_token_and_forget_still_withdraws_a_stored_one() {
        let (_lock, home, mut env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        fake_app(&home, &mut env);
        identities_and_repos(
            &[("me", "Personal", &[("me-tok", &["b/two"])], true)],
            &[("a/one", "me"), ("b/two", "me")],
        );
        let placed = |box_name: &str, slug: &str| {
            std::path::PathBuf::from(token_file(&crate::util::Name::new(box_name).unwrap(), slug))
        };
        let held = |path: &std::path::Path| {
            crate::secret::read(path)
                .ok()
                .flatten()
                .map(|t| t.expose().to_string())
        };
        let (app, pat) = (placed("a-one-main", "a/one"), placed("b-two-main", "b/two"));
        let first = [refresh_tokens("a-one-main"), refresh_tokens("b-two-main")];
        assert_eq!(
            held(&app).as_deref(),
            Some("skein-test-app[checks,actions]"),
            "{first:?}"
        );
        assert_eq!(
            held(&pat).as_deref(),
            Some("skein-test-pat-me-tok"),
            "{first:?}"
        );

        // Nothing listens here, so every call fails as a connection that died.
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        let problems = refresh_tokens("a-one-main");
        assert_eq!(
            held(&app).as_deref(),
            Some("skein-test-app[checks,actions]"),
            "GitHub being out of reach took a working App token from the box: {problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("could not be reached") && p.contains("keeps the App token")),
            "keeping the token has to be said, with why: {problems:?}"
        );

        remove_write_credential("me-tok").unwrap();
        let problems = refresh_tokens("b-two-main");
        assert!(
            problems
                .iter()
                .any(|p| crate::github::unreachable_for_now(p)),
            "the mint did not fail as an outage, so this does not test Forget during one: \
             {problems:?}"
        );
        assert!(
            !pat.exists(),
            "a forgotten stored token stayed in the box because GitHub was out of reach: \
             {problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("withdrawn")),
            "{problems:?}"
        );

        // The record moves with the token. Still out of reach, a/one is now ticked a stored token
        // too, so the App's failure falls back to it and the box holds a stored token where the
        // App's was. Forgetting that one must take it, so the App's record went when it was placed.
        identities_and_repos(
            &[("me", "Personal", &[("one-tok", &["a/one"])], true)],
            &[("a/one", "me"), ("b/two", "me")],
        );
        let problems = refresh_tokens("a-one-main");
        assert_eq!(
            held(&app).as_deref(),
            Some("skein-test-pat-one-tok"),
            "{problems:?}"
        );
        remove_write_credential("one-tok").unwrap();
        let problems = refresh_tokens("a-one-main");
        assert!(
            !app.exists(),
            "a stored token placed where an App token was is kept through an outage after Forget, \
             because the App's record stayed beside it: {problems:?}"
        );
    }

    /// **A box opened again has what it holds in the kind its route takes, with nothing asked of
    /// GitHub and nothing it would not be given now** (SKEIN-2116).
    ///
    /// Nothing listens where GitHub was from the first change on, so anything asked would be a
    /// problem said. What would make it fail, one for each part: the kind not changed, either way; an
    /// App's token given a new age, so it reads as good past its hour; a refresh under way waited for
    /// (the test never ends); and [`gives_now`] answering yes to a token forgotten, one whose repo
    /// changed identity, or an App's past its hour.
    #[test]
    fn a_box_opened_again_holds_what_it_held_in_the_kind_its_route_takes() {
        let (_lock, home, mut env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        fake_app(&home, &mut env);
        let owned = |two: &str| {
            identities_and_repos(
                &[
                    ("me", "Personal", &[("me-tok", &["b/two"])], true),
                    ("work", "Work", &[("work-tok", &["b/two"])], false),
                ],
                &[("a/one", "me"), ("b/two", two)],
            )
        };
        owned("me");
        let on = |name: &str, brokered: bool| {
            on(&home, &crate::util::Name::new(name).unwrap(), brokered)
        };
        // Each file, whether it holds a placeholder, the token it stands for and its age.
        let held = |name: &str| {
            let name = crate::util::Name::new(name).unwrap();
            let dir = box_tokens_dir(&name);
            let mut all: Vec<_> = crate::ghbroker::book::files_under(&dir)
                .into_iter()
                .map(|rel| {
                    let at = dir.join(&rel);
                    let text = std::fs::read_to_string(&at).unwrap();
                    let placeholder = crate::ghbroker::book::is_placeholder(text.trim());
                    let behind = crate::ghbroker::book::token_behind(&home, &name, &at);
                    let behind = behind.map(|t| t.expose().to_string());
                    (rel, placeholder, behind, modified(&at).unwrap())
                })
                .collect();
            all.sort();
            all
        };
        let age = |name: &str, minutes: u64| {
            let dir = box_tokens_dir(&crate::util::Name::new(name).unwrap());
            let at = std::time::SystemTime::now() - std::time::Duration::from_secs(minutes * 60);
            for rel in crate::ghbroker::book::files_under(&dir) {
                set_modified(&dir.join(rel), at).unwrap();
            }
        };
        let boxes = ["a-one-main", "b-two-main"];
        for name in boxes {
            on(name, false);
            refresh_tokens(name);
            age(name, 30);
        }
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        let none = Vec::<String>::new();
        for name in boxes {
            let before = held(name);
            assert!(
                before.len() > 1,
                "{name} has no write and read token: {before:?}"
            );
            assert!(before.iter().all(|(_, placeholder, ..)| !placeholder));

            on(name, true);
            let refreshing = crate::state::locks::take(&crate::state::locks::box_tokens(
                &home,
                &crate::util::Name::new(name).unwrap(),
            ));
            assert_eq!(fit_tokens_to_route(name), none);
            assert_eq!(held(name), before, "changed under a refresh");
            drop(refreshing);

            assert_eq!(fit_tokens_to_route(name), none);
            let mut behind = before.clone();
            behind.iter_mut().for_each(|file| file.1 = true);
            assert_eq!(held(name), behind, "{name} behind the broker");
            on(name, false);
            assert_eq!(fit_tokens_to_route(name), none);
            assert_eq!(held(name), before, "{name} on the direct route again");
            on(name, true);
            fit_tokens_to_route(name);
            on(name, false);
        }

        // Behind the broker until now, and going direct: none of these is given its token.
        let given = |name: &str| {
            assert_eq!(fit_tokens_to_route(name), none);
            held(name)
                .into_iter()
                .filter(|(_, placeholder, ..)| !placeholder)
                .map(|(rel, ..)| rel.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        age("a-one-main", 61);
        assert_eq!(given("a-one-main"), none, "an App's token past its hour");
        // The read tokens are the App's, which is this identity's and not the other's.
        owned("work");
        assert_eq!(given("b-two-main"), none, "another identity's tokens");
        owned("me");
        remove_write_credential("me-tok").unwrap();
        let left = given("b-two-main");
        assert!(
            !left.is_empty() && left.iter().all(|file| file.starts_with("read/")),
            "the forgotten token, or not the read ones: {left:?}"
        );
    }

    /// **What a box opened again holds is what a start asked for gives it, whatever the owner changed
    /// while it was stopped** (SKEIN-2116): [`fit_tokens_to_route`] against [`refresh_tokens`], for
    /// each way the broker's switch may have been turned and each thing that may have been taken away.
    ///
    /// What would make it fail: [`fit_tokens_to_route`] not taking out first what the box may no
    /// longer hold, or changing no kind.
    #[test]
    fn a_box_opened_again_holds_no_more_than_a_start_gives_it() {
        let (_lock, home, _env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        identities_and_repos(&[("me", "Personal", &[("me-tok", &["a/one"])], false)], &[]);
        set_read_pat("skein-test-pat-read").unwrap();
        let name = crate::util::Name::new("notes-main").unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "notes".into(),
            machine_only: true,
            ..Default::default()
        }])
        .unwrap();
        let grants = crate::state::access::grants_path(&home);
        let set_up = |brokered: bool| {
            set_local_identity("notes", Some("me"), Some(false)).unwrap();
            crate::state::access::update_grants(&grants, |all| {
                *all = vec![Grant {
                    box_name: "notes-main".into(),
                    repo: "a/one".into(),
                    ..Default::default()
                }];
                Ok(())
            })
            .unwrap();
            on(&home, &name, brokered);
            refresh_tokens(&name);
        };
        let held = || {
            let dir = box_tokens_dir(&name);
            let mut all: Vec<_> = crate::ghbroker::book::files_under(&dir)
                .into_iter()
                .map(|rel| {
                    let text = std::fs::read_to_string(dir.join(&rel)).unwrap();
                    match crate::ghbroker::book::is_placeholder(text.trim()) {
                        true => (rel, "a placeholder".to_string()),
                        false => (rel, text),
                    }
                })
                .filter(|(rel, _)| dir.join(rel) != crate::state::access::no_identity_path(&dir))
                .collect();
            all.sort();
            all
        };
        type Change = (&'static str, usize, fn());
        let changes: [Change; 4] = [
            ("nothing", 2, || {}),
            ("its grant revoked", 1, || {
                revoke("notes-main", "a/one").unwrap()
            }),
            ("reading only", 1, || {
                set_local_identity("notes", None, Some(true)).unwrap();
            }),
            ("no identity", 0, || {
                set_local_identity("notes", Some(""), None).unwrap();
            }),
        ];
        for (first, second) in [(false, false), (false, true), (true, false), (true, true)] {
            for (what, files, change) in changes {
                let case = format!("broker {first} then {second}, and {what}");
                set_up(first);
                assert_eq!(held().len(), 2, "{case}: {:?}", held());
                on(&home, &name, second);
                change();
                fit_tokens_to_route(&name);
                let opened = held();
                refresh_tokens(&name);
                assert_eq!(opened, held(), "{case}");
                assert_eq!(opened.len(), files, "{case}: {opened:?}");
            }
        }
    }

    /// **What a box keeps while GitHub is out of reach is in the kind its route takes, and a box whose
    /// identity has no App now has that identity's token at once** (SKEIN-2129).
    ///
    /// What would make it fail: [`refresh_tokens`] not fitting what it kept (a token in a box behind
    /// the broker, or a placeholder in one GitHub answers directly); a placeholder made a token that
    /// is past its hour; or the App's token kept for an identity that has no App.
    #[test]
    fn a_token_kept_while_github_is_out_of_reach_is_in_the_kind_the_route_takes() {
        let (_lock, home, mut env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        fake_app(&home, &mut env);
        let owned = |by: &str| {
            identities_and_repos(
                &[
                    ("me", "Personal", &[], true),
                    ("work", "Work", &[("work-tok", &["a/one"])], false),
                ],
                &[("a/one", by)],
            )
        };
        owned("me");
        let name = crate::util::Name::new("a-one-main").unwrap();
        let dir = box_tokens_dir(&name);
        // Each file, whether it holds a placeholder, and whether it stands for what it did at first.
        let behind = || {
            let files = crate::ghbroker::book::files_under(&dir).into_iter();
            let mut all: Vec<_> = files
                .map(|rel| {
                    let at = dir.join(&rel);
                    let text = std::fs::read_to_string(&at).unwrap();
                    let token = crate::ghbroker::book::token_behind(&home, &name, &at).unwrap();
                    let kind = crate::ghbroker::book::is_placeholder(text.trim());
                    (rel, kind, token.expose().to_string())
                })
                .collect();
            all.sort();
            all
        };
        on(&home, &name, false);
        refresh_tokens(&name);
        let first = behind();
        assert!(
            first.len() == 2 && first.iter().all(|(_, placeholder, _)| !placeholder),
            "no write and read token of the App's"
        );

        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        for brokered in [true, false, true] {
            on(&home, &name, brokered);
            refresh_tokens(&name);
            let mut want = first.clone();
            want.iter_mut().for_each(|file| file.1 = brokered);
            assert!(behind() == want, "behind the broker: {brokered}");
        }
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(61 * 60);
        for (rel, ..) in &first {
            set_modified(&dir.join(rel), old).unwrap();
        }
        on(&home, &name, false);
        refresh_tokens(&name);
        assert!(
            behind().iter().all(|(_, placeholder, _)| *placeholder),
            "a token past its hour was put in the box"
        );

        owned("work");
        refresh_tokens(&name);
        let now = behind();
        assert_eq!(now.len(), 1, "another identity's token stayed");
        assert!(!now[0].1 && now[0].2 != first[0].2, "not its own token");
    }

    /// Box `name` on the broker's route with its switch on, or on the direct one with it off.
    fn on(home: &std::path::Path, name: &crate::util::Name, brokered: bool) {
        crate::ghbroker::set_for(home, name, brokered).unwrap();
        let route = crate::state::boxes::gh_broker_route(home, name);
        std::fs::create_dir_all(route.parent().unwrap()).unwrap();
        std::fs::write(&route, if brokered { "broker\n" } else { "direct\n" }).unwrap();
    }

    /// **GitHub out of reach leaves a box the App's read tokens, and takes nothing's place**
    /// (SKEIN-2069): whether the installations cannot be listed or one owner's token cannot be
    /// minted. An owner GitHub says the App is no longer installed on loses its token, and so does
    /// a box whose identity no longer has the App, or whose token is past its hour, GitHub out of
    /// reach or not.
    ///
    /// What fails it: the prune in [`refresh_tokens`] not asking `out_of_reach` (the first two);
    /// keeping on any failure (the 403), or without asking who still holds the App or how old the
    /// token is (the last two).
    #[test]
    fn an_unreachable_github_keeps_a_boxs_read_tokens_until_they_are_not_its_own() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let _warden = crate::testutil::no_warden();
        fake_app(&home, &mut env);
        let owned = |app: bool| {
            identities_and_repos(&[("me", "Personal", &[], app)], &[("a/one", "me")]);
        };
        owned(true);
        let dir = box_tokens_dir(&crate::util::Name::new("a-one-main").unwrap());
        let read = dir.join("read/a");
        let route = |path: &str, status: u16, body: &str| {
            (path.to_string(), status, body.to_string(), String::new())
        };
        let github = crate::testutil::FakeGithub::start(vec![
            route("/repos/a/one/installation", 200, r#"{"id":7}"#),
            route(
                "/app/installations",
                200,
                r#"[{"id":7,"account":{"login":"a"}}]"#,
            ),
        ]);
        env.set("SKEIN_GITHUB_API", &github.url);
        let mints = "/app/installations/7/access_tokens";
        let place = || {
            github.answer_with(mints, 200, r#"{"token":"skein-test-read"}"#);
            let said = refresh_tokens("a-one-main");
            assert!(read.is_file(), "no read token to keep: {said:?}");
        };

        place();
        github.answer_with(mints, 503, r#"{"message":"Service Unavailable"}"#);
        let said = refresh_tokens("a-one-main");
        assert!(
            read.is_file(),
            "a 503 for one owner took its token: {said:?}"
        );
        assert!(
            said.iter()
                .any(|p| p.starts_with("read a: ") && p.contains("stays until GitHub expires it")),
            "{said:?}"
        );

        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        let said = refresh_tokens("a-one-main");
        assert!(read.is_file(), "GitHub out of reach took it: {said:?}");
        // Past its hour it is of no use, and is not kept.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3700);
        std::fs::File::options()
            .write(true)
            .open(&read)
            .unwrap()
            .set_modified(old)
            .unwrap();
        refresh_tokens("a-one-main");
        assert!(!read.exists(), "an expired read token was kept");

        // GitHub answers, and the answer is no.
        env.set("SKEIN_GITHUB_API", &github.url);
        place();
        github.answer_with(
            mints,
            403,
            r#"{"message":"This installation has been suspended"}"#,
        );
        refresh_tokens("a-one-main");
        assert!(!read.exists(), "kept after GitHub refused it");
        place();
        github.answer_with("/app/installations", 200, "[]");
        refresh_tokens("a-one-main");
        assert!(
            !read.exists(),
            "kept for an owner the App is not installed on"
        );

        // The identity no longer has the App, and GitHub cannot be asked anything.
        github.answer_with(
            "/app/installations",
            200,
            r#"[{"id":7,"account":{"login":"a"}}]"#,
        );
        place();
        owned(false);
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        refresh_tokens("a-one-main");
        assert!(!read.exists(), "kept for an identity without the App");
    }

    /// A GitHub whose App is installed nowhere, so every mint falls back to a stored token, and
    /// which keeps the first lookup of `b/two`'s installation waiting once told to.
    struct SlowGithub {
        url: String,
        /// Set to keep the next lookup of `b/two` waiting.
        armed: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// Hears from the lookup once it is waiting.
        waiting: std::sync::mpsc::Receiver<()>,
        /// Lets it go on.
        answer: std::sync::mpsc::Sender<()>,
    }

    fn slow_github() -> SlowGithub {
        use std::io::{Read as _, Write as _};
        use std::sync::atomic::{AtomicBool, Ordering};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let armed = std::sync::Arc::new(AtomicBool::new(false));
        let (tell, waiting) = std::sync::mpsc::channel();
        let (answer, told) = std::sync::mpsc::channel::<()>();
        let told = std::sync::Arc::new(std::sync::Mutex::new(told));
        let hold = armed.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let (hold, tell, told) = (hold.clone(), tell.clone(), told.clone());
                std::thread::spawn(move || {
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                    if head.starts_with("GET /repos/b/two/installation ")
                        && hold.swap(false, Ordering::SeqCst)
                    {
                        let _ = tell.send(());
                        let _ = told.lock().unwrap().recv();
                    }
                    let (status, body) = match head.starts_with("GET /app/installations ") {
                        true => (200, "[]"),
                        false => (404, r#"{"message":"Not Found"}"#),
                    };
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                });
            }
        });
        SlowGithub {
            url,
            armed,
            waiting,
            answer,
        }
    }

    /// `a-one-main` holds the stored token of `b/two` by a grant. A refresh of it is kept waiting on
    /// GitHub for that repository, `decided` is called, and the refresh every decision is followed
    /// by is begun; `taken` says when GitHub may answer the first. Whether the box holds `b/two`'s
    /// token once both are done.
    fn held_after_a_decision_during_a_refresh(
        decided: impl FnOnce(),
        taken: impl Fn(&std::path::Path, &std::thread::JoinHandle<Vec<String>>) -> bool,
    ) -> bool {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let _warden = crate::testutil::no_warden();
        fake_app(&home, &mut env);
        let github = slow_github();
        env.set("SKEIN_GITHUB_API", &github.url);
        identities_and_repos(
            &[("me", "Personal", &[("me-tok", &["b/two"])], true)],
            &[("a/one", "me"), ("b/two", "me")],
        );
        let ask = Request {
            id: "20261220-100505-1".into(),
            box_name: "a-one-main".into(),
            repo: "b/two".into(),
            ..Default::default()
        };
        record(&ask, None).unwrap();
        let name = crate::util::Name::new("a-one-main").unwrap();
        let file = std::path::PathBuf::from(token_file(&name, "b/two"));
        let first = refresh_tokens("a-one-main");
        assert!(file.is_file(), "nothing to take back: {first:?}");

        github
            .armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let earlier = std::thread::spawn(|| refresh_tokens("a-one-main"));
        let minute = std::time::Duration::from_secs(60);
        github
            .waiting
            .recv_timeout(minute)
            .expect("the refresh never asked GitHub about b/two");
        decided();
        let later = std::thread::spawn(|| refresh_tokens("a-one-main"));
        let until = std::time::Instant::now() + minute;
        while !taken(&file, &later) {
            assert!(
                std::time::Instant::now() < until,
                "the refresh after the decision waited on the one before it"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        github.answer.send(()).unwrap();
        earlier.join().unwrap();
        later.join().unwrap();
        file.exists()
    }

    /// **A revoke is not undone by a refresh that was already asking GitHub** (SKEIN-2069), and the
    /// token goes at once, not when that refresh is done.
    ///
    /// What fails it: [`refresh_tokens`] writing what it was given without asking [`plan_now`]
    /// again, with no lock (the token is back); waiting for the lock before taking anything out
    /// (the token is still there a minute later).
    #[test]
    fn a_refresh_already_asking_github_does_not_undo_a_revoke() {
        let held = held_after_a_decision_during_a_refresh(
            || revoke("a-one-main", "b/two").unwrap(),
            |file, _| !file.exists(),
        );
        assert!(!held, "the revoked token is back in the box");
    }

    /// **Nor is forgetting a stored token** (SKEIN-2069), which leaves the grant, so only the order
    /// of the two refreshes takes it out: the later one reads the tokens after the earlier wrote.
    ///
    /// What fails it: [`refresh_tokens`] not taking [`crate::state::locks::box_tokens`], and placing a
    /// stored token without asking whether skein has it still. The later
    /// refresh is then done before GitHub answers the earlier, which puts the token back. With the
    /// lock it cannot be done, so it is given two seconds to be.
    #[test]
    fn a_refresh_already_asking_github_does_not_undo_forgetting_a_token() {
        let begun = std::cell::OnceCell::new();
        let held = held_after_a_decision_during_a_refresh(
            || remove_write_credential("me-tok").unwrap(),
            |_, later| {
                let begun = begun.get_or_init(std::time::Instant::now);
                later.is_finished() || begun.elapsed() > std::time::Duration::from_secs(2)
            },
        );
        assert!(!held, "the forgotten token is back in the box");
    }

    /// **A forgotten token is out of the box while GitHub has yet to answer**: [`withdraw_now`] neither
    /// asks it nor waits for a refresh that does, and that refresh does not put the token back.
    ///
    /// What fails it: [`withdraw_now`] going by the repositories alone (the grant stands, so the token
    /// stays); it waiting for the box's lock.
    #[test]
    fn a_forgotten_token_goes_before_github_answers() {
        let held = held_after_a_decision_during_a_refresh(
            || {
                remove_write_credential("me-tok").unwrap();
                assert_eq!(withdraw_now("a-one-main"), Vec::<String>::new());
            },
            |file, _| {
                assert!(!file.exists(), "the box still has the forgotten token");
                true
            },
        );
        assert!(!held, "the forgotten token is back in the box");
    }

    /// **An App whose key cannot be used, and a token that cannot be withdrawn, say what to do**
    /// (SKEIN-752): set the App up again under Settings → GitHub identities, or delete the files.
    ///
    /// What fails it: any of the three stopping at the failure.
    #[test]
    fn an_unusable_app_key_or_a_stuck_token_names_the_next_step() {
        let (_lock, home, _env) = fresh_home();
        let mut cfg = crate::config::load_config();
        cfg.github_app_id = "123".into();
        cfg.github_app_key = home.join("no-such.pem").to_string_lossy().into_owned();
        crate::config::save_config(&cfg).unwrap();
        let why = app_credentials().unwrap_err();
        assert!(
            why.contains("key is not at") && why.contains("Settings → GitHub identities"),
            "{why}"
        );

        let key = home.join("garbage.pem");
        std::fs::write(&key, "not a key").unwrap();
        let why = sign_jwt("{}", &key.to_string_lossy()).err().unwrap();
        // No `return` on a skip: what follows is about discarding tokens, which needs no openssl.
        crate::testutil::pinned_refusal(
            &why,
            &["could not sign the App JWT", "set the App up again"],
            &[crate::testutil::NO_OPENSSL],
            "a key openssl cannot use says to set the App up again",
        );

        let dir = home.join("tokens");
        std::fs::create_dir_all(dir.join("read")).unwrap();
        std::fs::write(dir.join("read/a"), "t").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("read"), std::fs::Permissions::from_mode(0o500)).unwrap();
        // `read/` is removed whole, and a directory whose own entries cannot be unlinked stops it.
        let why = discard_tokens(&dir).unwrap_err();
        std::fs::set_permissions(dir.join("read"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            why.contains("could not withdraw") && why.contains("Delete those files by hand"),
            "{why}"
        );
    }

    /// **openssl giving up on the key before skein has written to it still names the next step**
    /// (SKEIN-1809). The real order is a race, lost about two runs in five under load, so the stub
    /// here forces it: it closes its stdin unread, complains about the key and exits 1, and the
    /// claim is larger than a pipe holds, so the write cannot finish before the stub is gone and
    /// fails with EPIPE every time.
    ///
    /// What fails it: `sign_jwt_with` returning the write's error ("openssl: Broken pipe") ahead of
    /// openssl's exit; or dropping openssl's stderr from the refusal.
    #[test]
    fn openssl_exiting_before_it_reads_the_claim_still_names_the_next_step() {
        let dir = crate::testutil::tempdir();
        let stub = dir.join("openssl");
        crate::testutil::write_executable(
            &stub,
            "#!/bin/sh\nexec 0<&-\necho 'unable to load key file' >&2\nexit 1\n",
        );
        // A pipe holds 64 KiB on Linux and less on macOS; a megabyte cannot be absorbed by it.
        let claim = "x".repeat(1 << 20);
        let why = sign_jwt_with(&stub.to_string_lossy(), &claim, "/no/such.pem")
            .err()
            .unwrap();
        assert!(
            why.contains("could not sign the App JWT")
                && why.contains("unable to load key file")
                && why.contains("set the App up again"),
            "{why}"
        );
    }

    #[test]
    fn base64url_matches_the_encoding_a_jwt_actually_accepts() {
        // Known vectors, and specifically the padding cases: a JWT rejects `=`, and the 1- and
        // 2-byte tails are where a hand-rolled encoder gets it wrong.
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(b"foob"), "Zm9vYg");
        assert_eq!(b64url(b"fooba"), "Zm9vYmE");
        assert_eq!(b64url(b"foobar"), "Zm9vYmFy");
        // The two characters that differ from plain base64, which is the whole reason for -_ .
        assert_eq!(b64url(&[251, 255]), "-_8");
    }

    #[test]
    fn the_jwt_is_backdated_so_a_drifting_host_clock_does_not_mint_a_future_token() {
        let claim = jwt_claim("12345", 1_000_000);
        let payload = claim.split('.').nth(1).unwrap();
        // Decode enough to assert the numbers, without pulling in a decoder: the payload is short
        // and its shape is fixed, so re-encoding the expectation is the cheapest check.
        assert_eq!(
            payload,
            b64url(br#"{"iat":999940,"exp":1000540,"iss":"12345"}"#)
        );
    }

    /// **Renaming an identity, or changing who it commits as, orphans nothing** (SKEIN-1668): its
    /// id stays, so its repository is still its own, its token still answers for the repository,
    /// and the token already placed in a running box is the same file with the same token after
    /// the next refresh. The committer is what a box started from now reads.
    ///
    /// What fails it: `edit_identity` deriving a new id from the new name (the repository's
    /// recorded identity then names nothing, and the refresh takes the box's token away); a field
    /// left out of the edit being written as empty; a name another identity has being accepted.
    #[test]
    fn a_renamed_identity_keeps_its_repos_its_tokens_and_a_boxs_placed_token() {
        let (_lock, _home, _env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        identities_and_repos(
            &[
                ("me", "Personal", &[], false),
                ("work", "Work", &[("work-tok", &["w/two"])], false),
            ],
            &[("w/two", "work")],
        );
        let placed = || {
            std::fs::read_to_string(token_file(
                &crate::util::Name::new("w-two-main").unwrap(),
                "w/two",
            ))
            .ok()
        };
        refresh_tokens("w-two-main");
        let before = placed().expect("the box was given no token before the rename");
        assert!(before.contains("skein-test-pat-work-tok"), "{before}");

        let now = edit_identity(
            "work",
            &IdentityEdit {
                name: Some("  Day job ".into()),
                commit_name: Some("Pat Work".into()),
                commit_email: Some("pat@work.example".into()),
            },
        )
        .unwrap();
        assert_eq!((now.id.as_str(), now.name.as_str()), ("work", "Day job"));
        match repo_identity("w/two") {
            RepoIdentity::Assigned(i) => assert_eq!(i.name, "Day job"),
            other => panic!("the repository lost its identity to the rename: {other:?}"),
        }
        assert_eq!(credential_for("w/two").unwrap().0.id, "work-tok");
        refresh_tokens("w-two-main");
        assert_eq!(
            placed().as_deref(),
            Some(before.as_str()),
            "the rename changed what the running box holds"
        );
        assert_eq!(
            crate::fleet::box_identity(&crate::util::Name::new("w-two-main").unwrap()),
            ("Pat Work".into(), "pat@work.example".into())
        );

        // A field left out is left alone.
        let now = edit_identity(
            "work",
            &IdentityEdit {
                commit_email: Some("p@work.example".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            (
                now.name.as_str(),
                now.commit_name.as_str(),
                now.commit_email.as_str()
            ),
            ("Day job", "Pat Work", "p@work.example")
        );

        for (edit, says) in [
            (
                IdentityEdit {
                    name: Some("personal".into()),
                    ..Default::default()
                },
                "already have an identity called personal",
            ),
            (
                IdentityEdit {
                    name: Some("  ".into()),
                    ..Default::default()
                },
                "give the identity a name",
            ),
            (
                IdentityEdit {
                    commit_email: Some("not an address".into()),
                    ..Default::default()
                },
                "is not an email address",
            ),
        ] {
            let why = edit_identity("work", &edit).expect_err(says);
            assert!(why.contains(says), "{why}");
        }
        assert!(edit_identity("gone", &IdentityEdit::default())
            .unwrap_err()
            .contains("no identity"));
        let kept = load_identities().unwrap();
        assert_eq!(
            kept.identities[1].name, "Day job",
            "a refused edit was written"
        );
        assert_eq!(kept.identities[1].commit_email, "p@work.example");
    }

    /// **A repo moved to another identity is served by that identity from the next refresh, and
    /// the Inbox stops asking about it** (SKEIN-1668). The box's placed token is replaced by the
    /// new identity's; an identity that does not exist is refused and nothing is written.
    ///
    /// What fails it: `set_repo_identity` not writing through `answer_identity` (the candidates
    /// stay and the question is still asked), accepting an unknown identity (the repository is
    /// then given nothing), or writing the identity's name where its id belongs.
    #[test]
    fn a_repo_moved_to_another_identity_is_served_by_it_and_its_question_is_answered() {
        let (_lock, _home, _env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        identities_and_repos(
            &[
                ("me", "Personal", &[("me-tok", &["a/one"])], false),
                ("work", "Work", &[("work-tok", &["a/one"])], false),
            ],
            &[("a/one", "")],
        );
        crate::repos::update_repos(|repos| {
            repos[0].identity = None;
            repos[0].identity_candidates = vec!["me".into(), "work".into()];
            repos[0].identity_note = "Personal and Work can each reach a/one".into();
            Ok(())
        })
        .unwrap();
        assert_eq!(identity_questions().len(), 1);
        let placed = || {
            std::fs::read_to_string(token_file(
                &crate::util::Name::new("a-one-main").unwrap(),
                "a/one",
            ))
            .ok()
        };
        refresh_tokens("a-one-main");
        assert_eq!(placed(), None, "a repo with no identity was given a token");

        let why = set_repo_identity("a-one", "Work").expect_err("a name is not an identity's id");
        assert!(why.contains("not one of your GitHub identities"), "{why}");
        assert_eq!(identity_questions().len(), 1, "a refused move was written");

        let repo = set_repo_identity("a-one", "work").unwrap();
        assert_eq!(repo.identity.as_deref(), Some("work"));
        assert!(repo.identity_candidates.is_empty() && repo.identity_note.is_empty());
        assert!(identity_questions().is_empty(), "the Inbox still asks");
        refresh_tokens("a-one-main");
        assert!(placed().is_some_and(|t| t.contains("skein-test-pat-work-tok")));

        set_repo_identity("a-one", "me").unwrap();
        refresh_tokens("a-one-main");
        let now = placed().expect("the box lost its token when its repo moved");
        assert!(
            now.contains("skein-test-pat-me-tok") && !now.contains("work-tok"),
            "the box still holds the identity it left: {now}"
        );
        assert!(set_repo_identity("gone", "me")
            .unwrap_err()
            .contains("no repo with id \"gone\": the rail lists"));
    }

    /// **The GitHub App is put under the identity chosen and leaves the one that had it**
    /// (SKEIN-1668), and with no App set up on this machine it is refused in words that say what
    /// to set up. What fails it: the App left in the identity it came from (two identities then
    /// own one App), or an entry made for an App this machine has no id for.
    #[test]
    fn the_app_goes_to_the_identity_chosen_and_only_when_one_is_set_up() {
        let (_lock, _home, _env) = fresh_home();
        identities_and_repos(
            &[("me", "Personal", &[], false), ("work", "Work", &[], false)],
            &[],
        );
        let holders = || -> Vec<String> {
            load_identities()
                .unwrap()
                .identities
                .iter()
                .filter(|i| i.credentials.iter().any(|c| c.id == APP_CREDENTIAL_ID))
                .map(|i| i.id.clone())
                .collect()
        };
        let why = set_app_identity("work").expect_err("an App nobody set up was added");
        assert!(why.contains("no GitHub App set up yet"), "{why}");
        assert!(holders().is_empty());

        let mut config = crate::config::load_config();
        config.github_app_id = "123".into();
        crate::config::save_config(&config).unwrap();
        let now = set_app_identity("me").unwrap();
        assert_eq!(now.credentials[0].kind, CredentialKind::App);
        assert_eq!(holders(), ["me"]);
        set_app_identity("work").unwrap();
        assert_eq!(
            holders(),
            ["work"],
            "the App is under two identities, or none"
        );
        assert!(set_app_identity("gone")
            .unwrap_err()
            .contains("no identity"));
        assert_eq!(holders(), ["work"], "a refused move took the App away");
    }

    /// **An identity is made with an id of its own, derived from its name once** (SKEIN-1668),
    /// and a name another identity has, no name, or a committer git could not use is refused with
    /// nothing written. What fails it: two identities given one id (every repo of one is then the
    /// other's), or a refusal that still appends.
    #[test]
    fn an_identity_is_made_with_an_id_no_other_has() {
        let (_lock, _home, _env) = fresh_home();
        identities_and_repos(&[("work", "Day job", &[], false)], &[]);
        let make = |name: &str, email: &str| {
            create_identity(&IdentityEdit {
                name: Some(name.into()),
                commit_name: Some("Pat".into()),
                commit_email: Some(email.into()),
            })
        };
        let made = make(" Client A ", "pat@a.example").unwrap();
        assert_eq!(
            (
                made.id.as_str(),
                made.name.as_str(),
                made.commit_email.as_str()
            ),
            ("client-a", "Client A", "pat@a.example")
        );
        // "Work" is free as a name, and its id is taken by the identity now called Day job.
        assert!(make("Work", "").unwrap_err().contains("already have"));
        assert_eq!(make("Work!", "").unwrap().id, "work-2");
        assert_eq!(make("日本", "").unwrap().id, "github");
        for (name, email, says) in [
            ("client a", "", "already have an identity called client a"),
            ("", "", "give the identity a name"),
            ("New", "pat", "is not an email address"),
        ] {
            let why = make(name, email).expect_err(says);
            assert!(why.contains(says), "{why}");
        }
        let ids: Vec<String> = load_identities()
            .unwrap()
            .identities
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, ["work", "client-a", "work-2", "github"]);
    }

    /// **A repo list that cannot be read takes no token out of a box** (SKEIN-2174): neither a
    /// refresh nor a box opened again, and each says why.
    ///
    /// What would make it fail: a box whose repo cannot be told read as a box of no repo, which holds
    /// no token for one.
    #[test]
    fn a_repo_list_that_cannot_be_read_takes_no_token_out() {
        let (_lock, home, mut env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        web_main_has_an_identity();
        tokens_for(&["acme/web"]);
        refresh_tokens("web-main");
        let dir = box_tokens_dir(&crate::util::Name::new("web-main").unwrap());
        let held = || {
            let mut files = crate::ghbroker::book::files_under(&dir);
            files.sort();
            files
        };
        let before = held();
        let own = std::path::Path::new("acme%2Fweb");
        assert!(
            before.iter().any(|file| file == own),
            "the box was given no token of its own: {before:?}"
        );

        std::fs::write(crate::state::home::repos(&home), "[ { \"id\": ").unwrap();
        for said in [refresh_tokens("web-main"), fit_tokens_to_route("web-main")] {
            assert_eq!(held(), before, "a token was taken out: {said:?}");
            assert!(
                said.iter()
                    .any(|why| why.contains("cannot read your repo list")),
                "nothing says why no token was renewed: {said:?}"
            );
        }
    }
}

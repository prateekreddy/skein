//! Git access for the fleet: what boxes have asked to write and been granted, the write
//! credentials and read token, the probe, and a box's git scope and privilege.

use super::*;

/// What boxes have asked to write, and what has already been granted.
///
/// Both in one response, because the question the panel answers is "who can write where" and a
/// pending ask and a live grant are two states of one answer. Reading the queue execs into the
/// sandbox; the grants are a host file, so they survive a fleet that is down.
pub(super) async fn api_git_grants() -> Json<serde_json::Value> {
    let requests = tokio::task::spawn_blocking(skein::gitgate::fleet_requests)
        .await
        .unwrap_or_default();
    // **Your GitHub identity, per repository** (SKEIN-1179): which credential skein reads each
    // managed repository with and which it posts, merges and labels with — the same answer
    // `gitgate::credential_for_repo` gives every call about the repository, so the page cannot
    // describe a credential the calls do not use. Blocking because the last source is
    // the host's `gh` login, which is a subprocess the first time it is asked.
    let identity = tokio::task::spawn_blocking(|| {
        let repos: Vec<serde_json::Value> = skein::repos::load_repos()
            .iter()
            .filter_map(|repo| {
                let slug = skein::gitgate::repo_slug(repo)?;
                Some(serde_json::json!({
                    "repo": repo.id,
                    "slug": slug,
                    "reads": skein::gitgate::repo_token_source(&slug, skein::gitgate::Need::Read).key(),
                    "writes": skein::gitgate::repo_token_source(&slug, skein::gitgate::Need::Write).key(),
                }))
            })
            .collect();
        serde_json::json!({
            // The host's own login — what names no repository, and so may be a token stored for
            // some other repository.
            "viewer": skein::gitgate::host_token_source().key(),
            "repos": repos,
        })
    })
    .await
    .unwrap_or_default();
    // The App's name, for its install link: kept when it was set up on the identities page, and
    // asked of GitHub once for an App whose id was typed into the settings (SKEIN-1709). Blocking
    // because that one ask is a request to GitHub.
    let app_slug = tokio::task::spawn_blocking(skein::gitgate::app_slug)
        .await
        .unwrap_or_default();
    let on_record = skein::gitgate::grants_on_record();
    let pairs_unread = skein::gitgate::pair_grants_unread();
    let now = chrono::Utc::now();
    // The identities the credentials below belong to (SKEIN-1599): names, logins and committers,
    // never a token. Unreadable is `null`, with why in `identities_unread`, never an empty list.
    let identities = skein::gitgate::load_identities().ok();
    let identity_of = |id: &str| Some(identities.as_ref()?.holding(id)?.id.clone());
    Json(serde_json::json!({
        "identity": identity,
        "requests": requests,
        // `access` is derived here rather than in the page: it compares an expiry against the
        // host's clock and looks at what is placed in the box, neither of which a browser can see.
        // Unreadable is `null`, with why in `grants_unread`, never an empty list.
        "grants_unread": on_record.is_none().then(skein::gitgate::grants_unread).flatten(),
        "grants": on_record.as_ref().map(|all| all.iter().map(|g| serde_json::json!({
            "box": g.box_name,
            "repo": g.repo,
            "granted": g.granted,
            "expires": g.expires,
            "access": skein::gitgate::shown_access(
                &g.box_name, &g.repo, on_record.as_deref(), now,
            ),
        })).collect::<Vec<_>>()),
        // The standing grants for a pair of repositories (SKEIN-1634): every box of `from` that
        // asks to push to `repo` is granted it as it asks. Unreadable is `null`, with why in
        // `pairs_unread`, never an empty list.
        "pairs": pairs_unread.is_none().then(skein::gitgate::pair_grants),
        "pairs_unread": pairs_unread,
        "app_ready": skein::gitgate::app_credentials().is_ok(),
        // Not a credential — the id is public, and the settings screen names it so "scoped" can say
        // *what by*. The key it pairs with is a path that never leaves the host.
        "app_id": skein::config::load_config().github_app_id,
        "app_problem": skein::gitgate::app_credentials().err().unwrap_or_default(),
        // Where the App is installed from, made from the name GitHub gave it (SKEIN-1683,
        // SKEIN-1709). Empty while no App is set up or GitHub could not be asked its name.
        "app_install_url": skein::gitgate::app_install_url(&app_slug).unwrap_or_default(),
        "app_slug": app_slug,
        // Each repository the App's last token could not read CI results on, and which of Checks:
        // read and Actions: read to grant it (SKEIN-1344). Pushing works either way; this is the
        // flag on the repo card and the status line.
        "app_cannot_read": skein::gitgate::app_cannot_read()
            .into_iter()
            .map(|(slug, needs)| serde_json::json!({ "slug": slug, "needs": needs }))
            .collect::<Vec<_>>(),
        // Whether a write token can be issued *at all* — by App or by a stored PAT. `app_ready` alone
        // would read as off for someone using nothing but their own tokens.
        "ready": skein::gitgate::can_issue_write_tokens(),
        // Whether, never what. The optional read PAT is write-only like every token here, so the
        // settings screen can offer "replace" instead of "add" without the token crossing the wire.
        "read_pat_set": skein::gitgate::read_pat().is_some(),
        // Descriptions only. The tokens themselves live in 0600 files and are never served — the
        // cockpit learns whether one is set, never what it is.
        "identities_unread": skein::gitgate::identities_unread(),
        "identities": identities.as_ref().map(|all| all.identities.iter().map(|i| serde_json::json!({
            "id": i.id,
            "name": i.name,
            "login": i.login,
            "commit_name": i.commit_name,
            "commit_email": i.commit_email,
            "credentials": i.credentials.iter().map(|c| serde_json::json!({
                "id": c.id, "kind": c.kind, "repos": c.repos, "reads_only": c.reads_only,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>()),
        "credentials": skein::gitgate::write_credentials().iter().map(|c| serde_json::json!({
            "id": c.id,
            "label": c.label,
            "kind": c.kind,
            "identity": identity_of(&c.id),
            "repo": c.repo(),
            // Every repository it is ticked for, and whether that is more than one — the repo cards
            // name the others, never any part of the token (SKEIN-1231, SKEIN-1599).
            "repos": c.repos,
            "shared": c.problem().is_none() && c.repos.len() > 1,
            "has_token": skein::gitgate::credential_has_token(&c.id),
            // Not a credential: why GitHub could not be asked about it when it was saved, or what
            // GitHub said when it was asked later. Both empty for a token that checked out
            // (SKEIN-1239).
            "unchecked": c.unchecked,
            "turned_down": c.turned_down,
            // What it can push to and cannot read: check runs, Actions (SKEIN-1338).
            "cannot_read": c.cannot_read,
            // What else GitHub lets it push to, beyond the repos it is stored for — a classic
            // token, or the repos found — so each card can say what its boxes can reach with it.
            "reaches_more": c.reaches_more,
            "reaches_all": c.reaches_all,
            // When GitHub says it stops working, as GitHub spelled it, and when skein was told
            // (SKEIN-1669). No count of days: the page subtracts from its own clock, so a page
            // left open overnight is not a day behind. `expiry_asked` set and `expires` empty is
            // GitHub naming no date.
            "expires": c.expires,
            "expiry_asked": c.expiry_asked,
            // Where GitHub said to authorise it for an organisation's single sign-on, and when.
            // Served only if it is a page on github.com, though only such an address is ever
            // stored: the file is the owner's to edit, and the page draws this as a link.
            "sso_url": skein::gitgate::sso_url_to_show(&c.sso_url),
            "sso_asked": c.sso_asked,
            // Carried so an unusable entry can explain itself. One hand-edited to tick something
            // that is not a repository is listed and refused, and a list that silently omitted it
            // would leave someone staring at a repo whose token "is configured" and does not work.
            "problem": c.problem().unwrap_or_default(),
        })).collect::<Vec<_>>(),
    }))
}

#[derive(serde::Deserialize)]
pub(super) struct CredentialReq {
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    repos: Vec<String>,
    /// Absent leaves whatever token is stored alone, so editing the repo list does not silently
    /// clear the credential. An empty string is a deliberate "forget it".
    #[serde(default)]
    token: Option<String>,
    /// The identity a token that is new is filed under: the one the owner has open on the
    /// identities page (SKEIN-1668). Left out, it is the identity of the first repository ticked.
    #[serde(default)]
    identity: Option<String>,
}

/// Store a token and the repositories it is ticked for — any number of them (SKEIN-1599).
///
/// **With no `repos`, it replaces the token of a credential that already exists and nothing
/// else** — how a shared token is rotated from any card that shares it, reaching every repo on it
/// at once, since they share one file (SKEIN-1231). Its ticks are left exactly as they are.
///
/// **A token is asked about before it is saved** (SKEIN-1239): GitHub must say it can push to every
/// repository it is to cover, or nothing is written and the token before it goes on working. A
/// GitHub out of reach saves it marked unchecked, for the next tick to ask
/// ([`skein::gitgate::recheck_unchecked`]).
///
/// **A refusal is 400 with the reason as its text, and, when GitHub turned the token down for an
/// organisation's single sign-on, the address GitHub gave in [`SSO_HEADER`]** (SKEIN-1669). A
/// header beside the text, so the callers that read the body as the sentence it has always been
/// still do. skein does not open the address: the page shows it as a link.
pub(super) async fn api_git_credential(Json(r): Json<CredentialReq>) -> Response {
    let token = r
        .token
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let saved = tokio::task::spawn_blocking(move || {
        if r.repos.is_empty() {
            skein::gitgate::load_identities()?;
            let known = skein::gitgate::write_credentials()
                .iter()
                .any(|c| c.id == r.id);
            if !known || token.is_empty() {
                return Err(skein::gitgate::Refusal::from(
                    "name the repository this token is for, or replace the token of one \
                            that is already stored"
                        .to_string(),
                ));
            }
            return skein::gitgate::replace_token_checked(&r.id, &token).map(|_| ());
        }
        // A new token is asked about for every repo; a tick added to a stored one, for the repos
        // that are new, with the token already stored (SKEIN-1670).
        let checked = match token.is_empty() {
            true => skein::gitgate::check_new_ticks(&r.id, &r.repos)?,
            false => skein::gitgate::check_new_token(&token, &r.repos, "")?,
        };
        let identity = r
            .identity
            .as_deref()
            .map(str::trim)
            .filter(|i| !i.is_empty());
        skein::gitgate::set_write_credential_under(identity, &r.id, &r.label, &r.repos)?;
        match r.token {
            Some(token) => {
                if !token.trim().is_empty() {
                    skein::gitgate::mark_checked(&r.id, &checked)?;
                }
                skein::gitgate::set_credential_token(&r.id, &token)?;
            }
            None => skein::gitgate::mark_ticks_checked(&r.id, &checked)?,
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string().into()));
    if let Err(e) = saved {
        return refused(e);
    }
    refresh_every_box_behind();
    StatusCode::NO_CONTENT.into_response()
}

/// The response header a refused token names GitHub's single sign-on address in, on
/// `POST /api/fleet/git-credentials` (SKEIN-1669, SKEIN-1700). Lowercase, as HTTP/2 spells every header name.
pub(super) const SSO_HEADER: &str = "x-skein-sso-url";

/// A token GitHub turned down, as every route that stores or shares one answers it: 400 with the
/// reason as its text, and GitHub's single sign-on address in [`SSO_HEADER`] when it gave one.
/// The address is checked again where it leaves: only a page on github.com
/// ([`skein::gitgate::sso_url_to_show`]), and only if it is a header value at all.
fn refused(e: skein::gitgate::Refusal) -> Response {
    let mut answer = (StatusCode::BAD_REQUEST, e.why).into_response();
    let sso = skein::gitgate::sso_url_to_show(&e.sso_url);
    if let (false, Ok(url)) = (sso.is_empty(), axum::http::HeaderValue::from_str(sso)) {
        answer.headers_mut().insert(SSO_HEADER, url);
    }
    answer
}

/// What a write to an identity answers with: what the page lists it by, and nothing of its
/// credentials, which `GET /api/fleet/git-grants` describes.
fn identity_answer(i: &skein::gitgate::Identity) -> Response {
    Json(serde_json::json!({
        "id": i.id,
        "name": i.name,
        "commit_name": i.commit_name,
        "commit_email": i.commit_email,
    }))
    .into_response()
}

/// Make a GitHub identity that holds nothing yet (SKEIN-1668): `{name, commit_name?,
/// commit_email?}`. Answers the identity with the id skein gave it, or 400 with the reason.
pub(super) async fn api_identity_create(Json(r): Json<skein::gitgate::IdentityEdit>) -> Response {
    match skein::gitgate::create_identity(&r) {
        Ok(made) => identity_answer(&made),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// Rename an identity or change who it commits as (SKEIN-1668): any of `{name, commit_name,
/// commit_email}`, and a field left out is left alone. Its id stays, so nothing recorded under it
/// moves (`gitgate::edit_identity`), and no box is touched: a running box commits as before until
/// it restarts.
pub(super) async fn api_identity_edit(
    Path(id): Path<String>,
    Json(r): Json<skein::gitgate::IdentityEdit>,
) -> Response {
    match skein::gitgate::edit_identity(&id, &r) {
        Ok(now) => identity_answer(&now),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// Put the GitHub App this machine is set up with under an identity (SKEIN-1668). It leaves the
/// identity that held it, so every box is refreshed behind the answer: the boxes of the one gain
/// what the App gives, and the boxes of the other lose it.
pub(super) async fn api_identity_app(Path(id): Path<String>) -> Response {
    match skein::gitgate::set_app_identity(&id) {
        Ok(now) => {
            refresh_every_box_behind();
            identity_answer(&now)
        }
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(super) struct AppSetupReq {
    app_id: String,
    /// The private key, as pasted or read from its file. Never said back, never logged.
    key: String,
    /// The identity the App is put under, as the identities page sends the one that is open.
    #[serde(default)]
    identity: Option<String>,
}

/// **Set up the GitHub App from its id and private key** (SKEIN-1683): asked of GitHub before
/// anything is kept, so a wrong pair is a 400 in words and the App before it stays. Answers what
/// GitHub said the App is, with its install link, and never any part of the key. Every box is
/// refreshed behind the answer, as putting the App under an identity does.
pub(super) async fn api_github_app_setup(Json(r): Json<AppSetupReq>) -> Response {
    match tokio::task::spawn_blocking(move || {
        skein::gitgate::set_up_app(&r.app_id, &r.key, r.identity.as_deref())
    })
    .await
    {
        Ok(Ok(made)) => {
            refresh_every_box_behind();
            Json(made).into_response()
        }
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// **Every box is given the tokens it may hold and loses the ones it may not, now** — and what went
/// wrong is the answer, each line naming its box (SKEIN-1278).
///
/// The one loop: the server's twenty-minute tick, a token stored, and a token forgotten all come
/// here. Four copies of it each threw the answer away, so "Forget" said done while a box's copy of
/// the token could still be on disk and nobody would be told. Placed boxes only, read from the
/// placement records rather than the board: a box whose create failed has a row and no box to
/// hold a token, and a record that will not read still names a box skein placed.
///
/// **An archived repo's boxes too** (SKEIN-1667): `refresh_tokens` places nothing in one and takes
/// out what it holds, so a server that stopped between the archive and its withdrawal leaves
/// nothing behind for longer than a tick. Skipping them here (SKEIN-1657) left the tokens already
/// placed on disk until they expired, and a stored token does not expire.
pub(super) fn refresh_every_box() -> Vec<String> {
    refresh_boxes(|_, problems| problems)
}

/// [`refresh_every_box`] for the log: what a repository waiting for its identity is refused is said
/// once, not at every refresh (`gitgate::unchosen_said_once`).
pub(super) fn refresh_every_box_for_the_log() -> Vec<String> {
    refresh_boxes(skein::gitgate::unchosen_said_once)
}

fn refresh_boxes(said: fn(&str, Vec<String>) -> Vec<String>) -> Vec<String> {
    let placed = match skein::place::placed_boxes(&skein::place::fleet_sandbox()) {
        Ok(placed) => placed,
        Err(why) => return vec![format!("skein cannot list its placement records: {why}")],
    };
    placed
        .names()
        .flat_map(|name| {
            said(name, skein::gitgate::refresh_tokens(name))
                .into_iter()
                .map(move |problem| format!("{name}: {problem}"))
        })
        .collect()
}

/// [`refresh_every_box`] after a token is stored: boxes whose repo it now covers are given it
/// without waiting for the next tick. Not waited for — minting is round trips to GitHub, and the
/// save has already been checked — so what went wrong is logged, as the tick logs it.
pub(super) fn refresh_every_box_behind() {
    tokio::task::spawn_blocking(|| {
        for problem in refresh_every_box_for_the_log() {
            eprintln!("skein: git token for {problem}");
        }
    });
}

/// [`refresh_every_box`] after a token is forgotten: **waited for**, so the reply comes once every
/// box's copy has been taken back, and what could not be is the reply (SKEIN-1278). `problems` is
/// empty when there was nothing to say.
async fn withdrawn_from_every_box() -> Response {
    let problems = tokio::task::spawn_blocking(refresh_every_box)
        .await
        .unwrap_or_else(|e| vec![format!("taking the token back from the boxes stopped: {e}")]);
    Json(serde_json::json!({ "problems": problems })).into_response()
}

#[derive(serde::Deserialize)]
pub(super) struct ReadTokenReq {
    /// The PAT itself. An empty string forgets the stored one — the only way to clear it, since
    /// nothing reads it back to compare against.
    #[serde(default)]
    token: String,
}

/// Store (or forget) the optional read-only PAT.
///
/// Its own route rather than a field on the settings form, and for the same reason the write tokens
/// have one: `config.json` round-trips through the browser on every save, so a token in it would be
/// handed to every tab that opens Settings. This one is write-only — no route serves it back, and
/// the page only ever learns whether one is set.
pub(super) async fn api_git_read_token(Json(r): Json<ReadTokenReq>) -> Response {
    if let Err(e) = skein::gitgate::set_read_pat(&r.token) {
        return (StatusCode::BAD_REQUEST, e).into_response();
    }
    // Reads are placed by the same sweep that places writes, so a token stored now reaches the
    // boxes without waiting for the next tick — and one forgotten is taken back before the reply,
    // as a forgotten write token is.
    if r.token.trim().is_empty() {
        return withdrawn_from_every_box().await;
    }
    refresh_every_box_behind();
    StatusCode::NO_CONTENT.into_response()
}

/// Forget a stored write token, and take it back from every box that held it **before answering**
/// (SKEIN-1278) — rather than left live for up to a tick, and rather than answering "done" while
/// that is still happening. `{"problems": [...]}`: what could not be taken back, or was not fine,
/// box by box.
///
/// The body has to carry the token's name as the person typed it, `{"name": <typed>}`
/// (SKEIN-1944): a call without it is refused before anything is touched.
pub(super) async fn api_git_credential_remove(
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    if let Err(why) =
        skein::gitgate::credential_removal_refused(&id, super::typed_name(&body).as_deref())
    {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    match skein::gitgate::remove_write_credential(&id) {
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
        Ok(()) => withdrawn_from_every_box().await,
    }
}

#[derive(serde::Deserialize)]
pub(super) struct GrantReq {
    approve: bool,
    /// How long the grant lasts. Absent ⇒ the 24-hour default; `0` ⇒ never expires.
    ///
    /// Unlike a package approval, which is permanent by design, write access to someone else's
    /// repository is usually wanted for one change — so the default expires and "keep it" is the
    /// deliberate choice rather than the accidental one.
    #[serde(default)]
    hours: Option<i64>,
    /// **What the page actually showed.** The grant is built from these, not from a re-read.
    ///
    /// The box matters as much as the repo, and that is easy to miss: `refresh_tokens` writes the
    /// minted installation token into the box the grant names, so a request swapped between render
    /// and click is not "a different repository" — it is a live write token landing in a box of the
    /// requester's choosing.
    #[serde(rename = "box", default)]
    box_name: String,
    #[serde(default)]
    repo: String,
    /// With `approve`: grant it for every box of this box's repository that asks for the same one,
    /// as well as this box, with no expiry (`gitgate::decide_for_pair`). `hours` is not read.
    #[serde(default)]
    pair: bool,
}

/// Approve or deny one write request. Reached through `POST /api/queue/:ref` (`reply.rs`).
pub(super) async fn decide_write(id: String, r: GrantReq) -> Response {
    let hours = match r.hours {
        None => Some(skein::gitgate::DEFAULT_GRANT_HOURS),
        Some(0) => None,
        Some(h) if h > 0 => Some(h),
        Some(h) => {
            return (StatusCode::BAD_REQUEST, format!("{h} is not a duration")).into_response()
        }
    };
    let decided = {
        let id = id.clone();
        tokio::task::spawn_blocking(move || {
            let rendered = skein::gitgate::Request {
                id,
                box_name: r.box_name,
                repo: r.repo,
                state: "pending".into(),
                ..Default::default()
            };
            match r.approve && r.pair {
                true => skein::gitgate::fleet_decide_for_pair(&rendered),
                false => skein::gitgate::fleet_decide(&rendered, r.approve, hours),
            }
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
    };
    // Recorded or refused, the cached queue is read again: a refusal is usually "already
    // answered", which is proof the cache still holds the request as pending (SKEIN-1769).
    skein::queue::forget_decisions();
    match decided {
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
        Ok(req) => {
            // The grant is recorded; the token that makes it usable is minted off the request
            // thread, because it is two round trips to GitHub and the answer should not wait on
            // them. The box picks it up the moment it lands.
            if r.approve {
                let box_name = req.box_name.clone();
                tokio::task::spawn_blocking(move || skein::gitgate::refresh_tokens(&box_name));
            }
            Json(req).into_response()
        }
    }
}

/// Ask GitHub whether a token could actually be issued for each managed repo.
///
/// Its own route rather than a field on the panel's GET, because it spends real round trips — one
/// per repo — and the panel is polled. This only ever runs on a click.
pub(super) async fn api_git_probe() -> Json<Vec<skein::gitgate::ProbeResult>> {
    Json(
        tokio::task::spawn_blocking(skein::gitgate::probe_credentials)
            .await
            .unwrap_or_default(),
    )
}

/// Withdraw a grant. Effective immediately for the decision, and within a tick for the token.
pub(super) async fn api_git_grant_revoke(Path((name, repo)): Path<(String, String)>) -> Response {
    // The repo arrives percent-encoded (`owner%2Fname`) because it is one path segment holding a
    // slash. axum decodes it before it reaches here.
    let done = skein::gitgate::revoke(&name, &repo);
    // Whatever it answered: a revoke can end the grant and still have something to say.
    tokio::task::spawn_blocking(move || skein::gitgate::refresh_tokens(&name));
    match done {
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
    }
}

/// The pair a standing grant is for, as the identities page drew it (SKEIN-1702).
#[derive(serde::Deserialize)]
pub(super) struct PairReq {
    #[serde(default)]
    from: String,
    #[serde(default)]
    repo: String,
}

/// Withdraw one standing grant for a pair of repositories (`gitgate::withdraw_pair`), leaving every
/// box's own grant as it is. The page names both repositories, from the `pairs` it was served.
pub(super) async fn api_git_pair_withdraw(Json(r): Json<PairReq>) -> Response {
    match tokio::task::spawn_blocking(move || skein::gitgate::withdraw_pair(&r.from, &r.repo)).await
    {
        Ok(Ok(())) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(super) struct PrivilegedReq {
    on: bool,
}

/// Make one box the workshop box, or return it to being ordinary. Next start.
pub(super) async fn api_set_box_privileged(
    Path(name): Path<String>,
    Json(r): Json<PrivilegedReq>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    match skein::fleet::set_box_privileged(&name, r.on) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

/// Let one box start with no mount cover, or take that permission away (SKEIN-863). Next start.
///
/// The cockpit's half of `skein start <box> --uncovered`: the same `declared/<box>/uncovered` flag
/// through the same [`skein::fleet::allow_uncovered`], so the refusal in `fleet::refuse_if_uncovered`
/// can name a switch as well as a command. The body is privileged's, and so is the guard: the
/// router's `gate` layer, which a box fails because the fleet's token is out of its reach. A box
/// granting itself this would hand itself every other repository's files.
pub(super) async fn api_set_box_uncovered(
    Path(name): Path<String>,
    Json(r): Json<PrivilegedReq>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    match skein::fleet::allow_uncovered(&name, r.on) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The identities page's writes, through their routes** (SKEIN-1668): an identity is made,
    /// renamed and given a committer; a token is filed under the identity the page names; a repo is
    /// moved to another identity by its settings route; the App is refused in words while none is
    /// set up. Each refusal is a 400 carrying the reason, with nothing written, and no answer
    /// carries a credential.
    ///
    /// Driven through the handlers because the status and the body are what the page reads. What
    /// would make it fail: a route answering 200 for a refusal, `api_git_credential` dropping the
    /// `identity` it was sent (the token lands in the first identity), `api_set_repo_settings`
    /// ignoring `identity`, or an answer that serialises the whole identity with its credentials.
    #[test]
    fn the_identity_routes_make_rename_move_and_refuse_in_words() {
        let _env = super::env_lock();
        let home = super::scratch_dir("1668");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        skein::repos::save_repos(&[skein::repos::Repo {
            id: "alpha".into(),
            source: "https://github.com/acme/alpha.git".into(),
            ..Default::default()
        }])
        .unwrap();
        fn answered(response: Response) -> (StatusCode, String) {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let status = response.status();
                    let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                        .await
                        .unwrap();
                    (status, String::from_utf8_lossy(&body).to_string())
                })
        }
        let run = |f: std::pin::Pin<Box<dyn std::future::Future<Output = Response>>>| {
            let response = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(f);
            answered(response)
        };
        let edit = |v: serde_json::Value| -> skein::gitgate::IdentityEdit {
            serde_json::from_value(v).unwrap()
        };

        // Made, with the id skein gave it and nothing of its credentials.
        let (status, body) = run(Box::pin(api_identity_create(Json(edit(
            serde_json::json!({
                "name": "Work", "commit_name": "W K", "commit_email": "wk@example.com",
            }),
        )))));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({
                "id": "work", "name": "Work", "commit_name": "W K", "commit_email": "wk@example.com",
            })
        );
        let (status, why) = run(Box::pin(api_identity_create(Json(edit(
            serde_json::json!({ "name": "work" }),
        )))));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            why.contains("already have an identity called work"),
            "{why}"
        );
        run(Box::pin(api_identity_create(Json(edit(
            serde_json::json!({ "name": "Lab" }),
        )))));

        // Renamed: the id in the path stays, and the committer it was not sent is as it was.
        let (status, body) = run(Box::pin(api_identity_edit(
            Path("work".into()),
            Json(edit(serde_json::json!({ "name": "Day job" }))),
        )));
        assert_eq!(status, StatusCode::OK, "{body}");
        let now: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            (&now["id"], &now["name"], &now["commit_name"]),
            (
                &serde_json::json!("work"),
                &serde_json::json!("Day job"),
                &serde_json::json!("W K")
            )
        );
        let (status, why) = run(Box::pin(api_identity_edit(
            Path("gone".into()),
            Json(edit(serde_json::json!({ "name": "X" }))),
        )));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(why.contains("no identity"), "{why}");

        // A token's entry filed under the identity the page names, not the first one.
        let (status, why) = run(Box::pin(api_git_credential(Json(
            serde_json::from_value(serde_json::json!({
                "id": "lab-pat", "label": "Lab", "repos": ["acme/other"], "identity": "lab",
            }))
            .unwrap(),
        ))));
        assert_eq!(status, StatusCode::NO_CONTENT, "{why}");
        assert_eq!(
            skein::gitgate::identity_of_credential("lab-pat").as_deref(),
            Some("lab")
        );

        // A repo moved by its settings route, and an identity that is not one refused.
        let settings = |v: serde_json::Value| {
            run(Box::pin(api_set_repo_settings(
                Path("alpha".into()),
                Json(serde_json::from_value(v).unwrap()),
            )))
        };
        let (status, why) = settings(serde_json::json!({ "identity": "nobody" }));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(why.contains("not one of your GitHub identities"), "{why}");
        assert_eq!(skein::repos::load_repos()[0].identity, None);
        let (status, body) = settings(serde_json::json!({ "identity": "work" }));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            skein::repos::load_repos()[0].identity.as_deref(),
            Some("work")
        );
        // A save that does not name an identity leaves it.
        let (status, body) = settings(serde_json::json!({}));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            skein::repos::load_repos()[0].identity.as_deref(),
            Some("work")
        );

        // `""` is none, on purpose: recorded and answered as that, and an identity takes it back.
        let (status, body) = settings(serde_json::json!({ "identity": "" }));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("\"no_identity\":true"), "{body}");
        assert_eq!(skein::repos::load_repos()[0].identity, None);
        let (status, body) = settings(serde_json::json!({ "identity": "work" }));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(!body.contains("no_identity"), "{body}");

        // The App, with none set up on this machine.
        let (status, why) = run(Box::pin(api_identity_app(Path("work".into()))));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(why.contains("no GitHub App set up yet"), "{why}");
        let mut config = skein::config::load_config();
        config.github_app_id = "123".into();
        skein::config::save_config(&config).unwrap();
        let (status, body) = run(Box::pin(api_identity_app(Path("work".into()))));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            skein::gitgate::load_identities()
                .unwrap()
                .holding("app")
                .map(|i| i.id.clone()),
            Some("work".into())
        );
        assert!(!body.contains("credentials"), "{body}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **The pages are told the identities, the write access given to boxes and the standing grants
    /// for a pair of repos cannot be read, not that there are none.**
    ///
    /// What would make it fail: `api_git_grants` defaulting a failed read to an empty list.
    #[test]
    fn identities_and_grants_that_cannot_be_read_are_null_with_why_and_never_an_empty_list() {
        let _env = super::env_lock();
        let home = super::scratch_dir("unread-identities");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        let read = || -> serde_json::Value {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let answer = api_git_grants().await.into_response();
                    let body = axum::body::to_bytes(answer.into_body(), 1 << 16).await;
                    serde_json::from_slice(&body.unwrap()).unwrap()
                })
        };
        let none = read();
        assert_eq!(none["identities"], serde_json::json!([]));
        assert!(none["identities_unread"].is_null(), "{none}");
        assert_eq!(none["pairs"], serde_json::json!([]));
        assert!(none["pairs_unread"].is_null(), "{none}");
        assert_eq!(none["grants"], serde_json::json!([]));
        assert!(none["grants_unread"].is_null(), "{none}");
        std::fs::write(skein::state::access::grants_path(&home), b"[{").unwrap();
        std::fs::write(skein::state::access::pair_grants_path(&home), b"[{").unwrap();
        std::fs::write(skein::state::home::identities(&home), b"").unwrap();
        let unread = read();
        assert!(unread["identities"].is_null(), "{unread}");
        let says = unread["identities_unread"]["says"].as_str().unwrap();
        assert!(says.contains("identities.json"), "{says}");
        assert!(unread["pairs"].is_null(), "{unread}");
        let says = unread["pairs_unread"]["says"].as_str().unwrap();
        assert!(says.contains("git-pair-grants.json"), "{says}");
        assert!(unread["grants"].is_null(), "{unread}");
        let says = unread["grants_unread"]["says"].as_str().unwrap();
        assert!(says.contains("git-grants.json"), "{says}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A machine-only repo's identity, through its settings route** (SKEIN-1605): its page sends
    /// `identity` and `identity_reads_only`, and the record holds in full, reading only, and none;
    /// reading only is refused in words for a repo on GitHub, with nothing written. The answer is
    /// the record, which is what the page redraws from.
    ///
    /// What would make it fail: the route sending a machine-only repo's identity down
    /// `set_repo_identity` (reading only is dropped, and none is refused as not an identity), or
    /// taking `identity_reads_only` for a repo on GitHub.
    #[test]
    fn a_machine_only_repos_identity_is_set_in_full_for_reading_only_or_none() {
        let _env = super::env_lock();
        let home = super::scratch_dir("1605");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        skein::repos::save_repos(&[
            skein::repos::Repo {
                id: "notes".into(),
                machine_only: true,
                ..Default::default()
            },
            skein::repos::Repo {
                id: "alpha".into(),
                source: "https://github.com/acme/alpha.git".into(),
                ..Default::default()
            },
        ])
        .unwrap();
        let work = skein::gitgate::create_identity(
            &serde_json::from_value(serde_json::json!({ "name": "Work" })).unwrap(),
        )
        .unwrap()
        .id;
        let settings = |id: &str, v: serde_json::Value| {
            let response = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(api_set_repo_settings(
                    Path(id.into()),
                    Json(serde_json::from_value(v).unwrap()),
                ));
            let status = response.status();
            let body = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(axum::body::to_bytes(response.into_body(), 1 << 16))
                .unwrap();
            (status, String::from_utf8_lossy(&body).to_string())
        };
        let notes = || {
            let r = skein::repos::load_repos()
                .into_iter()
                .find(|r| r.id == "notes")
                .unwrap();
            (r.identity, r.identity_reads_only)
        };

        let (status, body) = settings(
            "notes",
            serde_json::json!({ "identity": work, "identity_reads_only": true }),
        );
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("\"identity_reads_only\":true"), "{body}");
        assert_eq!(notes(), (Some(work.clone()), true));
        let (status, body) = settings("notes", serde_json::json!({ "identity_reads_only": false }));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(notes(), (Some(work.clone()), false), "in full");
        let (status, body) = settings(
            "notes",
            serde_json::json!({ "identity": "", "identity_reads_only": false }),
        );
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(notes(), (None, false), "none");

        let (status, why) = settings(
            "alpha",
            serde_json::json!({ "identity": work, "identity_reads_only": true }),
        );
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            why.contains("not a repo that lives only on this machine"),
            "{why}"
        );
        let alpha = skein::repos::load_repos()
            .into_iter()
            .find(|r| r.id == "alpha")
            .unwrap();
        assert_eq!((alpha.identity, alpha.identity_reads_only), (None, false));
        let _ = std::fs::remove_dir_all(&home);
    }
}

//! Git access for the fleet: what boxes have asked to write and been granted, the write
//! credentials and read token, the probe, and a box's git scope and privilege.

use super::*;

/// What boxes have asked to write, and what has already been granted.
///
/// Both in one response, because the question the panel answers is "who can write where" and a
/// pending ask and a live grant are two states of one answer. Reading the queue execs into the
/// sandbox; the grants are a host file, so they survive a fleet that is down.
pub(super) async fn api_git_grants() -> Answer<serde_json::Value> {
    blocking(git_grants).await.map(Json)
}

/// [`api_git_grants`], which reads a dozen files and can wait for the host's `gh` and for GitHub.
fn git_grants() -> serde_json::Value {
    let requests = skein::gitgate::fleet_requests();
    // **Your GitHub identity, per repository** (SKEIN-1179): which credential skein reads each
    // managed repository with and which it posts, merges and labels with — the same answer
    // `gitgate::credential_for_repo` gives every call about the repository, so the page cannot
    // describe a credential the calls do not use. The last source is the host's `gh` login,
    // which is a subprocess the first time it is asked.
    let identity = {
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
    };
    // The App's name, for its install link: kept when it was set up on the identities page, and
    // asked of GitHub once for an App whose id was typed into the settings (SKEIN-1709).
    let app_slug = skein::gitgate::app_slug();
    let on_record = skein::gitgate::grants_on_record();
    let pairs_unread = skein::gitgate::pair_grants_unread();
    let now = chrono::Utc::now();
    // The identities the credentials below belong to (SKEIN-1599): names, logins and committers,
    // never a token. Unreadable is `null`, with why in `identities_unread`, never an empty list.
    let identities = skein::gitgate::load_identities().ok();
    let identity_of = |id: &str| Some(identities.as_ref()?.holding(id)?.id.clone());
    serde_json::json!({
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
            "reads_only": g.reads_only,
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
        "credentials": skein::gitgate::write_credentials().iter().chain(
            &skein::gitgate::reading_credentials(),
        ).map(|c| serde_json::json!({
            "id": c.id,
            // For reading its repositories and never to push: what a grant for reading only is
            // served with.
            "reads_only": c.reads_only,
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
    })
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
    /// Store it for reading its repositories and never to push. One already stored so stays so
    /// whether this is sent or not.
    #[serde(default)]
    reads_only: bool,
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
/// **One for reading only is asked the other way round** (`gitgate::save_reading_token`): GitHub must
/// say it can fetch each repository and cannot push to it, and out of reach it is not saved.
///
/// **When GitHub turned the token down for an organisation's single sign-on, the refusal carries the
/// address GitHub gave, as `sso_url`** (SKEIN-1669). skein does not open the address: the page shows
/// it as a link.
pub(super) async fn api_git_credential(
    Json(r): Json<CredentialReq>,
) -> Result<StatusCode, Refused> {
    let token = r
        .token
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    // An empty token forgets the one stored, which is taken back as a removed one is.
    let forgets = r.token.as_deref().is_some_and(|t| t.trim().is_empty());
    let save = move || {
        let identity = r
            .identity
            .as_deref()
            .map(str::trim)
            .filter(|i| !i.is_empty());
        let reading = skein::gitgate::reading_credentials()
            .iter()
            .any(|c| c.id == r.id);
        if r.reads_only || reading {
            return skein::gitgate::save_reading_token(
                identity,
                &r.id,
                &r.label,
                &r.repos,
                r.token.as_deref(),
            );
        }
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
    };
    blocking(save).await?.map_err(turned_down)?;
    if forgets {
        for problem in blocking(withdraw_from_every_box).await? {
            eprintln!("skein: git token for {problem}");
        }
    }
    refresh_every_box_behind();
    Ok(StatusCode::NO_CONTENT)
}

/// A token GitHub turned down: 400, with GitHub's single sign-on address as `sso_url` when it gave
/// one. The address is checked again where it leaves: only a page on github.com
/// ([`skein::gitgate::sso_url_to_show`]).
fn turned_down(e: skein::gitgate::Refusal) -> Refused {
    match skein::gitgate::sso_url_to_show(&e.sso_url) {
        "" => bad(e.why),
        url => bad(e.why.as_str()).with("sso_url", url),
    }
}

/// What a write to an identity answers with: what the page lists it by, and nothing of its
/// credentials, which `GET /api/fleet/git-grants` describes.
fn identity_answer(i: skein::gitgate::Identity) -> serde_json::Value {
    serde_json::json!({
        "id": i.id,
        "name": i.name,
        "commit_name": i.commit_name,
        "commit_email": i.commit_email,
    })
}

/// Make a GitHub identity that holds nothing yet (SKEIN-1668): `{name, commit_name?,
/// commit_email?}`. Answers the identity with the id skein gave it, or 400 with the reason.
pub(super) async fn api_identity_create(
    Json(r): Json<skein::gitgate::IdentityEdit>,
) -> Answer<serde_json::Value> {
    answered(bad, move || {
        skein::gitgate::create_identity(&r).map(identity_answer)
    })
    .await
}

/// Rename an identity or change who it commits as (SKEIN-1668): any of `{name, commit_name,
/// commit_email}`, and a field left out is left alone. Its id stays, so nothing recorded under it
/// moves (`gitgate::edit_identity`), and no box is touched: a running box commits as before until
/// it restarts.
pub(super) async fn api_identity_edit(
    Path(id): Path<String>,
    Json(r): Json<skein::gitgate::IdentityEdit>,
) -> Answer<serde_json::Value> {
    answered(bad, move || {
        skein::gitgate::edit_identity(&id, &r).map(identity_answer)
    })
    .await
}

/// Put the GitHub App this machine is set up with under an identity (SKEIN-1668). It leaves the
/// identity that held it, so every box is refreshed behind the answer: the boxes of the one gain
/// what the App gives, and the boxes of the other lose it.
pub(super) async fn api_identity_app(Path(id): Path<String>) -> Answer<serde_json::Value> {
    let now = answered(bad, move || {
        skein::gitgate::set_app_identity(&id).map(identity_answer)
    })
    .await?;
    refresh_every_box_behind();
    Ok(now)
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
pub(super) async fn api_github_app_setup(
    Json(r): Json<AppSetupReq>,
) -> Answer<impl serde::Serialize> {
    let made = answered(bad, move || {
        skein::gitgate::set_up_app(&r.app_id, &r.key, r.identity.as_deref())
    })
    .await?;
    refresh_every_box_behind();
    Ok(made)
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
///
/// What a repository waiting for its identity is refused is said once, not at every refresh
/// (`gitgate::unchosen_said_once`).
pub(super) fn refresh_every_box_for_the_log() -> Vec<String> {
    in_every_box(|name| {
        skein::gitgate::unchosen_said_once(name, skein::gitgate::refresh_tokens(name))
    })
}

/// `act` on each placed box, and what each said, under its name.
fn in_every_box(act: impl Fn(&str) -> Vec<String>) -> Vec<String> {
    let placed = match skein::place::placed_boxes(&skein::place::fleet_sandbox()) {
        Ok(placed) => placed,
        Err(why) => return vec![format!("skein cannot list its placement records: {why}")],
    };
    placed
        .names()
        .flat_map(|name| {
            act(name)
                .into_iter()
                .map(move |problem| format!("{name}: {problem}"))
        })
        .collect()
}

/// [`refresh_every_box_for_the_log`] after a token is stored: boxes whose repo it now covers are given it
/// without waiting for the next tick. Not waited for — minting is round trips to GitHub, and the
/// save has already been checked — so what went wrong is logged, as the tick logs it.
pub(super) fn refresh_every_box_behind() {
    tokio::task::spawn_blocking(|| {
        for problem in refresh_every_box_for_the_log() {
            eprintln!("skein: git token for {problem}");
        }
    });
}

/// The tokens of a box just opened again, refreshed without keeping its terminal waiting: it was
/// started on those it had (`gitgate::fit_tokens_to_route`).
pub(super) fn refresh_box_behind(name: skein::util::Name) {
    tokio::task::spawn_blocking(move || {
        let problems = skein::gitgate::refresh_tokens(&name);
        for problem in skein::gitgate::unchosen_said_once(&name, problems) {
            eprintln!("skein: git token for {name}: {problem}");
        }
    });
}

/// What every box has of a token that was forgotten, taken back, asking GitHub nothing.
fn withdraw_from_every_box() -> Vec<String> {
    in_every_box(skein::gitgate::withdraw_now)
}

/// [`withdraw_from_every_box`], **waited for**, so the reply comes
/// once it is out of all of them, and what could not be is the reply (SKEIN-1278). `problems` is empty
/// when there was nothing to say. What each box is given in its
/// place follows behind the reply.
async fn withdrawn_from_every_box() -> Answer<serde_json::Value> {
    let problems = blocking(withdraw_from_every_box).await?;
    refresh_every_box_behind();
    Ok(Json(serde_json::json!({ "problems": problems })))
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
pub(super) async fn api_git_read_token(Json(r): Json<ReadTokenReq>) -> Result<Response, Refused> {
    let forgets = r.token.trim().is_empty();
    blocking(move || skein::gitgate::set_read_pat(&r.token))
        .await?
        .map_err(bad)?;
    // Reads are placed by the same sweep that places writes, so a token stored now reaches the
    // boxes without waiting for the next tick — and one forgotten is taken back before the reply,
    // as a forgotten write token is.
    if forgets {
        return Ok(withdrawn_from_every_box().await.into_response());
    }
    refresh_every_box_behind();
    Ok(StatusCode::NO_CONTENT.into_response())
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
) -> Answer<serde_json::Value> {
    let typed = super::typed_name(&body);
    blocking(move || {
        skein::gitgate::credential_removal_refused(&id, typed.as_deref())?;
        skein::gitgate::remove_write_credential(&id)
    })
    .await?
    .map_err(bad)?;
    withdrawn_from_every_box().await
}

/// Ask GitHub whether a token could actually be issued for each managed repo.
///
/// Its own route rather than a field on the panel's GET, because it spends real round trips — one
/// per repo — and the panel is polled. This only ever runs on a click.
pub(super) async fn api_git_probe() -> Answer<Vec<skein::gitgate::ProbeResult>> {
    let tried = blocking(skein::gitgate::probe_credentials).await.map(Json);
    skein::reconcile::happened(skein::reconcile::Happened::Credentials);
    tried
}

/// Withdraw a grant. Effective immediately for the decision, and within a tick for the token.
pub(super) async fn api_git_grant_revoke(
    BoxName(name): BoxName,
    Path((_, repo)): Path<(String, String)>,
) -> Result<StatusCode, Refused> {
    // The repo arrives percent-encoded (`owner%2Fname`) because it is one path segment holding a
    // slash. axum decodes it before it reaches here.
    let of = name.clone();
    let done = blocking(move || skein::gitgate::revoke(&of, &repo)).await;
    // Whatever it answered: a revoke can end the grant and still have something to say.
    tokio::task::spawn_blocking(move || skein::gitgate::refresh_tokens(&name));
    done?.map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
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
pub(super) async fn api_git_pair_withdraw(Json(r): Json<PairReq>) -> Result<StatusCode, Refused> {
    blocking(move || skein::gitgate::withdraw_pair(&r.from, &r.repo))
        .await?
        .map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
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
        let edit = |v: serde_json::Value| -> skein::gitgate::IdentityEdit {
            serde_json::from_value(v).unwrap()
        };

        // Made, with the id skein gave it and nothing of its credentials.
        let (status, body) = answer_of(api_identity_create(Json(edit(serde_json::json!({
            "name": "Work", "commit_name": "W K", "commit_email": "wk@example.com",
        })))));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({
                "id": "work", "name": "Work", "commit_name": "W K", "commit_email": "wk@example.com",
            })
        );
        let (status, why) = answer_of(api_identity_create(Json(edit(
            serde_json::json!({ "name": "work" }),
        ))));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            why.contains("already have an identity called work"),
            "{why}"
        );
        answer_of(api_identity_create(Json(edit(
            serde_json::json!({ "name": "Lab" }),
        ))));

        // Renamed: the id in the path stays, and the committer it was not sent is as it was.
        let (status, body) = answer_of(api_identity_edit(
            Path("work".into()),
            Json(edit(serde_json::json!({ "name": "Day job" }))),
        ));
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
        let (status, why) = answer_of(api_identity_edit(
            Path("gone".into()),
            Json(edit(serde_json::json!({ "name": "X" }))),
        ));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(why.contains("no identity"), "{why}");

        // A token's entry filed under the identity the page names, not the first one.
        let (status, why) = answer_of(api_git_credential(Json(
            serde_json::from_value(serde_json::json!({
                "id": "lab-pat", "label": "Lab", "repos": ["acme/other"], "identity": "lab",
            }))
            .unwrap(),
        )));
        assert_eq!(status, StatusCode::NO_CONTENT, "{why}");
        assert_eq!(
            skein::gitgate::identity_of_credential("lab-pat").as_deref(),
            Some("lab")
        );

        // A repo moved by its settings route, and an identity that is not one refused.
        let settings = |v: serde_json::Value| {
            answer_of(api_set_repo_settings(
                Path("alpha".into()),
                Json(serde_json::from_value(v).unwrap()),
            ))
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
        let (status, why) = answer_of(api_identity_app(Path("work".into())));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(why.contains("no GitHub App set up yet"), "{why}");
        let mut config = skein::config::load_config();
        config.github_app_id = "123".into();
        skein::config::save_config(&config).unwrap();
        let (status, body) = answer_of(api_identity_app(Path("work".into())));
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

    /// **A write to an identity, a token or a grant that waits for its lock keeps no other request
    /// waiting**: this runtime has one thread, as every terminal of a one-core fleet shares one.
    ///
    /// What would make it fail: any of these run on the runtime's own thread.
    #[test]
    fn a_write_waiting_for_a_lock_holds_up_nothing_else() {
        use std::future::Future;
        use std::pin::Pin;
        let _env = super::env_lock();
        let home = super::scratch_dir("git-lock");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
        let named =
            |name: &str| Json(serde_json::from_value(serde_json::json!({ "name": name })).unwrap());
        type Asked = Pin<Box<dyn Future<Output = StatusCode> + Send>>;
        fn asked<R: IntoResponse>(it: impl Future<Output = R> + Send + 'static) -> Asked {
            Box::pin(async { it.await.into_response().status() })
        }
        let name = skein::util::Name::new("alpha-one").unwrap();
        let of = Path(("alpha-one".to_string(), "acme/alpha".to_string()));
        let token = ReadTokenReq {
            token: "skein-test-read".into(),
        };
        let typed = axum::body::Bytes::from(r#"{"name":"none"}"#);
        // In this order: the second and third write to what the first made.
        let writes: Vec<(&str, Asked)> = vec![
            ("make", asked(api_identity_create(named("Work")))),
            (
                "edit",
                asked(api_identity_edit(Path("work".into()), named("Day"))),
            ),
            ("app", asked(api_identity_app(Path("work".into())))),
            ("read token", asked(api_git_read_token(Json(token)))),
            (
                "remove",
                asked(api_git_credential_remove(Path("none".into()), typed)),
            ),
            ("revoke", asked(api_git_grant_revoke(BoxName(name), of))),
        ];
        let mut config = skein::config::load_config();
        config.github_app_id = "123".into();
        skein::config::save_config(&config).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for (what, write) in writes {
            let identities = skein::state::locks::identities(&home);
            let held = skein::state::locks::take(&identities).unwrap();
            let grants = skein::state::access::grants_path(&home);
            let (holds, holding) = std::sync::mpsc::channel();
            let let_go = std::thread::spawn(move || {
                skein::state::access::update_grants(&grants, |_| {
                    holds.send(()).unwrap();
                    std::thread::sleep(Duration::from_secs(1));
                    Ok(false)
                })
                .unwrap();
                drop(held);
            });
            holding.recv().unwrap();
            let began = std::time::Instant::now();
            let (other, status) = runtime.block_on(async {
                let write = tokio::spawn(write);
                tokio::time::sleep(Duration::from_millis(50)).await;
                (began.elapsed(), write.await.unwrap())
            });
            let_go.join().unwrap();
            assert!(status.is_success(), "{what}: {status}");
            assert!(
                began.elapsed() >= Duration::from_millis(900),
                "{what} did not wait"
            );
            assert!(
                other < Duration::from_millis(700),
                "{what} held up another for {other:?}"
            );
        }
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
            answer_of(api_set_repo_settings(
                Path(id.into()),
                Json(serde_json::from_value(v).unwrap()),
            ))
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

//! The repositories skein manages: listing, adding, removing, archiving and pulling one, its settings and
//! module notes, and the runtimes a box can run.

use super::*;

/// A repo's own settings. Absent field = leave it alone; empty string = clear it. One request can
/// carry all of them, so the settings pane saves a card, not a keystroke.
#[derive(Deserialize)]
pub(super) struct RepoSettingsReq {
    /// a Plane project URL or bare uuid — what this repo's tracker tokens bind to
    plane_project: Option<String>,
    /// which work-tracking connection this repo claims through, by id; empty = not tracked
    sync_connection: Option<String>,
    /// the branch a new box of this repo starts from; empty = the remote's default
    base_branch: Option<String>,
    /// the kinds of project this repo is, which decide its boxes' shared caches (SKEIN-1373):
    /// absent = leave them alone, `null` = read them off each box's checkout again, a list = the
    /// owner's choice, `[]` included
    #[serde(default, deserialize_with = "present")]
    kinds: Option<Option<Vec<String>>>,
    /// The GitHub identity that acts for it: its Identity menu on the identities page (SKEIN-1668),
    /// its own page and its Inbox row. `""` is the owner's choice that none does (SKEIN-2031).
    #[serde(default)]
    identity: Option<String>,
    /// Which of its identity's tokens allowed for it it pushes with, by id; empty = the first one
    /// ticked (`gitgate::set_repo_token`, SKEIN-1988). Set after `identity`, so one request can do both.
    #[serde(default)]
    token: Option<String>,
    /// For a repo that lives only on this machine: whether its identity is for reading only
    /// (SKEIN-1605). With `identity`, its page's "GitHub identity": an id in full, an id for
    /// reading only, or `""` for none (`gitgate::set_local_identity`). Refused for any other repo.
    #[serde(default)]
    identity_reads_only: Option<bool>,
    /// Heavy jobs may run on other machines (SKEIN-1800): absent = leave it alone.
    #[serde(default)]
    jobs_may_leave: Option<bool>,
}

/// A field that is present, `null` or not, as `Some`: so `kinds` can tell "leave it alone" (absent,
/// the serde default) from "clear it" (`null`), which a plain `Option` reads as one thing.
fn present<'de, D, T>(de: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(de).map(Some)
}

pub(super) async fn api_set_repo_settings(
    Path(id): Path<String>,
    Json(req): Json<RepoSettingsReq>,
) -> Response {
    // Off the async workers: a change of connection revokes its boxes' old tokens, a request to
    // each one's gateway (SKEIN-1753).
    let saved = tokio::task::spawn_blocking(move || save_repo_settings(&id, &req)).await;
    match saved {
        // The record, as before, and what became of its boxes' tokens beside it, for the page to
        // say under the row that changed.
        Ok(Ok((repo, retired))) => {
            let mut value = serde_json::to_value(&repo).unwrap_or_else(|_| serde_json::json!({}));
            if let Some(fields) = value.as_object_mut() {
                if retired != skein::tracking::TokensRetired::default() {
                    fields.insert(
                        "tracking".into(),
                        serde_json::to_value(&retired).unwrap_or_default(),
                    );
                }
            }
            Json(value).into_response()
        }
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

/// Save what `req` sends of repo `id`'s settings, all of it or none (SKEIN-2080): one refused leaves
/// the record, and its boxes' tracker tokens, as they were.
fn save_repo_settings(
    id: &str,
    req: &RepoSettingsReq,
) -> Result<(skein::repos::Repo, skein::tracking::TokensRetired), String> {
    // Read once, before the repo list's lock is taken.
    let ids = skein::gitgate::load_identities();
    let saved = skein::repos::set_repo_settings_and(
        id,
        req.plane_project.as_deref(),
        req.sync_connection.as_deref(),
        |repo| {
            if let Some(branch) = &req.base_branch {
                skein::repos::put_base_branch(repo, branch)?;
            }
            if let Some(on) = req.jobs_may_leave {
                repo.jobs_may_leave = on;
            }
            if let Some(kinds) = &req.kinds {
                skein::repos::put_kinds(repo, kinds.as_deref())?;
            }
            // Whose repo it is, by the writer a token given to it uses. A repo that lives only on
            // this machine has no identity that reaches it, so it is the owner's choice, in full,
            // for reading only or none, and is set by its own rules.
            if repo.machine_only && (req.identity.is_some() || req.identity_reads_only.is_some()) {
                skein::gitgate::put_local_identity(
                    repo,
                    &ids,
                    req.identity.as_deref(),
                    req.identity_reads_only,
                )?;
            } else if req.identity_reads_only.is_some() {
                return Err(format!(
                    "{id} is not a repo that lives only on this machine: a repo on GitHub acts as \
                     the identity that reaches it, in full"
                ));
            } else if let Some(identity) = &req.identity {
                skein::gitgate::put_repo_identity(repo, &ids, identity)?;
            }
            if let Some(token) = &req.token {
                skein::gitgate::put_repo_token(repo, &ids, token)?;
            }
            Ok(())
        },
    )?;
    // Its boxes' tokens are re-placed from the new identity behind the answer; a running box
    // commits as before until it restarts.
    if req.identity.is_some() || req.identity_reads_only.is_some() || req.token.is_some() {
        refresh_every_box_behind();
    }
    Ok(saved)
}

/// List the repos skein manages, each with the GitHub repository it maps to as `slug`.
///
/// `slug` is resolved here rather than in the browser because `source` is not always the answer: an
/// entry registered before a path stopped being registrable holds a path, and the remote it really
/// fetches lives in the mirror's `origin` — a `git` call only the host can make. A browser parsing
/// `source` alone disagreed with the host about the same repo. Empty string ⇒ no GitHub remote.
pub(super) async fn api_repos() -> Json<Vec<serde_json::Value>> {
    // Why each repository's CI is not watched, from what the last tick kept (SKEIN-1920).
    let ci = skein::ci::not_watched();
    Json(
        skein::repos::load_repos()
            .into_iter()
            .map(|r| {
                let slug = skein::gitgate::repo_slug(&r).unwrap_or_default();
                let mut value = serde_json::to_value(&r).unwrap_or_else(|_| serde_json::json!({}));
                if let Some(fields) = value.as_object_mut() {
                    // Its CI, when skein cannot read it: the page's quiet line, never an Inbox row.
                    if let Some(not) = ci.get(&slug) {
                        fields.insert("ci".into(), serde_json::to_value(not).unwrap_or_default());
                    }
                    fields.insert("slug".into(), serde_json::Value::String(slug));
                    // A move's two halves in the words and the code the page shows, from the
                    // functions the command line says them with, so the page has no copy of either.
                    if let Some(gone) = &r.moving {
                        let to = skein::repos::move_to_text(&gone.to);
                        fields.insert("moved_to".into(), serde_json::Value::String(to));
                    }
                    if let Some(arrival) = &r.arrival {
                        let code = skein::repos::arrival_code(&arrival.bundle);
                        fields.insert("arrival_code".into(), serde_json::Value::String(code));
                    }
                    // Each branch the master copy moved backwards, kept in the mirror at its old tip
                    // (SKEIN-1695): read from the record the last fetch wrote, never fetched here.
                    if r.machine_only {
                        fields.insert("moved_back".into(), skein::repos::moved_back_view(&r.id));
                    }
                }
                value
            })
            .collect(),
    )
}

/// The add of a repo that lives only on this machine (SKEIN-1660): what to call it and what it
/// starts from.
#[derive(Deserialize)]
pub(super) struct AddLocalReq {
    /// The repo's name, which is its id: there is no URL to take one from.
    #[serde(default)]
    name: String,
    /// `empty`, `folder` or `copy`.
    #[serde(default)]
    start: String,
    /// For `folder`: the ticket the folder's files were uploaded under
    /// (`POST /api/repo-folders/:ticket`).
    #[serde(default)]
    upload: String,
    /// For `copy`: the git URL to copy once.
    #[serde(default)]
    from: String,
}

#[derive(Deserialize)]
pub(super) struct AddRepoReq {
    /// The remote to add. Empty only with `local`.
    #[serde(default)]
    source: String,
    /// Or: a repo with no remote, kept only on this machine. Sent instead of `source`, and with
    /// no token, credential or identity: such a repo has no GitHub side for one to act on.
    #[serde(default)]
    local: Option<AddLocalReq>,
    #[serde(default)]
    id: String,
    /// **Read only so that it can be refused** (SKEIN-535). Kept on the struct rather than deleted
    /// because serde ignores a field it does not know: dropping it would make a request that names
    /// a store succeed while quietly getting skein's own, which is the one outcome worse than the
    /// bug being fixed here.
    #[serde(default)]
    store: String,
    /// A write token pasted into the add dialog, which the clone uses and which is stored only once
    /// that clone has worked (SKEIN-1231). Never echoed: no response or log carries it.
    #[serde(default)]
    token: String,
    /// Or: the id of a stored credential to reuse for this repo — a token entered once, never
    /// pasted again (SKEIN-1599). Checked for push access to this repo before the clone uses it,
    /// and ticked for it only after the clone works. Wins over `token` when both are sent: the
    /// page sends one, and reuse is the choice that states its cost before it is made.
    #[serde(default)]
    credential: String,
    /// What `credential` was called before identities (SKEIN-1231's "share"), still read so a
    /// page loaded before the upgrade adds its repo rather than adding it with no token. Ignored
    /// when `credential` is sent.
    #[serde(default)]
    share: String,
    /// The GitHub identity the owner picked in the add dialog, by id (SKEIN-1603). Recorded on
    /// the repo when the add itself gave it none: a credential chosen above already names its
    /// identity, and the one identity that alone reaches the repo is chosen by the add. What this
    /// settles is the case the add leaves open, two identities that both reach it, because the
    /// owner has just said which. Never over an identity the add did record.
    #[serde(default)]
    identity: String,
}

/// Register a repo: clone its remote, provision its store + kit, record it. A path is a 400, from
/// `add_repo`. `git clone` can take a while, so run the blocking work off the async runtime.
///
/// **`store` is refused** (SKEIN-535, SKEIN-1607): a repo's store is always skein's own, and
/// `add_repo` takes none. Taken as a path, `{"store":"/tmp/outside/evilstore"}` over HTTP would
/// have a whole `.claude` tree scaffolded wherever it points.
///
/// **Refused rather than ignored.** Silently substituting skein's managed store for the one the
/// caller named would be the server telling a caller its instruction was obeyed when it was not.
pub(super) async fn api_add_repo(Json(mut r): Json<AddRepoReq>) -> Response {
    if let Some(local) = r.local.take() {
        return add_local_repo(local, &r).await;
    }
    if r.source.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "missing source").into_response();
    }
    if !r.store.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "`store` is not accepted: a repo's store is always skein's own, under its home.\n  \
             Leave `store` out and skein makes one.",
        )
            .into_response();
    }
    // A token for a remote that is not on GitHub has nothing to be filed under. The repo is added
    // without it and the page is told, as the dialog's hint promises — the person has already been
    // warned that such a repo cannot push, and pressed Add anyway.
    let source = r.source.trim().to_string();
    let token = r.token.trim().to_string();
    let share = match r.credential.trim() {
        "" => r.share.trim().to_string(),
        chosen => chosen.to_string(),
    };
    let picked = r.identity.trim().to_string();
    let chose = !token.is_empty() || !share.is_empty();
    let token_note = match chose && skein::gitgate::slug_from_url(&source).is_none() {
        true => "no token was saved for it: this is not a GitHub repository, and skein files a \
                 write token under the GitHub repository it covers"
            .to_string(),
        false => String::new(),
    };
    let (token, share) = match token_note.is_empty() {
        true => (token, share),
        false => (String::new(), String::new()),
    };
    let res = tokio::task::spawn_blocking(move || {
        let id = (!r.id.trim().is_empty()).then(|| r.id.trim().to_string());
        let chosen = match (share.is_empty(), token.is_empty()) {
            (false, _) => skein::repos::AddToken::Credential(&share),
            (true, false) => skein::repos::AddToken::Paste(&token),
            (true, true) => skein::repos::AddToken::None,
        };
        let repo = skein::repos::add_repo_with_token(&source, id.as_deref(), chosen)?;
        Ok::<_, String>(record_picked_identity(repo, &picked))
    })
    .await;
    match res {
        Ok(Ok(repo)) => {
            // The repository this maps to, answered once the repo is registered rather than left to
            // the browser to parse out of what was typed — the host and the page agreeing on one
            // slug is what lets a write token offered in the dialog be stored against the right repo.
            let slug = skein::gitgate::repo_slug(&repo).unwrap_or_default();
            Json(serde_json::json!({
                "repo": repo, "slug": slug, "token_note": token_note,
            }))
            .into_response()
        }
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("join: {e}")).into_response(),
    }
}

/// `POST /api/repos` with `local`: a repo that lives only on this machine
/// (`skein::repos::add_machine_only_repo`). Answers what an add of a remote answers, with no slug
/// and no warning, and `kept` when a master copy from a removed repo of this name was used again.
///
/// Refused when the request also names a remote, a token, a credential, an identity or a store:
/// each is something this repo will not have, and adding it while dropping one of them would
/// tell the caller it was obeyed.
async fn add_local_repo(local: AddLocalReq, r: &AddRepoReq) -> Response {
    let also = [
        ("source", &r.source),
        ("token", &r.token),
        ("credential", &r.credential),
        ("share", &r.share),
        ("identity", &r.identity),
        ("store", &r.store),
    ]
    .iter()
    .filter(|(_, v)| !v.trim().is_empty())
    .map(|(k, _)| format!("`{k}`"))
    .collect::<Vec<_>>();
    if !also.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            format!(
                "a repo that lives only on this machine has no remote, and is given a GitHub \
                 identity on its page once it is added, so it takes no {}. Nothing was added.",
                also.join(" or ")
            ),
        )
            .into_response();
    }
    let name = local.name.trim().to_string();
    if name.is_empty() {
        return (StatusCode::BAD_REQUEST, "name the repo").into_response();
    }
    let start = local.start.trim().to_string();
    let upload = local.upload.trim().to_string();
    let from = local.from.trim().to_string();
    let res = tokio::task::spawn_blocking(move || {
        use skein::repos::LocalStart;
        // The ticket is in hand until the add ends, so the sweep of unfinished uploads
        // (`repos::sweep_folder_uploads`) cannot take the folder from under it.
        let folder;
        let start = match start.as_str() {
            "empty" => LocalStart::Empty,
            "folder" => {
                folder = skein::repos::hold_folder_upload(&upload)?;
                let folder = folder.dir();
                if !folder.is_dir() {
                    return Err(format!(
                        "no folder was uploaded for {name}: choose the folder again"
                    ));
                }
                LocalStart::Folder(folder)
            }
            "copy" => LocalStart::Copy(&from),
            other => {
                return Err(format!(
                    "{other:?} is not a way to start a repo: `empty`, `folder` or `copy`"
                ))
            }
        };
        let added = skein::repos::add_machine_only_repo(&name, start)?;
        // Read once and done with: the repo's history holds the files now.
        if let LocalStart::Folder(_) = start {
            skein::repos::discard_folder_upload(&upload);
        }
        Ok(added)
    })
    .await;
    match res {
        Ok(Ok(added)) => Json(serde_json::json!({
            "repo": added.repo, "warning": null, "slug": "", "token_note": "", "kept": added.kept,
        }))
        .into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("join: {e}")).into_response(),
    }
}

/// Give a just-added repo the identity the owner picked, when the add gave it none (see
/// [`AddRepoReq::identity`]). Best effort, as the add's own record of a chosen token is: the repo
/// is added and cloned either way, and a record that could not be written is said in the log. A repo
/// already here that the owner set to no identity keeps that.
fn record_picked_identity(repo: skein::repos::Repo, picked: &str) -> skein::repos::Repo {
    if picked.is_empty() || repo.identity.is_some() || repo.no_identity {
        return repo;
    }
    // One that cannot be looked up is recorded as picked: the page offered it from the list skein
    // last read, and one that is gone says so once the list reads again.
    let known = skein::gitgate::load_identities()
        .map(|ids| ids.identities.iter().any(|i| i.id == picked))
        .unwrap_or(true);
    if !known {
        eprintln!(
            "skein: {} was added with no identity: the one picked, {picked:?}, is not one of yours",
            repo.id
        );
        return repo;
    }
    let id = repo.id.clone();
    let wrote = skein::repos::update_repos(|repos| {
        let Some(r) = repos.iter_mut().find(|r| r.id == id) else {
            return Err(skein::repos::no_such_repo(&id));
        };
        if r.identity.is_none() && !r.no_identity {
            r.identity = Some(picked.to_string());
            r.identity_candidates.clear();
            r.identity_note.clear();
        }
        Ok(r.clone())
    });
    match wrote {
        Ok(r) => r,
        Err(why) => {
            eprintln!("skein: could not record {id} under identity {picked}: {why}");
            repo
        }
    }
}

/// The repo's boxes as the board lists them: the one list both Remove and Archive act on, and the
/// one `skein remove` reads too (`cmd_remove`), so the page and the command delete the same boxes.
fn boxes_of_repo(id: &str) -> Vec<String> {
    load_views()
        .into_iter()
        .filter(|v| v.repo == id)
        .map(|v| v.name)
        .collect()
}

/// Remove a repo from skein (SKEIN-1604): [`skein::repos::remove_repo_and_boxes`], its boxes
/// first, each deleted as a box's own Delete deletes it ([`skein::sandbox::destroy_box`]), then its
/// registration.
///
/// It needs its id typed, `{"name": "<repo>"}`, checked before anything is touched (SKEIN-1944).
/// Answers `{repo, deleted, warnings}`, or the reason with the status: 404 for no such repo, 400
/// for a name not typed, 409 for a box that could not be deleted.
pub(super) async fn api_remove_repo(Path(id): Path<String>, body: axum::body::Bytes) -> Response {
    use skein::repos::RemoveRefused;
    let body = serde_json::from_slice::<serde_json::Value>(&body).ok();
    let typed = body
        .as_ref()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string));
    // `{"confirm": "flag"}` is `skein remove`, which asks for `--confirm <repo>` rather than a
    // typed name, so its refusal names the flag (SKEIN-1519).
    let how = match body.as_ref().and_then(|v| v["confirm"].as_str()) {
        Some("flag") => skein::repos::Confirm::Flag,
        _ => skein::repos::Confirm::Typed,
    };
    let r = tokio::task::spawn_blocking(move || {
        skein::repos::remove_repo_and_boxes(
            &id,
            &boxes_of_repo(&id),
            typed.as_deref(),
            how,
            |name: &str| skein::sandbox::destroy_box(&skein::util::Name::checked(name)?),
        )
    })
    .await;
    match r {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(refused)) => {
            let status = match &refused {
                RemoveRefused::NotFound(_) => StatusCode::NOT_FOUND,
                RemoveRefused::Unconfirmed(_) | RemoveRefused::Unwritten(_) => {
                    StatusCode::BAD_REQUEST
                }
                RemoveRefused::BoxStayed(_) => StatusCode::CONFLICT,
            };
            (status, refused.why().to_string()).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Archive or unarchive a repo (SKEIN-1657): `{"archived": true}` stops its running boxes, takes
/// the GitHub tokens out of every box of it (SKEIN-1667) and keeps everything else
/// ([`skein::repos::archive_repo`]); `{"archived": false}` lets its boxes start again and starts
/// none, and each is given its tokens when it starts. Answers `{repo, stopped, warnings}`.
pub(super) async fn api_archive_repo(
    Path(id): Path<String>,
    Json(req): Json<ArchiveReq>,
) -> Response {
    let r = tokio::task::spawn_blocking(move || match req.archived {
        true => {
            let live = skein::fleet::fleet_liveness();
            let boxes = boxes_of_repo(&id);
            let running: Vec<String> = boxes
                .iter()
                .filter(|n| live.get(*n).copied().unwrap_or(false))
                .cloned()
                .collect();
            skein::repos::archive_repo(&id, &boxes, &running, |name: &str| {
                skein::sandbox::stop_box(
                    &skein::util::Name::checked(name)?,
                    skein::reports::StopReason::Archive,
                )
            })
        }
        false => skein::repos::set_archived(&id, false).map(|repo| skein::repos::ArchivedRepo {
            repo,
            stopped: Vec::new(),
            warnings: Vec::new(),
        }),
    })
    .await;
    match r {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// `POST /api/repos/:id/check-master`: fetch a machine-only repo's mirror from its master copy now,
/// so a page can see that an old tip was put back without waiting for a box to start (SKEIN-1695).
/// Answers `{"moved_back": [...]}` as `GET /api/repos` gives it.
pub(super) async fn api_check_master(Path(id): Path<String>) -> Response {
    let r = tokio::task::spawn_blocking(move || {
        let repo = machine_only_repo(&id)?;
        skein::repos::fetch_mirror(&repo)?;
        Ok::<_, String>(skein::repos::moved_back_view(&id))
    })
    .await;
    match r {
        Ok(Ok(v)) => Json(serde_json::json!({ "moved_back": v })).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// What Accept sends: the branch, and the master copy's tip for it as the page showed it, absent
/// or `null` for a branch the master copy deleted.
#[derive(Deserialize)]
pub(super) struct AcceptHistoryReq {
    branch: String,
    #[serde(default)]
    now: Option<String>,
}

/// `POST /api/repos/:id/accept-history`: move the mirror to the master copy's new history for one
/// branch (`repos::accept_new_history`), and answer what is still moved backwards.
pub(super) async fn api_accept_history(
    Path(id): Path<String>,
    Json(req): Json<AcceptHistoryReq>,
) -> Response {
    let r = tokio::task::spawn_blocking(move || {
        let repo = machine_only_repo(&id)?;
        skein::repos::accept_new_history(&repo, &req.branch, req.now.as_deref())?;
        Ok::<_, String>(skein::repos::moved_back_view(&id))
    })
    .await;
    match r {
        Ok(Ok(v)) => Json(serde_json::json!({ "moved_back": v })).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

fn machine_only_repo(id: &str) -> Result<skein::repos::Repo, String> {
    skein::repos::load_repos()
        .into_iter()
        .find(|r| r.id == id && r.machine_only)
        .ok_or_else(|| format!("skein has no repo called {id} that lives only on this machine."))
}

#[derive(Deserialize)]
pub(super) struct ArchiveReq {
    archived: bool,
}

/// What a move's routes are given: the code carried from the other machine, or the repo's name
/// typed again. Absent is empty, which each function refuses in its own words.
#[derive(Deserialize, Default)]
pub(super) struct MovedReq {
    #[serde(default)]
    code: String,
    #[serde(default)]
    name: String,
}

/// A move's answer: the value, or the function's reason as a 400.
async fn moved_answer<T: serde::Serialize + Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// On the machine a repo was moved from, record that it arrived (`docs/designs/move-a-repo.md`
/// §6), given `{"code"}`, the code the import there ended with: [`skein::repos::confirm_arrival`],
/// as `skein repo-arrived` does. Answers `{"answer"}`, the code that starts it there.
pub(super) async fn api_record_arrival(
    Path(id): Path<String>,
    Json(req): Json<MovedReq>,
) -> Response {
    moved_answer(move || {
        skein::repos::confirm_arrival(&id, &req.code)
            .map(|answer| serde_json::json!({ "answer": answer }))
    })
    .await
}

/// On the machine a repo was moved to, start it, given `{"code"}`, the machine it left's answer:
/// [`skein::sandbox::start_arrived_repo`], as `skein unarchive <id> --arrived` does. Answers
/// `{repo, started, warnings}`.
pub(super) async fn api_finish_arrival(
    Path(id): Path<String>,
    Json(req): Json<MovedReq>,
) -> Response {
    moved_answer(move || skein::sandbox::start_arrived_repo(&id, &req.code)).await
}

/// What deleting the copy a move left here removes: [`skein::repos::copy_left_behind`] over the
/// boxes `skein delete-copy` lists ([`skein::volume::repo_boxes`]), as
/// `{"paths": [{path, bytes, size}], "bytes", "size"}`, each size in the words the command line
/// lists it in ([`skein::repos::sized`]). Refused for a repo whose move has not arrived.
pub(super) async fn api_copy_left_behind(Path(id): Path<String>) -> Response {
    moved_answer(move || {
        let listed = skein::repos::copy_left_behind(&id, &skein::volume::repo_boxes(&id))?;
        let total: u64 = listed.iter().map(|(_, bytes)| bytes).sum();
        let paths: Vec<serde_json::Value> = listed
            .iter()
            .map(|(path, bytes)| {
                serde_json::json!({
                    "path": path.display().to_string(),
                    "bytes": bytes,
                    "size": skein::repos::sized(*bytes),
                })
            })
            .collect();
        Ok(serde_json::json!({
            "paths": paths,
            "bytes": total,
            "size": skein::repos::sized(total),
        }))
    })
    .await
}

/// Bring back the copy a move left here, given `{"name"}`, the repo's id typed again after the
/// warning that both machines will work on it: [`skein::repos::bring_back`], as `skein bring-back
/// <id> --confirm <id>` does. Answers the repo's record.
pub(super) async fn api_bring_back(Path(id): Path<String>, Json(req): Json<MovedReq>) -> Response {
    moved_answer(move || skein::repos::bring_back(&id, Some(&req.name))).await
}

/// Delete the copy a move left here, given `{"name"}`, the repo's id typed again after the list
/// of what goes: [`skein::sandbox::delete_copy_left_behind`] over [`skein::volume::repo_boxes`], as
/// `skein delete-copy <id> --confirm <id>` does. Answers `{repo, removed, warnings}`.
pub(super) async fn api_delete_copy(Path(id): Path<String>, Json(req): Json<MovedReq>) -> Response {
    moved_answer(move || {
        let boxes = skein::volume::repo_boxes(&id);
        skein::sandbox::delete_copy_left_behind(&id, &boxes, Some(&req.name))
    })
    .await
}

/// The repositories a GitHub identity can reach, for the add dialog's list (SKEIN-1603):
/// `?identity=<id>`, answered with `gitgate::Listing`. Asks GitHub, so it is asked when the dialog
/// opens on an identity, never on a tick.
///
/// With `&credential=<id>&page=<n>` as well, one more page of 100 of what that stored token alone
/// reaches (`gitgate::credential_repos`): what the identities page asks when a token's list said
/// GitHub has more (`Listing::more`, SKEIN-1669).
pub(super) async fn api_identity_repos(Query(q): Query<HashMap<String, String>>) -> Response {
    let id = q.get("identity").cloned().unwrap_or_default();
    if id.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "name the identity: ?identity=<id>").into_response();
    }
    let credential = q.get("credential").map(|c| c.trim().to_string());
    let page = match (
        &credential,
        q.get("page").map(|p| p.trim().parse::<usize>()),
    ) {
        (None, _) => 0,
        (Some(_), Some(Ok(n))) => n,
        (Some(_), _) => {
            return (StatusCode::BAD_REQUEST, "name the page: &page=<n>").into_response();
        }
    };
    match tokio::task::spawn_blocking(move || match credential {
        Some(c) => skein::gitgate::credential_repos(id.trim(), &c, page),
        None => skein::gitgate::identity_repos(id.trim()),
    })
    .await
    {
        Ok(Ok(listing)) => Json(listing).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct CreateGithubRepoReq {
    identity: String,
    /// An organisation to make it in; empty is the identity's own account.
    #[serde(default)]
    owner: String,
    name: String,
    #[serde(default)]
    private: bool,
}

/// Make a new repository on GitHub as an identity (SKEIN-1603), for the add dialog to add next:
/// answers `gitgate::Created`, whose `credential` the add then reuses by id. Making it is all this
/// does; nothing is registered until the add is sent.
pub(super) async fn api_create_github_repo(Json(r): Json<CreateGithubRepoReq>) -> Response {
    // Before GitHub is asked: the repository made there would be added next, and the add refuses.
    if let Some(why) = skein::config::holds_refusal() {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    let made = tokio::task::spawn_blocking(move || {
        skein::gitgate::create_repo(r.identity.trim(), &r.owner, r.name.trim(), r.private)
    })
    .await;
    match made {
        Ok(Ok(created)) => Json(created).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// A repo's kinds for its card (SKEIN-1373): `"chosen"`, the owner's choice or `null` for none;
/// `"detected"`, what the repo's default branch holds, read from its mirror, or `null` with
/// `"unread"` saying why when the mirror could not be read; and `"known"`, every kind there is.
/// Asked for when the card opens, since reading the mirror is a `git` call.
pub(super) async fn api_repo_kinds(Path(id): Path<String>) -> Response {
    let Some(repo) = skein::repos::load_repos().into_iter().find(|r| r.id == id) else {
        return (StatusCode::NOT_FOUND, skein::repos::no_such_repo(&id)).into_response();
    };
    let chosen = repo.kinds.clone();
    match tokio::task::spawn_blocking(move || skein::repos::kinds_in_mirror(&repo)).await {
        Ok(detected) => {
            let known: Vec<&str> = skein::repos::KINDS.iter().map(|(k, _)| *k).collect();
            let unread = detected.as_ref().err().cloned();
            Json(serde_json::json!({
                "chosen": chosen,
                "detected": detected.ok(),
                "unread": unread,
                "known": known,
            }))
            .into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// A repo's CI build output (SKEIN-1476): what the owner declared, the cap in force, and what is
/// in each box now. Walks the declared directories, so it is asked for when the repo's settings
/// open and never on the board's tick.
pub(super) async fn api_repo_ci_builds(Path(id): Path<String>) -> Response {
    let r = tokio::task::spawn_blocking(move || {
        if !skein::repos::load_repos().iter().any(|r| r.id == id) {
            return Err(format!("{id} is not a registered repo"));
        }
        Ok(serde_json::json!({
            "default_cap_mib": skein::fleet::default_cap_mib(),
            "output": skein::fleet::repo_ci_output(&id),
        }))
    })
    .await;
    match r {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct RepoCiBuildsReq {
    #[serde(default)]
    dirs: Vec<String>,
    /// A size, as `8g`; absent or empty takes the fleet's default box allowance.
    #[serde(default)]
    cap: Option<String>,
}

/// Set a repo's CI build directories and cap. The cockpit's API is the owner's, so this is the
/// owner's call; a box has no route to it, and asks for more disk with `skein_request_disk`.
pub(super) async fn api_set_repo_ci_builds(
    Path(id): Path<String>,
    Json(r): Json<RepoCiBuildsReq>,
) -> Response {
    let done = tokio::task::spawn_blocking(move || {
        skein::fleet::set_ci_builds(&id, &r.dirs, r.cap.as_deref())
    })
    .await;
    match done {
        Ok(Ok(set)) => Json(set).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A save of several settings with one refused keeps none of them** (SKEIN-2080).
    ///
    /// What would make it fail: any setting written before the last has been judged; the branch and
    /// the switch are then on the record though the answer was a refusal.
    #[test]
    fn a_refused_repo_setting_leaves_the_others_as_they_were() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2080-settings");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        skein::repos::save_repos(&[skein::repos::Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            ..Default::default()
        }])
        .unwrap();
        let save = |body: serde_json::Value| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let req = serde_json::from_value(body).unwrap();
                    api_set_repo_settings(Path("web".into()), Json(req))
                        .await
                        .status()
                })
        };
        let kept = || {
            let repo = skein::repos::reread_repos().remove(0);
            (repo.base_branch, repo.jobs_may_leave)
        };
        for refused in [
            serde_json::json!({ "token": "no-such-token" }),
            serde_json::json!({ "identity": "nobody" }),
            serde_json::json!({ "sync_connection": "nowhere" }),
        ] {
            let mut body = refused.clone();
            body["base_branch"] = "develop".into();
            body["jobs_may_leave"] = true.into();
            assert_eq!(save(body), StatusCode::BAD_REQUEST, "{refused}");
            assert_eq!(
                kept(),
                (String::new(), false),
                "a refused save kept a part of itself: {refused}"
            );
        }
        let good = serde_json::json!({ "base_branch": "develop", "jobs_may_leave": true });
        assert_eq!(save(good), StatusCode::OK);
        assert_eq!(kept(), ("develop".into(), true));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **An identity picked in the add dialog is not given to a repo set to no identity**
    /// (SKEIN-2031), and is given to one with none chosen. What fails it: `record_picked_identity`
    /// not asking `no_identity`, of the repo it is handed or, for a choice made while the add ran,
    /// of the record under the lock.
    #[test]
    fn an_identity_picked_at_add_leaves_a_repo_set_to_no_identity_alone() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2031");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let work = skein::gitgate::create_identity(
            &serde_json::from_value(serde_json::json!({ "name": "Work" })).unwrap(),
        )
        .unwrap()
        .id;
        let unchosen = skein::repos::Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            ..Default::default()
        };
        let declined = skein::repos::Repo {
            no_identity: true,
            ..unchosen.clone()
        };
        skein::repos::save_repos(std::slice::from_ref(&declined)).unwrap();
        for handed in [&declined, &unchosen] {
            let repo = record_picked_identity(handed.clone(), &work);
            assert!(repo.no_identity && repo.identity.is_none(), "{repo:?}");
            let kept = skein::repos::load_repos().remove(0);
            assert!(kept.no_identity && kept.identity.is_none(), "{kept:?}");
        }
        skein::repos::save_repos(std::slice::from_ref(&unchosen)).unwrap();
        let repo = record_picked_identity(unchosen, &work);
        assert_eq!(repo.identity.as_deref(), Some(work.as_str()));
        let _ = std::fs::remove_dir_all(&home);
    }
}

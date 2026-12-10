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
    /// whether this repo has a review queue the badge may poll
    review_queue: Option<bool>,
    /// the branch a new box of this repo starts from; empty = the remote's default
    base_branch: Option<String>,
    /// the kinds of project this repo is, which decide its boxes' shared caches (SKEIN-1373):
    /// absent = leave them alone, `null` = read them off each box's checkout again, a list = the
    /// owner's choice, `[]` included
    #[serde(default, deserialize_with = "present")]
    kinds: Option<Option<Vec<String>>>,
    /// The GitHub identity that acts for it: "Change" on the identities page (SKEIN-1668).
    #[serde(default)]
    identity: Option<String>,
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
    // First, so a branch that cannot be one refuses before anything else is written.
    if let Some(branch) = &req.base_branch {
        if let Err(error) = skein::repos::set_base_branch(&id, branch) {
            return (StatusCode::BAD_REQUEST, error).into_response();
        }
    }
    // And a kind skein does not know, for the same reason.
    if let Some(kinds) = &req.kinds {
        if let Err(error) = skein::repos::set_repo_kinds(&id, kinds.as_deref()) {
            return (StatusCode::BAD_REQUEST, error).into_response();
        }
    }
    // Whose repo it is, by the writer a token given to it uses. Its boxes' tokens are re-placed
    // from the new identity behind the answer; a running box commits as before until it restarts.
    if let Some(identity) = &req.identity {
        if let Err(error) = skein::gitgate::set_repo_identity(&id, identity) {
            return (StatusCode::BAD_REQUEST, error).into_response();
        }
        refresh_every_box_behind();
    }
    match skein::repos::set_repo_settings(
        &id,
        req.plane_project.as_deref(),
        req.sync_connection.as_deref(),
        req.review_queue,
    ) {
        Ok(repo) => Json(repo).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error).into_response(),
    }
}

/// A repo's modules and whether skein holds a current note on each.
pub(super) async fn api_modules(Path(id): Path<String>) -> Response {
    let Some(repo) = skein::repos::load_repos().into_iter().find(|r| r.id == id) else {
        return (StatusCode::NOT_FOUND, "no such repo").into_response();
    };
    match tokio::task::spawn_blocking(move || skein::moduledocs::status(&repo)).await {
        Ok(list) => Json(list).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct WriteModuleReq {
    path: String,
    /// The repo the caller believes this note is about — which is not necessarily the repo in the
    /// URL, and that is the entire point. See [`note_is_for_this_repo`].
    #[serde(default)]
    repo: String,
}

/// **Is this note about the repo it is being stored against?** (SKEIN-427)
///
/// `moduledocs::write` already refuses a path that is not one of the repo's modules, and that check
/// cannot see this: `src`, `docs` and `tests` are modules of half the repos in a fleet, so repo A's
/// `src` posted to repo B is a *valid* write of B's `src` — a minute of model time spent
/// overwriting a note nobody asked about, while the note the reader meant to refresh stays stale.
/// The cockpit's own defect was exactly that shape (the notes panel kept another repo's rows after
/// the repo filter moved), and a request carrying only a path gives this handler nothing to notice
/// it with.
///
/// So the note states the repo it is about and the two are compared. An empty claim is accepted:
/// it is not a wrong one, and a caller that says nothing about provenance — `curl`, a script — is
/// not the failure this exists for. What it refuses is a caller that names one repo and writes to
/// another, which is only ever a caller that has lost track of which repo it is showing.
fn note_is_for_this_repo(id: &str, claimed: &str) -> Result<(), String> {
    if claimed.is_empty() || claimed == id {
        return Ok(());
    }
    Err(format!(
        "that note is about {claimed} and this is {id} — nothing was written"
    ))
}

/// Write (or rewrite) the standing note for one module.
///
/// One module per request, never "write them all": each is a minute of model time, and a single
/// request that took twenty of them would look like a hang and could not report progress. The
/// cockpit walks the list itself, so it can show which one is being written and stop partway.
pub(super) async fn api_write_module(
    Path(id): Path<String>,
    Json(req): Json<WriteModuleReq>,
) -> Json<serde_json::Value> {
    // Asked of the REQUEST, before anything is looked up: a request that names two repos is
    // refused as that, and not as whatever the wrong one happens to make of the path.
    if let Err(why) = note_is_for_this_repo(&id, &req.repo) {
        return Json(serde_json::json!({ "ok": false, "error": why }));
    }
    let Some(repo) = skein::repos::load_repos().into_iter().find(|r| r.id == id) else {
        return Json(serde_json::json!({ "ok": false, "error": "no such repo" }));
    };
    let out = tokio::task::spawn_blocking(move || skein::moduledocs::write(&repo, &req.path)).await;
    Json(match out {
        Ok(Ok(doc)) => serde_json::json!({ "ok": true, "path": doc.path, "written": doc.written }),
        Ok(Err(e)) => serde_json::json!({ "ok": false, "error": e }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    })
}

/// List the repos skein manages, each with the GitHub repository it maps to as `slug`.
///
/// `slug` is resolved here rather than in the browser because `source` is not always the answer: an
/// entry registered before a path stopped being registrable holds a path, and the remote it really
/// fetches lives in the mirror's `origin` — a `git` call only the host can make. A browser parsing
/// `source` alone disagreed with the host about the same repo. Empty string ⇒ no GitHub remote.
pub(super) async fn api_repos() -> Json<Vec<serde_json::Value>> {
    Json(
        skein::repos::load_repos()
            .into_iter()
            .map(|r| {
                let slug = skein::gitgate::repo_slug(&r).unwrap_or_default();
                let mut value = serde_json::to_value(&r).unwrap_or_else(|_| serde_json::json!({}));
                if let Some(fields) = value.as_object_mut() {
                    fields.insert("slug".into(), serde_json::Value::String(slug));
                }
                value
            })
            .collect(),
    )
}

/// Runtime choices come from the core adapter registry so every client stays in sync when a new
/// provider is added.
pub(super) async fn api_runtimes() -> Json<Vec<skein::runtime::RuntimeInfo>> {
    Json(skein::runtime::supported_runtimes())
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
/// **`store` is a CLI affordance and this route does not have it** (SKEIN-535). `add_repo` takes an
/// arbitrary host path and uses it as one — `ensure_store` (`src/kit.rs`) scaffolds a whole `.claude`
/// tree wherever it points, and its only guard is that the path is absolute. Over HTTP that made
/// `{"store":"/tmp/outside/evilstore"}` write that tree anywhere on the host, reproduced against a
/// running server on 2026-09-05. The request is authenticated, but the fleet API token is printed
/// into every cockpit URL, so this was a privilege question rather than an open door.
///
/// **Refused rather than ignored.** Silently substituting skein's managed store for the one the
/// caller named would be the server telling a caller its instruction was obeyed when it was not.
///
/// The CLI keeps it: `skein add --store ~/thing-shared/.claude` is a real, wanted use of an
/// absolute path, and it runs as the person on their own host rather than as a request carrying a
/// token that is on screen. `add_repo` cannot tell the two apart, so the caller is distinguished
/// here, at the route, which is the only place that knows.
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
            "`store` is not accepted over HTTP: it is an arbitrary path on the host, and \
             registering a repo would scaffold a `.claude` store wherever it pointed.\n  \
             Adopt an existing store from the CLI instead — `skein add <git-url> --store <path>` \
             — which runs as you, on the host.\n  Leave `store` out and skein manages one under \
             its own home.",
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
        // `None`, always: the only way past the refusal above is not to have named a store.
        let chosen = match (share.is_empty(), token.is_empty()) {
            (false, _) => skein::repos::AddToken::Credential(&share),
            (true, false) => skein::repos::AddToken::Paste(&token),
            (true, true) => skein::repos::AddToken::None,
        };
        let repo = skein::repos::add_repo_with_token(&source, id.as_deref(), None, chosen)?;
        Ok::<_, String>(record_picked_identity(repo, &picked))
    })
    .await;
    match res {
        Ok(Ok(repo)) => {
            // Warn up-front if the push path is shaky (no origin, or SSH without a loaded key).
            let warning = skein::repos::remote_warning(&repo);
            // The repository this maps to, answered once the repo is registered rather than left to
            // the browser to parse out of what was typed — the host and the page agreeing on one
            // slug is what lets a write token offered in the dialog be stored against the right repo.
            let slug = skein::gitgate::repo_slug(&repo).unwrap_or_default();
            Json(serde_json::json!({
                "repo": repo, "warning": warning, "slug": slug, "token_note": token_note,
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
                "a repo that lives only on this machine has no remote and no GitHub identity, \
                 so it takes no {}. Nothing was added.",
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
/// is added and cloned either way, and a record that could not be written is said in the log.
fn record_picked_identity(repo: skein::repos::Repo, picked: &str) -> skein::repos::Repo {
    if picked.is_empty() || repo.identity.is_some() {
        return repo;
    }
    let known = skein::gitgate::load_identities()
        .map(|ids| ids.identities.iter().any(|i| i.id == picked))
        .unwrap_or(false);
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
            return Err(format!("{id} is not registered any more"));
        };
        if r.identity.is_none() {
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
/// A repo with boxes needs its id typed, `{"name": "<repo>"}`, checked before anything is touched.
/// Answers `{repo, deleted, warnings}`, or the reason with the status: 404 for no such repo, 400
/// for a name not typed, 409 for a box that could not be deleted.
pub(super) async fn api_remove_repo(Path(id): Path<String>, body: axum::body::Bytes) -> Response {
    use skein::repos::RemoveRefused;
    let typed = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string));
    let r = tokio::task::spawn_blocking(move || {
        skein::repos::remove_repo_and_boxes(
            &id,
            &boxes_of_repo(&id),
            typed.as_deref(),
            skein::repos::Confirm::Typed,
            skein::sandbox::destroy_box,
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
            skein::repos::archive_repo(&id, &boxes, &running, skein::sandbox::stop_box)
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

#[derive(Deserialize)]
pub(super) struct ArchiveReq {
    archived: bool,
}

/// The repositories a GitHub identity can reach, for the add dialog's list (SKEIN-1603):
/// `?identity=<id>`, answered with `gitgate::Listing`. Asks GitHub, so it is asked when the dialog
/// opens on an identity, never on a tick.
pub(super) async fn api_identity_repos(Query(q): Query<HashMap<String, String>>) -> Response {
    let id = q.get("identity").cloned().unwrap_or_default();
    if id.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "name the identity: ?identity=<id>").into_response();
    }
    match tokio::task::spawn_blocking(move || skein::gitgate::identity_repos(id.trim())).await {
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

/// Pull the latest code into a repo's working clone (fast-forward only). `git pull` hits the network,
/// so run the blocking work off the async runtime.
pub(super) async fn api_pull_repo(Path(id): Path<String>) -> Response {
    let res = tokio::task::spawn_blocking(move || skein::repos::pull_repo(&id)).await;
    match res {
        Ok(Ok(summary)) => Json(serde_json::json!({ "summary": summary })).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("join: {e}")).into_response(),
    }
}

/// A repo's tools area and its old download cache, measured, and which of its boxes are running
/// (SKEIN-1350, SKEIN-1435). Walks both, so it is asked for when the repo's card opens and never on
/// the board's tick. `"tools"` is the area, its size and its unused tool versions
/// (`fleet::repo_tools`), `null` when the repo has none yet; `"cache"` is the old cache beside the
/// store, which nothing uses since SKEIN-1431, `null` for a repo whose store is kept elsewhere.
pub(super) async fn api_repo_cache(Path(id): Path<String>) -> Response {
    let r = tokio::task::spawn_blocking(move || {
        // The old cache first: it refuses an id that is not a registered repo, before the id names
        // a directory.
        skein::fleet::repo_cache(&id).map(|cache| (cache, skein::fleet::repo_tools(&id)))
    })
    .await;
    match r {
        Ok(Ok((cache, tools))) => {
            Json(serde_json::json!({ "cache": cache, "tools": tools })).into_response()
        }
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// A repo's kinds for its card (SKEIN-1373): `"chosen"`, the owner's choice or `null` for none;
/// `"detected"`, what the repo's default branch holds, read from its mirror, or `null` with
/// `"unread"` saying why when the mirror could not be read; and `"known"`, every kind there is.
/// Asked for when the card opens, since reading the mirror is a `git` call.
pub(super) async fn api_repo_kinds(Path(id): Path<String>) -> Response {
    let Some(repo) = skein::repos::load_repos().into_iter().find(|r| r.id == id) else {
        return (StatusCode::NOT_FOUND, format!("no repo with id {id:?}")).into_response();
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

#[derive(Deserialize)]
pub(super) struct RepoCacheCleanReq {
    #[serde(default)]
    paths: Vec<String>,
}

/// Remove what the person confirmed from a repo's shared download cache: only paths still on the
/// list, and only while none of the repo's boxes runs (`fleet::clean_repo_cache`).
pub(super) async fn api_repo_cache_clean(
    Path(id): Path<String>,
    Json(r): Json<RepoCacheCleanReq>,
) -> Response {
    let done =
        tokio::task::spawn_blocking(move || skein::fleet::clean_repo_cache(&id, &r.paths)).await;
    match done {
        Ok(Ok(d)) => Json(d).into_response(),
        Ok(Err(e)) => (StatusCode::CONFLICT, e).into_response(),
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

    /// **A note meant for one repo is not written against another** (SKEIN-427).
    ///
    /// The cockpit is where this went wrong and the cockpit is where it is now stopped, so this
    /// guard is unreachable through the page today. It is here because the page knowing which repo
    /// it is drawing is a thing that can go wrong again — it already did — and a handler holding a
    /// bare path has no way to tell a re-write of `src` from a re-write of somebody else's `src`.
    #[test]
    fn a_note_meant_for_one_repo_is_not_written_against_another() {
        // The ordinary write: the page names the repo it is showing, and it is this one.
        assert!(note_is_for_this_repo("acme", "acme").is_ok());
        // No claim is not a wrong claim. A caller that says nothing about provenance is left alone
        // — `moduledocs::write` still refuses a path that is not one of this repo's modules.
        assert!(note_is_for_this_repo("acme", "").is_ok());
        // Two repos in one request. This is the shape the panel produced: the path came from the
        // repo the reader had been looking at, the URL from the repo they had just switched to.
        let why = note_is_for_this_repo("bravo", "acme").expect_err(
            "a note claiming one repo was accepted against another, which is what this guard is",
        );
        assert!(
            why.contains("acme") && why.contains("bravo"),
            "the refusal has to name BOTH repos — a reader who is told only where it went cannot \
             tell which of their repos the note was about: {why}"
        );
    }
}

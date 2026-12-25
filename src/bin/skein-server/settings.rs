//! The settings panels: skein's own, one box's — tracking, identity, disk and what it declares —
//! and the sync connections a box is provisioned with.

use super::*;

/// The configured work-tracking connections. Never carries a Plane token — only whether one is
/// stored, which is the whole question the settings screen needs answered.
pub(super) async fn api_sync_status() -> Json<skein::tracking::SyncStatus> {
    Json(skein::tracking::sync_status())
}

/// Record which work tracker a box claims through — or that it claims through none.
///
/// Written *before* the box launches, so provisioning finds the answer already there rather than
/// minting a token against the repo's default and having it corrected afterwards. Absent
/// `connection` clears the override and returns the box to its repo's setting.
pub(super) async fn api_set_box_tracking(
    Path(name): Path<String>,
    Json(r): Json<TrackingReq>,
) -> Response {
    // Nineteen `:name` routes once opened with a `valid_name` guard and this one did not, which is
    // how `..%2F..%2Fx` reached `~/.skein/boxes/<name>/tracking`. The guard is a mint now
    // (SKEIN-1844): `tracking::set_box_tracking` takes the `Name` this makes, so a route that left
    // it out would not compile, and a name a client sent is refused here, as a 400.
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    // The same split for the choice: the library refuses it too, and a value a client sent is a 400.
    if let Some(Err(why)) = r
        .connection
        .as_deref()
        .map(skein::tracking::check_box_tracking_choice)
    {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    // Blocking: the box's old token is revoked at its gateway.
    let set = move || skein::tracking::set_box_tracking(&name, r.connection.as_deref());
    let set = match blocking(set).await {
        Ok(set) => set,
        Err(died) => return died.into_response(),
    };
    match set {
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        // Changed, with something the person has to know: the old token could not be revoked yet
        // (SKEIN-1333, save and warn). Said the way destroy says its own.
        Ok(Some(warning)) => {
            Json(serde_json::json!({ "ok": true, "warning": warning })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// Who a box commits as, when it should not be the configured default.
///
/// Recorded before the box starts, like its tracking choice: the identity is written into the box's
/// HOME during provisioning, and a correction afterwards would arrive after the first commit.
pub(super) async fn api_set_box_identity(
    Path(name): Path<String>,
    Json(r): Json<IdentityReq>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    let who = match (r.name.as_deref(), r.email.as_deref()) {
        (None, None) => None,
        (n, e) => Some((n.unwrap_or_default(), e.unwrap_or_default())),
    };
    match skein::fleet::set_box_identity(&name, who) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// Everything settable about ONE box, and what it would be if nothing were set.
///
/// Both halves, because a per-box panel that shows only overrides shows mostly blanks: the useful
/// question is "what does this box do today, and is that its own choice or the default?" — so each
/// field carries the override (possibly empty) and the value in force.
pub(super) async fn api_box_settings(Path(name): Path<String>) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    // Blocking: it runs a command in the box, and a box that does not answer holds it for 15 s.
    match blocking(move || box_settings(&name)).await {
        Ok(settings) => Json(settings).into_response(),
        Err(died) => died.into_response(),
    }
}

/// [`api_box_settings`]'s answer for `name`.
fn box_settings(name: &skein::util::Name) -> serde_json::Value {
    let repo = skein::repos::repo_for_box(name);
    let (git_name, git_email) = skein::fleet::box_identity(name);
    let own_identity = skein::fleet::box_identity_override(name);
    serde_json::json!({
        "name": name.as_str(),
        "repo": repo.as_ref().map(|r| r.id.clone()).unwrap_or_default(),
        // the box's own choice, empty when it inherits
        "connection": skein::tracking::box_tracking(name).unwrap_or_default(),
        // "" is a real answer (claims nowhere); absent is inheritance. A bare string cannot say which.
        "has_tracking_override": skein::tracking::box_tracking(name).is_some(),
        "own_git_name": own_identity.clone().map(|(n, _)| n).unwrap_or_default(),
        "own_git_email": own_identity.map(|(_, e)| e).unwrap_or_default(),
        // The workshop box sees every box's files and can act at fleet scope. Reported per box so
        // the cockpit can say which one carries it without anyone opening a settings pane to check.
        "privileged": skein::fleet::box_is_privileged(name),
        // SURFACE 3 of SKEIN-846 — the one field this lane added to the box record, and it is the
        // whole of what the cockpit needs to render the state.
        //
        // `"covered"`, `"workshop"` or `"uncovered"`. The first is the ordinary box. The second is
        // this panel's `privileged` above, said as a cover rather than as a switch. The third is a
        // box skein cannot match to a repository: uncovered with nobody having chosen it, said as
        // its own word (SKEIN-836) because an uncovered box reads and writes every other
        // repository's store and work tree.
        //
        // Derived, so it is the cover this box gets at its NEXT start; that and `privileged` above
        // have the same grammar for the same reason (a namespace is built when a box comes up).
        // `fleet::box_exposure` is the single definition, shared with the refusal and with the
        // manifest the launcher is actually handed, so this cannot say "covered" over a box the
        // launcher is about to hand an empty manifest.
        "exposure": skein::fleet::box_exposure(name).spelled(),
        // Whether somebody has allowed this box to start uncovered anyway (SKEIN-863): the switch
        // under the Mount cover row, and what `fleet::refuse_if_uncovered` reads.
        "uncovered_allowed": skein::fleet::uncovered_is_allowed(name),
        // "GitHub through the broker" (SKEIN-2002): the box's own switch, from its next start.
        "gh_broker": skein::ghbroker::on_for(&skein::config::skein_home(), name.as_str()),
        // **Through `declared_read`, not out of the box's own directory** (docs/decisions/a-box-is-covered-not-enumerated.md, R8). This was read
        // straight from `box_state`, which a box writes — so a box could not change what was
        // *enforced* but could change what this panel told you its setting was, and the next thing
        // a person does with a settings panel is press Save.
        "own_disk": skein::fleet::declared_read(name, "disk").unwrap_or_default().trim().to_string(),
        // and what is actually in force
        "effective_connection": skein::tracking::connection_for_box(name).map(|c| c.label).unwrap_or_default(),
        "effective_git_name": git_name,
        "effective_git_email": git_email,
        "effective_disk_mb": skein::fleet::box_disk_limit(name),
        // Asked of the box, because nothing host-side records it: the token lands in the box's own
        // `~/.config/sync/env`. One round trip, and only when someone opens this panel — the board
        // refreshes every 2s and could never pay for this per box.
        "wired": skein::place::located(name)
            .and_then(|p| p.exec(
                "test -s \"$HOME/.config/sync/env\" && echo wired",
                std::time::Duration::from_secs(15),
            ))
            .unwrap_or_default()
        .contains("wired"),
        "agent": skein::repos::agent_for_box(name),
        "repo_connection": repo
            .and_then(|r| skein::tracking::connection_for_repo(&r))
            .map(|c| c.label)
            .unwrap_or_default(),
    })
}

/// Change one box's disk allowance. Live — nothing restarts, and the next board refresh reads it.
///
/// It can be live precisely because the limit is accounting rather than a kernel quota: the fleet's
/// disk is one filesystem shared by every box, so this is the number skein measures against, not a
/// wall the box hits. Absent `limit` restores the fleet default; an empty one means unlimited.
pub(super) async fn api_set_box_disk(Path(name): Path<String>, Json(r): Json<DiskReq>) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    match skein::fleet::set_box_disk_limit(&name, r.limit.as_deref()) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(super) struct DiskReq {
    #[serde(default)]
    limit: Option<String>,
}

/// Approve or deny one box's ask for a bigger disk allowance, from its row in the decision inbox
/// (`skein::diskask`, SKEIN-1425). Approve is [`api_set_box_disk`]'s own setting, so it is live
/// the same way. Reached through `POST /api/queue/:ref` (`reply.rs`), which names the box.
pub(super) async fn decide_disk(name: String, r: DiskAskReq) -> Response {
    let rendered = skein::diskask::Ask {
        id: r.id,
        box_name: name,
        mb: r.mb,
        ..Default::default()
    };
    match tokio::task::spawn_blocking(move || skein::diskask::decide(&rendered, r.approve)).await {
        Ok(Ok(done)) => {
            skein::queue::forget_decisions();
            Json(done).into_response()
        }
        Ok(Err(e)) => {
            // Refused is usually answered already, so the cached queue is stale (SKEIN-1769).
            skein::queue::forget_decisions();
            (StatusCode::BAD_REQUEST, e).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Every box's disk ask with the host's answer over it, waiting or decided (`diskask::fleet_asks`):
/// the Inbox lists the decided ones under "Answered today", as it does the other kinds
/// (SKEIN-1634). A box keeps one ask, so a decision is listed until the box asks again.
pub(super) async fn api_disk_asks() -> Result<Json<Vec<skein::diskask::Ask>>, Died> {
    blocking(skein::diskask::fleet_asks).await.map(Json)
}

#[derive(serde::Deserialize)]
pub(super) struct DiskAskReq {
    /// **What the row showed**, echoed back: the box can rewrite its ask between the render and
    /// the press, and what is approved must be what was seen.
    #[serde(default)]
    id: String,
    #[serde(default)]
    mb: u64,
    #[serde(default)]
    approve: bool,
}

#[derive(serde::Deserialize)]
pub(super) struct IdentityReq {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(serde::Deserialize)]
pub(super) struct TrackingReq {
    /// `Some("<id>")` to track there, `Some("")` for untracked, absent to inherit the repo.
    #[serde(default)]
    connection: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct ConnectionReq {
    /// absent ⇒ create one, with an id derived from the gateway host
    id: Option<String>,
    #[serde(default)]
    label: String,
    gateway_url: String,
    /// absent ⇒ leave whatever is stored alone. A blank token field means "I came here to change
    /// the URL", never "forget my credential" — forgetting has its own route.
    token: Option<String>,
}

/// Create or update a connection, optionally storing its token in the same act. The token is
/// write-only by design: no route reads one back, so a credential that reaches the host cannot
/// leave it again.
pub(super) async fn api_save_connection(Json(req): Json<ConnectionReq>) -> Response {
    // Blocking, as the two below: the gateway is asked over the network.
    let saved = blocking(move || {
        skein::tracking::upsert_connection(
            req.id.as_deref(),
            &req.label,
            &req.gateway_url,
            req.token.as_deref().filter(|t| !t.trim().is_empty()),
        )
        .map(|_| skein::tracking::sync_status())
    });
    match saved.await {
        Ok(Ok(status)) => Json(status).into_response(),
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(died) => died.into_response(),
    }
}

/// Forget a connection entirely. Refused while a repo still selects it — see `remove_connection`.
///
/// The body has to carry the connection's name as the person typed it, `{"name": <typed>}`
/// (SKEIN-1944), as forgetting its token does.
pub(super) async fn api_remove_connection(
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let typed = super::typed_name(&body);
    if let Err(why) = skein::tracking::connection_confirm_refused(
        &id,
        typed.as_deref(),
        "remove it and its Plane token",
    ) {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    let gone = blocking(move || skein::tracking::remove_connection(&id).map(status_with_warning));
    match gone.await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(died) => died.into_response(),
    }
}

/// The work-tracking status, carrying a `warning` when a token waiting to be revoked at a
/// connection being forgotten still could not be (SKEIN-1333).
fn status_with_warning(warning: Option<String>) -> Response {
    let mut status = serde_json::to_value(skein::tracking::sync_status()).unwrap_or_default();
    if let (Some(warning), Some(map)) = (warning, status.as_object_mut()) {
        map.insert("warning".into(), warning.into());
    }
    Json(status).into_response()
}

/// Forget one connection's stored token, keeping the connection itself. Refused while a box holds a
/// token only it can revoke — see `forget_connection_token`.
pub(super) async fn api_forget_connection_token(
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let typed = super::typed_name(&body);
    if let Err(why) =
        skein::tracking::connection_confirm_refused(&id, typed.as_deref(), "forget its Plane token")
    {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    let gone =
        blocking(move || skein::tracking::forget_connection_token(&id).map(status_with_warning));
    match gone.await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(died) => died.into_response(),
    }
}

/// Mint this box a tracker token and register the `sync` MCP server inside it. Spends a network
/// round trip and creates a real credential, so — like verify — it only ever happens on a click.
///
/// The box is running (provisioning refuses one that is not), and its agent read its MCP servers
/// as it started, so a success always carries `restart_agent: true`: the tracker's tools reach the
/// agent at its next start, and the page offers `POST /api/boxes/:name/restart-agent` (SKEIN-1616).
pub(super) async fn api_sync_provision(Path(name): Path<String>) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    match tokio::task::spawn_blocking(move || skein::tracking::sync_provision_box(&name)).await {
        Ok(Ok(note)) => provisioned(note).into_response(),
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

/// A provisioned box's answer: what happened, and that its agent must restart to see it.
fn provisioned(note: String) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "ok": true, "note": note, "restart_agent": true }))
}

/// Read skein's app settings (the cockpit's toggles).
pub(super) async fn api_settings() -> Json<serde_json::Value> {
    Json(shown(&skein::config::load_config()))
}

/// The settings as the page reads them: the file, plus `held` — which of its fields an environment
/// variable is holding right now, and which variable ([`skein::config::held_by_env`]). The page
/// names the variable beside exactly those, and nothing beside the rest.
///
/// `held` is not a setting and is never written: the save merges into a `Config`, which has no
/// such field, so a page that posts it back loses nothing and keeps nothing.
fn shown(c: &skein::config::Config) -> serde_json::Value {
    let mut v = serde_json::to_value(c).unwrap_or_default();
    if let Some(map) = v.as_object_mut() {
        map.insert(
            "held".into(),
            serde_json::json!(skein::config::held_by_env()),
        );
    }
    v
}

/// Update skein's app settings — MERGED onto what is stored, never replacing it.
///
/// Every field of `Config` has a serde default, so deserializing a partial body into one silently
/// turns each absent field into its default and writes that back. The settings screen sends the
/// fields it renders, which is not all of them — so saving anything at all cleared `fleet_sandbox`,
/// and skein forgot the fleet existed: every box read as legacy, the board emptied, and the next
/// `skein start` would have built a whole microVM for a box that already had a namespace.
///
/// Merging at the JSON layer rather than fixing the one client, because the failure is structural: a
/// body that omits a key means "leave it alone" in every REST API anyone has ever used, and the next
/// field added to this screen would otherwise reintroduce exactly this bug.
pub(super) async fn api_set_settings(Json(patch): Json<serde_json::Value>) -> Response {
    let Some(patch) = patch.as_object() else {
        return (StatusCode::BAD_REQUEST, "settings must be an object").into_response();
    };
    // The merge happens INSIDE the lock, against settings read inside it. Reading the base outside
    // is what made two tabs lose each other: each merged its patch onto a snapshot taken before the
    // other saved, so the second write put the first one's field back to what it had been.
    //
    // A value the settings refuse is a 400 carrying the sentence, and nothing is written: the browser
    // store's limits are checked here (SKEIN-1357), against the merged result, so a page that sends
    // one of the pair is judged with the other as stored.
    let mut refused: Option<String> = None;
    // Turning **Holds repos and boxes** off is refused while this machine holds a repo, with the
    // repos named so the page can offer moving or removing each (`repos::unless_holding`, which
    // holds the repo list's lock until the settings are written).
    let turning_off = patch.get("holds_repos") == Some(&serde_json::Value::Bool(false));
    let mut save = || {
        skein::config::update_config(|c| {
            let mut merged = match serde_json::to_value(&*c) {
                Ok(serde_json::Value::Object(map)) => map,
                _ => return Err("unreadable config".to_string()),
            };
            for (key, value) in patch {
                merged.insert(key.clone(), value.clone());
            }
            let next: skein::config::Config =
                serde_json::from_value(serde_json::Value::Object(merged))
                    .map_err(|e| e.to_string())?;
            if let Err(why) = skein::fleet::browsers::limits_from(
                &next.browser_store_budget,
                &next.browser_fill_cap,
            ) {
                refused = Some(why.clone());
                return Err(why);
            }
            // A per-box size that does not parse (SKEIN-1942), which a start would otherwise
            // have to replace with skein's own share.
            if let Some(why) =
                skein::fleet::box_memory_problem(&next.box_memory_max, &next.box_memory_high)
            {
                refused = Some(why.clone());
                return Err(why);
            }
            // The fleet-wide sizes, only those this save sends: one stored before they were judged
            // is said where it is used, and does not refuse a save of something else.
            for (key, value) in patch {
                if let Some(why) = value
                    .as_str()
                    .and_then(|v| skein::fleet::fleet_size_problem(key, v))
                {
                    refused = Some(why.clone());
                    return Err(why);
                }
            }
            *c = next;
            Ok(())
        })
    };
    let saved = match turning_off {
        false => save(),
        true => match skein::repos::unless_holding(save) {
            Ok(saved) => saved,
            Err(still) => {
                return (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({ "error": still.said, "repos": still.repos })),
                )
                    .into_response()
            }
        },
    };
    if let Some(why) = refused {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    // Answered with what `GET /api/settings` answers, read back from the stored settings, never
    // with what the closure set: `update_config` repairs a blank fleet name only after the closure
    // has run, so the closure's copy answered `"fleet_sandbox":""` while the file and every later
    // GET said `skein-fleet` (SKEIN-779).
    match saved {
        Ok(()) => api_settings().await.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Opening a box's settings does not hold up the thread every terminal is on** (SKEIN-2080):
    /// they are read by a command in the box, which a box in trouble takes 15 s not to answer.
    ///
    /// One thread carries both here, as a few carry everything in the server. What would make it
    /// fail: `api_box_settings` crossing into the box on it, so nothing else runs until it is back.
    #[test]
    fn reading_a_boxs_settings_leaves_the_other_connections_running() {
        let _env = super::env_lock();
        let home = super::scratch_dir("2080-worker");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_WARDEN", "127.0.0.1:1");
        let record = skein::place::PlaceRecord {
            sandbox: "skein-fleet".into(),
            ns_pid: 1,
            home: "/boxes/thing-x/home".into(),
            tree: "/boxes/thing-x/tree".into(),
            sock: "/boxes/thing-x/session.sock".into(),
            generation: "test-boot".into(),
            ns_start: 1,
            ..Default::default()
        };
        skein::place::record_place("thing-x", &record).unwrap();
        let _stood_in = skein::place::seam::install(Box::new(|_: &[String]| {
            let slow = "sleep 1; echo wired";
            Some(vec!["sh".into(), "-c".into(), slow.into()])
        }));
        let mut turns = 0;
        let settings = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a tokio runtime for this test's body")
            .block_on(async {
                let asked = api_box_settings(Path("thing-x".into()));
                tokio::pin!(asked);
                let answer = loop {
                    tokio::select! {
                        biased;
                        answer = &mut asked => break answer,
                        _ = tokio::time::sleep(Duration::from_millis(20)) => turns += 1,
                    }
                };
                let body = axum::body::to_bytes(answer.into_body(), 1 << 16).await;
                serde_json::from_slice::<serde_json::Value>(&body.unwrap()).unwrap()
            });
        assert_eq!(settings["wired"], true, "the box was not asked: {settings}");
        assert!(
            turns >= 5,
            "nothing else ran while the box was asked: {turns} turns in a second"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A per-box memory size that does not parse is refused on save, with the sentence in a 400
    /// and nothing written; a size is saved** (SKEIN-1942).
    ///
    /// What would make it fail: `api_set_settings` not asking `box_memory_problem` (the text is
    /// saved, answered 200, and a start would have to set it aside).
    #[test]
    fn a_per_box_memory_size_that_does_not_parse_is_refused_and_nothing_is_saved() {
        let _env = super::env_lock();
        let home = super::scratch_dir("1942");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        let post = |body: serde_json::Value| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let response = api_set_settings(Json(body)).await;
                    let status = response.status();
                    let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                        .await
                        .unwrap();
                    (status, String::from_utf8_lossy(&body).to_string())
                })
        };
        for (key, value) in [("box_memory_max", "lots"), ("box_memory_high", "0g")] {
            let (status, why) = post(serde_json::json!({ key: value }));
            assert_eq!(status, StatusCode::BAD_REQUEST, "{key}={value}: {why}");
            assert!(why.contains("is not a size"), "{key}={value}: {why}");
            let stored = skein::config::load_config();
            assert_eq!(
                (
                    stored.box_memory_max.as_str(),
                    stored.box_memory_high.as_str()
                ),
                ("", ""),
                "a refused size was written"
            );
        }
        let (status, why) = post(serde_json::json!({ "box_memory_max": "18g" }));
        assert_eq!(status, StatusCode::OK, "{why}");
        assert_eq!(skein::config::load_config().box_memory_max, "18g");
    }

    /// **A fleet-wide size that does not parse is refused on save, with the sentence in a 400 and
    /// nothing written; a size, an empty one and `none` for the disk share are saved. One stored
    /// before does not refuse a save of another setting** (SKEIN-2077).
    ///
    /// What would make it fail: `api_set_settings` not asking `fleet_size_problem` (`10gb` is saved,
    /// answered 200), or asking it of what is stored as well as of what is sent.
    #[test]
    fn a_fleet_wide_size_that_does_not_parse_is_refused_and_nothing_is_saved() {
        let _env = super::env_lock();
        let home = super::scratch_dir("2077");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        let post = |body: serde_json::Value| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let response = api_set_settings(Json(body)).await;
                    let status = response.status();
                    let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                        .await
                        .unwrap();
                    (status, String::from_utf8_lossy(&body).to_string())
                })
        };
        let stored = || {
            let c = skein::config::load_config();
            [c.box_disk_max, c.fleet_memory, c.fleet_disk]
        };
        let before = stored();
        for (key, value) in [
            ("box_disk_max", "10gb"),
            ("box_disk_max", "1.5g"),
            ("box_disk_max", "0g"),
            ("fleet_memory", "lots"),
            ("fleet_disk", "none"),
        ] {
            let (status, why) = post(serde_json::json!({ key: value }));
            assert_eq!(status, StatusCode::BAD_REQUEST, "{key}={value}: {why}");
            assert!(why.contains("is not a size"), "{key}={value}: {why}");
            assert_eq!(stored(), before, "a refused size was written");
        }
        for value in ["12g", "", "none"] {
            let (status, why) = post(serde_json::json!({ "box_disk_max": value }));
            assert_eq!(status, StatusCode::OK, "{value:?}: {why}");
            assert_eq!(stored()[0], value);
        }
        skein::config::update_config(|c| {
            c.box_disk_max = "10gb".into();
            Ok::<_, String>(())
        })
        .unwrap();
        let (status, why) = post(serde_json::json!({ "fleet_disk": "40g" }));
        assert_eq!(status, StatusCode::OK, "{why}");
    }

    /// **The browser store's limits are refused on save when the cap is over the budget, under
    /// 512 MB, or not a whole size, with the sentence in a 400 and nothing written; a good pair is
    /// saved** (SKEIN-1357).
    ///
    /// What would make it fail: `api_set_settings` not calling `limits_from` (the bad pair is saved
    /// and answered 200); the refusal returned as a 500, or written before it is judged.
    #[test]
    fn browser_store_limits_that_do_not_fit_are_refused_and_nothing_is_saved() {
        let _env = super::env_lock();
        let home = super::scratch_dir("1357");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        let post = |body: serde_json::Value| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let response = api_set_settings(Json(body)).await;
                    let status = response.status();
                    let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                        .await
                        .unwrap();
                    (status, String::from_utf8_lossy(&body).to_string())
                })
        };
        for (budget, cap, says) in [
            ("1g", "2g", "more than the browser store budget"),
            ("6g", "100m", "too small"),
            ("6", "2g", "not a size"),
        ] {
            let (status, why) = post(serde_json::json!({
                "browser_store_budget": budget, "browser_fill_cap": cap,
            }));
            assert_eq!(status, StatusCode::BAD_REQUEST, "{budget}/{cap}: {why}");
            assert!(why.contains(says), "{budget}/{cap}: {why}");
            let stored = skein::config::load_config();
            assert_eq!(
                (
                    stored.browser_store_budget.as_str(),
                    stored.browser_fill_cap.as_str()
                ),
                ("6g", "2g"),
                "a refused pair was written"
            );
        }
        let (status, why) = post(serde_json::json!({
            "browser_store_budget": "3g", "browser_fill_cap": "1g",
        }));
        assert_eq!(status, StatusCode::OK, "{why}");
        assert_eq!(
            skein::fleet::browsers::limits(),
            skein::fleet::browsers::Limits {
                budget: 3 << 30,
                fill_cap: 1 << 30
            }
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **Saving a blank fleet name is answered with the name that was stored, the one GET answers,
    /// not the blank that was posted** (SKEIN-779).
    ///
    /// What would make it fail: `api_set_settings` answering with the closure's copy of the settings
    /// again, which `update_config` repairs only after the closure has run, so the answer says `""`
    /// while the file says `skein-fleet`.
    #[test]
    fn a_blank_fleet_name_is_answered_with_the_name_that_was_stored() {
        let _env = super::env_lock();
        let home = super::scratch_dir("779");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let (status, body) = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a tokio runtime for this test's body")
            .block_on(async {
                let response =
                    api_set_settings(Json(serde_json::json!({ "fleet_sandbox": "" }))).await;
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                    .await
                    .unwrap();
                (status, String::from_utf8_lossy(&body).to_string())
            });
        assert_eq!(status, StatusCode::OK, "{body}");
        let answered: serde_json::Value = serde_json::from_str(&body).unwrap();
        let stored = skein::config::load_config().fleet_sandbox;
        assert_eq!(stored, "skein-fleet", "the blank was not repaired on disk");
        assert_eq!(answered["fleet_sandbox"], stored.as_str(), "{body}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **Holds repos and boxes cannot be turned off while this machine holds a repo: a 409 naming
    /// the repos, and nothing written. With none held it is turned off, and Takes jobs is saved
    /// alone** (SKEIN-1739).
    ///
    /// What would make it fail: `api_set_settings` not asking `repos::unless_holding` when the
    /// patch turns Holds off (200, and the switch written over `web`), answering the refusal as
    /// something other than a 409 with the repos, or refusing with none held.
    #[test]
    fn holds_off_is_refused_while_a_repo_is_held_and_saved_once_none_is() {
        let _env = super::env_lock();
        let home = super::scratch_dir("1739");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        let post = |body: serde_json::Value| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let response = api_set_settings(Json(body)).await;
                    let status = response.status();
                    let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                        .await
                        .unwrap();
                    (status, String::from_utf8_lossy(&body).to_string())
                })
        };
        skein::repos::save_repos(&[skein::repos::Repo {
            id: "web".into(),
            ..Default::default()
        }])
        .unwrap();
        let (status, body) = post(serde_json::json!({ "holds_repos": false }));
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let answer: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(answer["repos"], serde_json::json!(["web"]), "{body}");
        assert!(
            answer["error"]
                .as_str()
                .is_some_and(|e| e.contains("holds web, so it cannot be set to hold no repos")),
            "{body}"
        );
        assert!(
            skein::config::load_config().holds_repos,
            "turned off over web"
        );

        let (status, body) = post(serde_json::json!({ "takes_jobs": true }));
        assert_eq!(status, StatusCode::OK, "{body}");
        let c = skein::config::load_config();
        assert!(c.takes_jobs && c.holds_repos, "{c:?}");

        skein::repos::update_repos(|r| {
            r.clear();
            Ok(())
        })
        .unwrap();
        let (status, body) = post(serde_json::json!({ "holds_repos": false }));
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            !skein::config::load_config().holds_repos,
            "not saved with none held"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A box wired to the tracker while it runs is answered with `restart_agent: true`**
    /// (SKEIN-1616): its agent read its MCP servers as it started, so without a restart the
    /// tracker it was just given never reaches it, and the page has nothing else to offer it on.
    #[test]
    fn a_box_wired_to_the_tracker_is_answered_with_the_restart_its_agent_needs() {
        let Json(answer) = provisioned("web-main is tracking work".into());
        assert_eq!(answer["ok"], true);
        assert_eq!(answer["note"], "web-main is tracking work");
        assert_eq!(answer["restart_agent"], true, "{answer}");
    }

    /// **A box's tracking choice that is not a connection id, or names none that is configured, is
    /// refused with the value in the answer, and clearing it with `""` still works** (SKEIN-538,
    /// SKEIN-1134).
    ///
    /// Both halves in one test because the guard is `is_empty() || valid_connection_id`, and the
    /// easy way to get it wrong is to drop the first half — which refuses the one legitimate
    /// non-id this route takes. Driven through the handler rather than the library, because the
    /// status is half of what is asserted: a 500 would mean the write was attempted.
    #[test]
    fn a_tracking_choice_that_is_no_connection_id_is_refused_and_an_empty_one_still_clears() {
        let _env = super::env_lock();
        let home = super::scratch_dir("538");
        // The server's own `EnvPins`, which restores from `Drop`: this binary cannot reach the
        // library's, for the reason its doc gives, and a third copy is how copies drift.
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        let file = skein::state::boxes::tracking(&home, "probe-a");

        let post = |connection: &str| {
            let r = TrackingReq {
                connection: Some(connection.to_string()),
            };
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let response = api_set_box_tracking(Path("probe-a".into()), Json(r)).await;
                    let status = response.status();
                    let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                        .await
                        .unwrap();
                    (status, String::from_utf8_lossy(&body).to_string())
                })
        };

        let (status, why) = post("Not A Connection");
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "a choice that is no connection id was not refused as a bad request: {why}"
        );
        assert!(
            why.contains("\"Not A Connection\""),
            "the refusal does not name the value it refused: {why}"
        );
        assert!(!file.exists(), "a refused choice was written anyway");

        // Well-formed but naming no configured connection: refused too, and the answer lists the
        // ones that exist (SKEIN-1134). Measured against a configured one that IS saved, so the
        // refusal cannot be passing because nothing is ever saved.
        std::fs::write(
            skein::state::home::connections(&home),
            br#"[{"id":"plane","label":"plane","gateway_url":"https://plane.example"}]"#,
        )
        .unwrap();
        let (status, why) = post("plane2");
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "a choice naming no configured connection was not refused as a bad request: {why}"
        );
        assert!(
            why.contains("\"plane2\"") && why.contains("(plane)"),
            "the refusal does not name the value and the connections that exist: {why}"
        );
        assert!(
            !file.exists(),
            "a choice naming no connection was written anyway"
        );
        let (status, why) = post("plane");
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "a configured connection was refused: {why}"
        );
        assert_eq!(
            skein::tracking::box_tracking(&skein::util::Name::new("probe-a").unwrap()).as_deref(),
            Some("plane"),
            "a configured connection was not recorded as the box's choice"
        );

        let (status, why) = post("");
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "clearing a box's choice with \"\" was refused: {why}"
        );
        assert_eq!(
            skein::tracking::box_tracking(&skein::util::Name::new("probe-a").unwrap()).as_deref(),
            Some(""),
            "an empty choice did not record \"this box claims no work\""
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **Claude Code's telemetry plugin is a fleet setting the page can turn on and off: `GET
    /// /api/settings` carries it, off on a fresh install, and a save of it alone is what the box
    /// launcher then reads, with every other setting left as it was** (SKEIN-1784).
    ///
    /// What would make it fail: `Config::anthropic_telemetry` kept out of what the route serves or
    /// stores (`#[serde(skip)]`, or `skip_serializing`, which drops it from the merged write), or a
    /// save that resets the fields it was not sent.
    #[test]
    fn the_telemetry_plugin_is_turned_on_and_off_through_the_settings_route() {
        let _env = super::env_lock();
        let home = super::scratch_dir("1784");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a tokio runtime for this test's body");
        let post = |body: serde_json::Value| {
            rt.block_on(async {
                let response = api_set_settings(Json(body)).await;
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                    .await
                    .unwrap();
                (status, String::from_utf8_lossy(&body).to_string())
            })
        };
        let shown = rt.block_on(api_settings()).0;
        assert_eq!(
            shown["anthropic_telemetry"],
            serde_json::json!(false),
            "a fresh install's settings do not say the plugin is off: {shown}"
        );
        skein::config::update_config(|c| {
            c.box_disk_max = "12g".into();
            Ok::<_, String>(())
        })
        .unwrap();
        for on in [true, false] {
            let (status, body) = post(serde_json::json!({ "anthropic_telemetry": on }));
            assert_eq!(status, StatusCode::OK, "{body}");
            let answer: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                answer["anthropic_telemetry"],
                serde_json::json!(on),
                "{body}"
            );
            assert_eq!(
                skein::config::telemetry_plugin_allowed(),
                on,
                "the launcher's question does not read what was saved"
            );
            assert_eq!(
                rt.block_on(api_settings()).0["anthropic_telemetry"],
                serde_json::json!(on)
            );
            assert_eq!(
                skein::config::load_config().box_disk_max,
                "12g",
                "saving the switch reset a setting it was not sent"
            );
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// No security-deciding setting is read out of the directory a box writes (docs/decisions/a-box-is-covered-not-enumerated.md, R8).
    ///
    /// A box writes its own `box_state` directory, so a disk allowance, a workshop flag or an
    /// identity planted there must not be what the settings panel says the box has: the next thing
    /// a person does with that panel is press Save. What skein decided is under `declared/`, read
    /// through `declared_read`. So a box's own directory holds one of each, `declared/` holds only
    /// a disk allowance, and the panel is asked.
    ///
    /// The identity in force with none of the box's own is the host's git config, so the test pins
    /// that config to a fixture and reads the fixture's committer back: a test must never read the
    /// person's own name and email.
    ///
    /// What would make this fail: any of the three read out of `box_state` again, or the committer
    /// in force taken from anything but the host's git config.
    #[test]
    fn a_boxs_own_directory_is_not_where_its_settings_are_read_from() {
        let _env = super::env_lock();
        let home = super::scratch_dir("r8");
        let gitconfig = skein::state::home::gitconfig(&home);
        std::fs::write(
            &gitconfig,
            "[user]\n\tname = Fixture Host\n\temail = host@example.invalid\n",
        )
        .unwrap();
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_WARDEN", "127.0.0.1:1")
            .set("HOME", home.join("person"))
            .set("GIT_CONFIG_GLOBAL", &gitconfig)
            .set("GIT_CONFIG_SYSTEM", "/dev/null")
            .set("GIT_CONFIG_NOSYSTEM", "1");
        let name = skein::util::Name::new("web-main").unwrap();
        let own = skein::state::boxes::of_box(&skein::config::skein_home(), name.as_str());
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("disk"), "999g\n").unwrap();
        std::fs::write(own.join("privileged"), "1\n").unwrap();
        std::fs::write(own.join("identity"), "Mallory\nmallory@example.invalid\n").unwrap();
        skein::fleet::set_box_disk_limit(&name, Some("5g")).unwrap();

        let shown: serde_json::Value = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let r = api_box_settings(Path("web-main".to_string())).await;
                let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                    .await
                    .unwrap();
                serde_json::from_slice(&bytes).unwrap()
            });
        assert_eq!(shown["own_disk"], "5g", "{shown}");
        assert_eq!(shown["privileged"], false, "{shown}");
        assert_eq!(shown["own_git_name"], "", "{shown}");
        assert_eq!(shown["own_git_email"], "", "{shown}");
        assert_eq!(shown["effective_git_name"], "Fixture Host", "{shown}");
        assert_eq!(
            shown["effective_git_email"], "host@example.invalid",
            "{shown}"
        );
        drop(env);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A box name is checked where a settings request enters, and a bad one touches nothing**
    /// (SKEIN-1844), the sibling of `boxes::tests::a_climbing_box_name_is_refused_at_every_route_and_nothing_is_touched`
    /// for the routes that write what skein decides about a box. Tracking, identity, disk and the
    /// workshop and cover switches go to `fleet::declared_write` and `tracking::box_tracking_path`,
    /// which take a [`skein::util::Name`], so each of these routes mints one first and `../x` is
    /// answered here, in [`skein::util::box_name_refusal`]'s words and in the route's own shape,
    /// and no file under the fleet's home may appear, vanish or change.
    ///
    /// What would make this fail: `valid_name` loosened to let `..` or `/` through, or a route
    /// minting something other than the name it was sent. Either way the route goes on to its work:
    /// `../x` reaches `<home>/declared/../x/identity`, which is `<home>/x/identity`, the answer is
    /// not this refusal, and the snapshot moves. A route that skipped the mint does not compile.
    #[test]
    fn a_climbing_box_name_is_refused_at_every_settings_route_and_nothing_is_touched() {
        let _env = super::env_lock();
        let home = super::scratch_dir("1844");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            // Where nothing listens, so a route that got past its mint could not report anywhere.
            .set("SKEIN_WARDEN", "127.0.0.1:1");
        // A box beside the climb's target, with a setting of each kind, so a stray write has
        // somewhere to land beside and the snapshot is of something rather than of nothing.
        for dir in [
            "home/boxes/web-main",
            "home/declared/web-main",
            "fleet/web-main/tree",
        ] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        std::fs::write(home.join("home/boxes/web-main/tracking"), "").unwrap();
        std::fs::write(home.join("home/declared/web-main/disk"), "10g").unwrap();
        fn snapshot(root: &std::path::Path) -> Vec<(String, Vec<u8>)> {
            let mut out = Vec::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                    let path = entry.path();
                    let rel = path.strip_prefix(root).unwrap().display().to_string();
                    match entry.file_type().unwrap().is_dir() {
                        true => {
                            out.push((format!("{rel}/"), Vec::new()));
                            stack.push(path);
                        }
                        false => out.push((rel, std::fs::read(&path).unwrap_or_default())),
                    }
                }
            }
            out.sort();
            out
        }
        let before = snapshot(&home);
        assert!(
            before.len() >= 8,
            "the fixture is not there, so an unchanged snapshot would prove nothing: {before:?}"
        );

        let bad = "../x";
        let refusal = skein::util::box_name_refusal(bad);
        fn name() -> Path<String> {
            Path("../x".to_string())
        }
        fn body<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Json<T> {
            Json(serde_json::from_value(v).unwrap())
        }
        let read = |r: Response| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(async move {
                    let status = r.status();
                    let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                        .await
                        .unwrap();
                    (status, String::from_utf8_lossy(&bytes).into_owned())
                })
        };
        let block = |f: std::pin::Pin<Box<dyn std::future::Future<Output = Response>>>| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(f)
        };
        type Route =
            Box<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Response>>>>;
        // Reads first, so a mint that has stopped refusing fails on one of them before a route
        // that would go on to write.
        let routes: Vec<(&str, Route)> = vec![
            (
                "box settings",
                Box::new(move || Box::pin(api_box_settings(name()))),
            ),
            (
                "tracking",
                Box::new(move || {
                    let r = body(serde_json::json!({ "connection": "" }));
                    Box::pin(api_set_box_tracking(name(), r))
                }),
            ),
            (
                "identity",
                Box::new(move || {
                    let r = body(serde_json::json!({ "name": "A", "email": "a@example.com" }));
                    Box::pin(api_set_box_identity(name(), r))
                }),
            ),
            (
                "disk",
                Box::new(move || {
                    let r = body(serde_json::json!({ "limit": "20g" }));
                    Box::pin(api_set_box_disk(name(), r))
                }),
            ),
            (
                "wire up tracking",
                Box::new(move || Box::pin(api_sync_provision(name()))),
            ),
            (
                "workshop",
                Box::new(move || {
                    let r = body(serde_json::json!({ "on": true }));
                    Box::pin(super::super::git::api_set_box_privileged(name(), r))
                }),
            ),
            (
                "uncovered",
                Box::new(move || {
                    let r = body(serde_json::json!({ "on": true }));
                    Box::pin(super::super::git::api_set_box_uncovered(name(), r))
                }),
            ),
        ];
        assert_eq!(routes.len(), 7, "every per-box settings route is driven");
        for (route, call) in routes {
            let (got, said) = read(block(call()));
            assert_eq!(
                (got, said.as_str()),
                (StatusCode::BAD_REQUEST, refusal.as_str()),
                "the {route} route did not refuse {bad:?} at the door"
            );
        }
        // The upload answers in its own shape, `{ok:false, error}` beside its clock, and minted its
        // name for the write's argv in the same change.
        let upload = block(Box::pin(async {
            super::super::upload::api_upload(
                name(),
                axum::http::HeaderMap::new(),
                axum::body::Body::empty(),
            )
            .await
            .into_response()
        }));
        let (got, said) = read(upload);
        let said: serde_json::Value = serde_json::from_str(&said).unwrap();
        assert_eq!(
            (got, &said["ok"], &said["error"]),
            (
                StatusCode::OK,
                &serde_json::json!(false),
                &serde_json::json!(refusal)
            ),
            "the upload route did not refuse {bad:?} at the door: {said}"
        );
        assert_eq!(
            snapshot(&home),
            before,
            "a refused name still changed something under the fleet's home"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}

//! skein's own settings, and the sync connections a box is provisioned with. One box's settings are
//! `boxsettings`.

use super::*;

/// The configured work-tracking connections. Never carries a Plane token — only whether one is
/// stored, which is the whole question the settings screen needs answered.
pub(super) async fn api_sync_status() -> Json<skein::tracking::SyncStatus> {
    Json(skein::tracking::sync_status())
}

/// Every box's disk ask with the host's answer over it, waiting or decided (`diskask::fleet_asks`):
/// the Inbox lists the decided ones under "Answered today", as it does the other kinds
/// (SKEIN-1634). A box keeps one ask, so a decision is listed until the box asks again.
pub(super) async fn api_disk_asks() -> Answer<Vec<skein::diskask::Ask>> {
    blocking(skein::diskask::fleet_asks).await.map(Json)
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
pub(super) async fn api_save_connection(
    Json(req): Json<ConnectionReq>,
) -> Answer<skein::tracking::SyncStatus> {
    // Blocking, as the two below: the gateway is asked over the network.
    answered(bad, move || {
        skein::tracking::upsert_connection(
            req.id.as_deref(),
            &req.label,
            &req.gateway_url,
            req.token.as_deref().filter(|t| !t.trim().is_empty()),
        )
        .map(|_| skein::tracking::sync_status())
    })
    .await
}

/// Forget a connection entirely. Refused while a repo still selects it — see `remove_connection`.
///
/// The body has to carry the connection's name as the person typed it, `{"name": <typed>}`
/// (SKEIN-1944), as forgetting its token does.
pub(super) async fn api_remove_connection(
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Answer<serde_json::Value> {
    let what = "remove it and its Plane token";
    let typed = super::typed_name(&body);
    skein::tracking::connection_confirm_refused(&id, typed.as_deref(), what).map_err(bad)?;
    answered(bad, move || {
        skein::tracking::remove_connection(&id).map(status_with_warning)
    })
    .await
}

/// The work-tracking status, carrying a `warning` when a token waiting to be revoked at a
/// connection being forgotten still could not be (SKEIN-1333).
fn status_with_warning(warning: Option<String>) -> serde_json::Value {
    let mut status = serde_json::to_value(skein::tracking::sync_status()).unwrap_or_default();
    if let (Some(warning), Some(map)) = (warning, status.as_object_mut()) {
        map.insert("warning".into(), warning.into());
    }
    status
}

/// Forget one connection's stored token, keeping the connection itself. Refused while a box holds a
/// token only it can revoke — see `forget_connection_token`.
pub(super) async fn api_forget_connection_token(
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Answer<serde_json::Value> {
    let what = "forget its Plane token";
    let typed = super::typed_name(&body);
    skein::tracking::connection_confirm_refused(&id, typed.as_deref(), what).map_err(bad)?;
    answered(bad, move || {
        skein::tracking::forget_connection_token(&id).map(status_with_warning)
    })
    .await
}

/// Mint this box a tracker token and register the `sync` MCP server inside it. Spends a network
/// round trip and creates a real credential, so — like verify — it only ever happens on a click.
///
/// The box is running (provisioning refuses one that is not), and its agent read its MCP servers
/// as it started, so a success always carries `restart_agent: true`: the tracker's tools reach the
/// agent at its next start, and the page offers `POST /api/boxes/:name/restart-agent` (SKEIN-1616).
pub(super) async fn api_sync_provision(BoxName(name): BoxName) -> Answer<serde_json::Value> {
    answered(bad, move || {
        skein::tracking::sync_provision_box(&name).map(provisioned)
    })
    .await
}

/// A provisioned box's answer: what happened, and that its agent must restart to see it.
fn provisioned(note: String) -> serde_json::Value {
    serde_json::json!({ "note": note, "restart_agent": true })
}

/// Read skein's app settings (the cockpit's toggles).
pub(super) async fn api_settings() -> Answer<serde_json::Value> {
    blocking(|| shown(&skein::config::load_config()))
        .await
        .map(Json)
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

/// What a setting whose default is `like` takes, in words.
fn wants(like: &serde_json::Value) -> &'static str {
    match like {
        serde_json::Value::Bool(_) => "it is on or off, true or false",
        serde_json::Value::Number(n) if n.is_f64() => "it is a number",
        serde_json::Value::Number(_) => "it is a whole number, 0 or more",
        _ => "it is text",
    }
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
pub(super) async fn api_set_settings(
    Json(patch): Json<serde_json::Value>,
) -> Answer<serde_json::Value> {
    blocking(move || set_settings(&patch)).await?.map(Json)
}

/// [`api_set_settings`], which waits for the settings' lock and sometimes the repo list's.
fn set_settings(patch: &serde_json::Value) -> Result<serde_json::Value, Refused> {
    let Some(patch) = patch.as_object() else {
        return Err(bad("settings must be an object"));
    };
    // The merge happens INSIDE the lock, against settings read inside it. Reading the base outside
    // is what made two tabs lose each other: each merged its patch onto a snapshot taken before the
    // other saved, so the second write put the first one's field back to what it had been.
    //
    // A value the settings refuse is a 400 carrying the sentence, and nothing is written: the browser
    // store's limits are checked here (SKEIN-1357), against the merged result, so a page that sends
    // one of the pair is judged with the other as stored.
    let mut refused: Option<String> = None;
    // Only what is sent is judged: a `config.json` with a key this skein does not know is still read
    // and still saved over.
    let known = serde_json::to_value(skein::config::Config::default()).unwrap_or_default();
    for key in patch.keys().filter(|k| *k != "held") {
        if known.get(key).is_none() {
            return Err(bad(format!(
                "skein has no setting called {key}. Nothing was saved."
            )));
        }
    }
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
            for (key, value) in patch.iter().filter(|(key, _)| *key != "held") {
                // Each alone over the defaults, so the one that is of the wrong kind is named.
                let mut alone = known.clone();
                alone[key] = value.clone();
                if serde_json::from_value::<skein::config::Config>(alone).is_err() {
                    let why = format!(
                        "{key} cannot be {value}: {}. Nothing was saved.",
                        wants(&known[key])
                    );
                    refused = Some(why.clone());
                    return Err(why);
                }
                merged.insert(key.clone(), value.clone());
            }
            let mut next: skein::config::Config =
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
            // A throttle above the cap acts at the cap (`fleet::box_limits`), so it is kept as that.
            if skein::fleet::throttle_is_above(&next.box_memory_max, &next.box_memory_high) {
                next.box_memory_high = next.box_memory_max.clone();
            }
            *c = next;
            Ok(())
        })
    };
    let saved = match turning_off {
        false => save(),
        true => skein::repos::unless_holding(save)
            .map_err(|still| conflict(still.said).with("repos", still.repos))?,
    };
    if let Some(why) = refused {
        return Err(bad(why));
    }
    // Answered with what `GET /api/settings` answers, read back from the stored settings, never
    // with what the closure set: `update_config` repairs a blank fleet name only after the closure
    // has run, so the closure's copy answered `"fleet_sandbox":""` while the file and every later
    // GET said `skein-fleet` (SKEIN-779).
    saved.map_err(failed)?;
    Ok(shown(&skein::config::load_config()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let post = |body: serde_json::Value| answer_of(api_set_settings(Json(body)));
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

    /// **A throttle above the cap is stored as the cap, where it acts, and is not refused**
    /// (SKEIN-2170), whichever of the two is sent.
    ///
    /// What would make it fail: `set_settings` keeping what `box_limits` does not hand the kernel.
    #[test]
    fn a_throttle_above_the_cap_is_stored_as_the_cap() {
        let _env = super::env_lock();
        let home = super::scratch_dir("2170-throttle");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        for (sent, high) in [
            (serde_json::json!({ "box_memory_high": "8g" }), "8g"),
            (serde_json::json!({ "box_memory_max": "4096m" }), "4096m"),
            (serde_json::json!({ "box_memory_high": "3g" }), "3g"),
            (serde_json::json!({ "box_memory_high": "5g" }), "4096m"),
        ] {
            let (status, said) = answer_of(api_set_settings(Json(sent.clone())));
            assert_eq!(status, StatusCode::OK, "{sent}: {said}");
            assert_eq!(skein::config::load_config().box_memory_high, high, "{sent}");
        }
    }

    /// **A save that waits for the settings' lock keeps no other request waiting** (SKEIN-2170): this
    /// runtime has one thread, as every terminal of a one-core fleet shares one.
    ///
    /// What would make it fail: the save run on the runtime's own thread.
    #[test]
    fn a_save_waiting_for_the_lock_holds_up_nothing_else() {
        let _env = super::env_lock();
        let home = super::scratch_dir("2170-lock");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        let held = skein::state::locks::take(&skein::state::locks::config(&home)).unwrap();
        let let_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            drop(held);
        });
        let began = std::time::Instant::now();
        let (other, saved) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let save = tokio::spawn(api_set_settings(Json(
                    serde_json::json!({ "box_memory_max": "18g" }),
                )));
                tokio::time::sleep(Duration::from_millis(50)).await;
                (began.elapsed(), save.await.unwrap())
            });
        let_go.join().unwrap();
        assert!(saved.is_ok(), "{saved:?}");
        assert!(began.elapsed() >= Duration::from_secs(3), "it did not wait");
        assert!(other < Duration::from_secs(2), "held up for {other:?}");
    }

    /// **A setting skein does not have, or one of the wrong kind, is refused by name and nothing is
    /// saved** (SKEIN-2142), a good one sent beside it included. What the page read back, `held`
    /// among it, is still taken, and so is a save over a file that holds a key skein does not know.
    ///
    /// What would make it fail: the keys not looked at (a misspelt one is answered 200 and dropped),
    /// or the wrong kind left to the parse of the whole (a 500 that names no setting).
    #[test]
    fn a_setting_skein_does_not_have_or_of_the_wrong_kind_is_refused_by_name() {
        let _env = super::env_lock();
        let home = super::scratch_dir("2142");
        let mut env = super::env_pins();
        env.set("SKEIN_HOME", &home);
        std::fs::write(
            skein::state::home::config(&home),
            r#"{"box_disk_max":"11g","an_old_key":1}"#,
        )
        .unwrap();
        let post = |body: serde_json::Value| answer_of(api_set_settings(Json(body)));
        for (key, value, says) in [
            (
                "box_disk_maximum",
                serde_json::json!("9g"),
                "no setting called box_disk_maximum",
            ),
            ("holds_repos", serde_json::json!("yes"), ": it is on or off"),
            (
                "stale_build_days",
                serde_json::json!(-1),
                "stale_build_days cannot be -1: it is a whole number",
            ),
            (
                "jobs_oversubscribe",
                serde_json::json!([]),
                "jobs_oversubscribe cannot be []: it is a number",
            ),
            (
                "fleet_memory",
                serde_json::json!(26),
                "fleet_memory cannot be 26: it is text",
            ),
        ] {
            let (status, why) = post(serde_json::json!({ key: value, "unused_tool_days": 7 }));
            assert_eq!(status, StatusCode::BAD_REQUEST, "{key}: {why}");
            assert!(why.contains(says), "{key}: {why}");
            assert_eq!(skein::config::load_config().unused_tool_days, 30, "{key}");
        }
        let mut all = shown(&skein::config::load_config());
        assert!(all["held"].is_object(), "{all}");
        all["unused_tool_days"] = 7.into();
        let (status, why) = post(all);
        assert_eq!(status, StatusCode::OK, "{why}");
        let stored = skein::config::load_config();
        assert_eq!(
            (stored.unused_tool_days, stored.box_disk_max.as_str()),
            (7, "11g")
        );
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
        let post = |body: serde_json::Value| answer_of(api_set_settings(Json(body)));
        let stored = || {
            let c = skein::config::load_config();
            [c.box_disk_max, c.fleet_memory, c.fleet_disk, c.fleet_cpus]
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
        // The cores go on the line that makes the sandbox, which `-1` or `0` would fail (SKEIN-2140).
        for value in ["-1", "0", "2.5", "all"] {
            let (status, why) = post(serde_json::json!({ "fleet_cpus": value }));
            assert_eq!(status, StatusCode::BAD_REQUEST, "fleet_cpus={value}: {why}");
            assert!(why.contains("is not a number of cores"), "{value}: {why}");
            assert_eq!(stored(), before, "a refused number of cores was written");
        }
        for value in ["8", ""] {
            let (status, why) = post(serde_json::json!({ "fleet_cpus": value }));
            assert_eq!(status, StatusCode::OK, "{value:?}: {why}");
            assert_eq!(stored()[3], value);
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
        let post = |body: serde_json::Value| answer_of(api_set_settings(Json(body)));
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
        let blank = serde_json::json!({ "fleet_sandbox": "" });
        let (status, body) = answer_of(api_set_settings(Json(blank)));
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
        let post = |body: serde_json::Value| answer_of(api_set_settings(Json(body)));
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
        let answer = provisioned("web-main is tracking work".into());
        assert_eq!(answer["note"], "web-main is tracking work");
        assert_eq!(answer["restart_agent"], true, "{answer}");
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
        let post = |body: serde_json::Value| answer_of(api_set_settings(Json(body)));
        let shown = rt.block_on(api_settings()).unwrap().0;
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
                rt.block_on(api_settings()).unwrap().0["anthropic_telemetry"],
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
}

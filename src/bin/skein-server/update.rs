//! Updating skein: the update check, start, log and cancel, the restart onto a new build, the roll
//! back to the build before it, and who holds the cockpit's port. The agent CLIs are not here:
//! they roll out on their own (`fleet::versions`, served by `versions.rs`).

use super::*;

/// What Settings -> Update draws: skein's own three revisions.
///
/// **Never blocks.** The remote is whatever the last reading found — `update::available` refreshes
/// behind the caller. A settings pane polls this while it is open, and a poller that could wait on
/// GitHub is a pane that hangs when GitHub does.
pub(super) async fn api_update() -> Json<serde_json::Value> {
    let found = tokio::task::spawn_blocking(|| {
        // The token is looked up here rather than inside `update`, so that module needs no opinion
        // about credentials. Absent is fine and common: the repository is public, and an update
        // check that refused without a login would be a check nobody on a fresh fleet ever gets.
        //
        // **The credential for skein's own repository**, by the one resolver every repository-scoped
        // call uses (SKEIN-953): the first repository token in the file may be scoped to some other
        // repository, and GitHub would answer 401 while the one that covers skein's sits one line
        // further down. A read, so
        // the read token may answer it. Where the token came from travels with the answer, because
        // the sentence for a refused one names where to replace it, and that differs by source.
        let (source, token) = match skein::update::slug_of(&skein::fleet::skein_source_url()) {
            Ok(slug) => skein::gitgate::credential_for_repo(&slug, skein::gitgate::Need::Read),
            Err(_) => (skein::gitgate::GhToken::None, None),
        };
        (
            skein::update::available(token),
            skein::update::running(&skein::place::fleet_sandbox()),
            source.key(),
            seal_offer(),
        )
    })
    .await;
    Json(match found {
        Ok((skein, running, token_source, seal)) => serde_json::json!({
            // The host command that sets `$GH_TOKEN`, or null where there is none.
            "set_gh_token": skein::place::Way::here()
                .set_gh_token
                .map(|set| set(&skein::place::fleet_sandbox())),
            "skein": skein,
            "running": running,
            "token_source": token_source,
            "seal": seal,
        }),
        Err(e) => serde_json::json!({ "error": e.to_string() }),
    })
}

/// Start the update, and answer at once. What it is doing comes back on `/api/update/log`.
///
/// It ends by replacing this process, so there is nothing useful to await: a handler that held the
/// request would be a handler whose reply is written by a binary that no longer exists.
pub(super) async fn api_update_start() -> Json<serde_json::Value> {
    let sandbox = skein::place::fleet_sandbox();
    let started = tokio::task::spawn_blocking(move || skein::update::start(&sandbox)).await;
    Json(match started {
        Ok(Ok(())) => serde_json::json!({ "ok": true }),
        Ok(Err(e)) => serde_json::json!({ "ok": false, "error": e }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    })
}

/// The build's output from `from` onwards, and whether it has finished.
///
/// A file read by offset rather than a stream, because the thing being watched ends by killing the
/// connection that would be carrying it — see the note at the top of `skein::update`.
pub(super) async fn api_update_log(
    axum::extract::Query(q): axum::extract::Query<UpdateLogQuery>,
) -> Json<skein::update::Reading> {
    // `spawn_blocking` because reading the log now also settles it, and settling asks the sandbox
    // whether the run is still there — a question that goes over a socket and must not be asked on
    // the async executor, however cheap it usually is.
    let from = q.from.unwrap_or(0);
    let read = tokio::task::spawn_blocking(move || {
        skein::update::log_from(&skein::place::fleet_sandbox(), from)
    })
    .await;
    Json(read.unwrap_or_default())
}

#[derive(serde::Deserialize)]
pub(super) struct UpdateLogQuery {
    from: Option<u64>,
}

/// Stop the update run the pane was showing — the one named in the body, and no other (SKEIN-1037).
///
/// The pane offers this only once the log has been quiet for `update::QUIET_TOO_LONG`, but the rule
/// that it can stop nothing except that one run is `update::cancel`'s, not the page's.
pub(super) async fn api_update_cancel(Json(body): Json<UpdateCancel>) -> Json<serde_json::Value> {
    let sandbox = skein::place::fleet_sandbox();
    let out = tokio::task::spawn_blocking(move || skein::update::cancel(&sandbox, &body.run)).await;
    Json(match out {
        Ok(Ok(skein::update::Cancelled::Stopped)) => {
            serde_json::json!({ "ok": true, "ended": "cancelled" })
        }
        Ok(Ok(skein::update::Cancelled::AlreadyEnded)) => {
            serde_json::json!({ "ok": true, "ended": "finished" })
        }
        Ok(Err(e)) => serde_json::json!({ "ok": false, "error": e }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    })
}

#[derive(serde::Deserialize)]
pub(super) struct UpdateCancel {
    #[serde(default)]
    run: String,
}

/// "Restart on new build": the doorway's in-place reload, answered before it lands — see
/// `update::restart`. What the page does next is poll `/api/health` for the new `build`.
pub(super) async fn api_restart() -> Json<serde_json::Value> {
    let sandbox = skein::place::fleet_sandbox();
    let out = tokio::task::spawn_blocking(move || skein::update::restart(&sandbox)).await;
    Json(match out {
        Ok(Ok(holder)) => serde_json::json!({ "ok": true, "holder": holder }),
        Ok(Err(skein::update::NotRestarted::NothingNewer)) => {
            serde_json::json!({ "ok": false, "why": "nothing-newer" })
        }
        Ok(Err(skein::update::NotRestarted::NoDoorway(holder))) => {
            serde_json::json!({ "ok": false, "why": "no-doorway", "holder": holder })
        }
        Err(e) => serde_json::json!({ "ok": false, "why": "failed", "error": e.to_string() }),
    })
}

/// Roll back to the build before this one, or forward again after a roll back (SKEIN-1877): the
/// links change places and the doorway is reloaded, answered before it lands — see
/// `update::roll_back`. `to` is the release the pane offered, so a stale page cannot roll twice.
/// What the page does next is poll `/api/health` until another build answers.
pub(super) async fn api_rollback(Json(body): Json<RollTo>) -> Json<serde_json::Value> {
    let sandbox = skein::place::fleet_sandbox();
    let out =
        tokio::task::spawn_blocking(move || skein::update::roll_back(&sandbox, &body.to)).await;
    Json(match out {
        Ok(Ok(rolled)) => serde_json::json!({
            "ok": true,
            "rolled": if rolled == skein::fleet::Rolled::Back { "back" } else { "forward" },
        }),
        Ok(Err(skein::update::NotRolled::NothingToRollTo)) => {
            serde_json::json!({ "ok": false, "why": "nothing-to-roll-to" })
        }
        Ok(Err(skein::update::NotRolled::Moved)) => {
            serde_json::json!({ "ok": false, "why": "moved" })
        }
        Ok(Err(skein::update::NotRolled::NoDoorway(holder))) => {
            serde_json::json!({ "ok": false, "why": "no-doorway", "holder": holder })
        }
        Err(e) => serde_json::json!({ "ok": false, "why": "failed", "error": e.to_string() }),
    })
}

#[derive(serde::Deserialize)]
pub(super) struct RollTo {
    #[serde(default)]
    to: String,
}

/// The seal the Update pane offers (TARGET.md 1c): `{to, changes}`, `to` the schema sealing moves the
/// volume to and `changes` what each held migration does, or null when this build holds nothing the
/// volume has not had.
fn seal_offer() -> serde_json::Value {
    let held = skein::volume::unsealed(&skein::config::skein_home());
    match held.last() {
        Some(last) => serde_json::json!({
            "to": last.to,
            "changes": held.iter().map(|m| m.what).collect::<Vec<_>>(),
        }),
        None => serde_json::Value::Null,
    }
}

/// Seal the update: run the schema changes this build held and move the volume's number, after
/// which the build before cannot open it — see `volume::seal_update`. `to` is the schema the pane
/// offered, so a stale page cannot seal what it was not shown.
pub(super) async fn api_seal(Json(body): Json<SealTo>) -> Json<serde_json::Value> {
    let out = tokio::task::spawn_blocking(move || {
        skein::volume::seal_update(&skein::config::skein_home(), body.to)
    })
    .await;
    Json(match out {
        Ok(Ok(schema)) => serde_json::json!({ "ok": true, "schema": schema }),
        Ok(Err(skein::volume::NotSealed::Moved)) => {
            serde_json::json!({ "ok": false, "why": "moved" })
        }
        Ok(Err(skein::volume::NotSealed::Failed(e))) => {
            serde_json::json!({ "ok": false, "why": "failed", "error": e })
        }
        Err(e) => serde_json::json!({ "ok": false, "why": "failed", "error": e.to_string() }),
    })
}

#[derive(serde::Deserialize)]
pub(super) struct SealTo {
    #[serde(default)]
    to: u32,
}

/// Who holds the cockpit's port, asked by whichever server answers — `GET /api/update/restart`,
/// read by the page when a restart did not bring the new build up.
pub(super) async fn api_holder() -> Json<Option<skein::update::PortHolder>> {
    let sandbox = skein::place::fleet_sandbox();
    Json(
        tokio::task::spawn_blocking(move || skein::update::port_holder(&sandbox))
            .await
            .ok(),
    )
}

//! Updating skein: the update check, start, log and cancel, the restart onto a new build, the roll
//! back to the build before it, and who holds the cockpit's port. The agent CLIs are not here:
//! they roll out on their own (`fleet::versions`, served by `versions.rs`).

use super::*;

/// What Settings -> Update draws: skein's own three revisions.
///
/// **Never blocks.** The remote is whatever the last reading found — `update::available` refreshes
/// behind the caller. A settings pane polls this while it is open, and a poller that could wait on
/// GitHub is a pane that hangs when GitHub does.
pub(super) async fn api_update() -> Answer<serde_json::Value> {
    blocking(|| {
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
        serde_json::json!({
            "skein": skein::update::available(token),
            "running": skein::update::running(&skein::place::fleet_sandbox()),
            "token_source": source.key(),
            "seal": seal_offer(),
            // The host command that sets `$GH_TOKEN`, or null where there is none.
            "set_gh_token": skein::place::Way::here()
                .gh_token
                .as_ref()
                .map(|secret| (secret.set)(&skein::place::fleet_sandbox())),
        })
    })
    .await
    .map(Json)
}

/// The newer release of skein that is out, and what of this one is older than it. From what was last
/// heard: this asks GitHub nothing.
pub(super) async fn api_update_release() -> Answer<skein::update::released::Released> {
    blocking(skein::update::released::released).await.map(Json)
}

/// Start the update, and answer at once. What it is doing comes back on `/api/update/log`.
///
/// It ends by replacing this process, so there is nothing useful to await: a handler that held the
/// request would be a handler whose reply is written by a binary that no longer exists.
pub(super) async fn api_update_start() -> Answer<serde_json::Value> {
    let sandbox = skein::place::fleet_sandbox();
    answered(conflict, move || {
        skein::update::start(&sandbox).map(|()| serde_json::json!({}))
    })
    .await
}

/// The build's output from `from` onwards, and whether it has finished.
///
/// A file read by offset rather than a stream, because the thing being watched ends by killing the
/// connection that would be carrying it — see the note at the top of `skein::update`.
pub(super) async fn api_update_log(
    axum::extract::Query(q): axum::extract::Query<UpdateLogQuery>,
) -> Answer<skein::update::Reading> {
    // `spawn_blocking` because reading the log now also settles it, and settling asks the sandbox
    // whether the run is still there — a question that goes over a socket and must not be asked on
    // the async executor, however cheap it usually is.
    let from = q.from.unwrap_or(0);
    blocking(move || skein::update::log_from(&skein::place::fleet_sandbox(), from))
        .await
        .map(Json)
}

#[derive(serde::Deserialize)]
pub(super) struct UpdateLogQuery {
    from: Option<u64>,
}

/// Why a press did nothing, when it is one the page has words or a colour of its own for (`code`,
/// `cockpit/src/update.mjs`).
fn unpressed(code: &str, why: &str) -> Refused {
    conflict(why).code(code)
}

/// Without a doorway a reload would replace nothing. `holder` is who has the port, which the page
/// makes its sentence and the command to copy from.
fn no_doorway(holder: skein::update::PortHolder) -> Refused {
    unpressed(
        "no-doorway",
        "no doorway started this server, so nothing would start it again",
    )
    .with("holder", serde_json::json!(holder))
}

/// Stop the update run the pane was showing — the one named in the body, and no other (SKEIN-1037).
///
/// The pane offers this only once the log has been quiet for `update::QUIET_TOO_LONG`, but the rule
/// that it can stop nothing except that one run is `update::cancel`'s, not the page's.
pub(super) async fn api_update_cancel(Json(body): Json<UpdateCancel>) -> Answer<serde_json::Value> {
    let sandbox = skein::place::fleet_sandbox();
    answered(conflict, move || {
        let ended = match skein::update::cancel(&sandbox, &body.run)? {
            skein::update::Cancelled::Stopped => "cancelled",
            skein::update::Cancelled::AlreadyEnded => "finished",
        };
        Ok::<_, String>(serde_json::json!({ "ended": ended }))
    })
    .await
}

#[derive(serde::Deserialize)]
pub(super) struct UpdateCancel {
    #[serde(default)]
    run: String,
}

/// "Restart on new build": the doorway's in-place reload, answered before it lands — see
/// `update::restart`. What the page does next is poll `/api/health` for the new `build`.
pub(super) async fn api_restart() -> Answer<serde_json::Value> {
    use skein::update::NotRestarted;
    let sandbox = skein::place::fleet_sandbox();
    let refuse = |why| match why {
        NotRestarted::NothingNewer => unpressed(
            "nothing-newer",
            "Nothing to restart: the build answering this page is already the installed one.",
        ),
        NotRestarted::NoDoorway(holder) => no_doorway(holder),
    };
    answered(refuse, move || {
        skein::update::restart(&sandbox).map(|holder| serde_json::json!({ "holder": holder }))
    })
    .await
}

/// Roll back to the build before this one, or forward again after a roll back (SKEIN-1877): the
/// links change places and the doorway is reloaded, answered before it lands — see
/// `update::roll_back`. `to` is the release the pane offered, so a stale page cannot roll twice.
/// What the page does next is poll `/api/health` until another build answers.
pub(super) async fn api_rollback(Json(body): Json<RollTo>) -> Answer<serde_json::Value> {
    use skein::update::NotRolled;
    let sandbox = skein::place::fleet_sandbox();
    let refuse = |why| match why {
        NotRolled::NothingToRollTo => unpressed(
            "nothing-to-roll-to",
            "Not rolled: there is no other build to go to.",
        ),
        NotRolled::Moved => unpressed(
            "moved",
            "Not rolled: the builds changed after this page read them, so nothing was done. The \
             pane now shows them as they are.",
        ),
        NotRolled::NoDoorway(holder) => no_doorway(holder),
    };
    answered(refuse, move || {
        let rolled = skein::update::roll_back(&sandbox, &body.to)?;
        let way = if rolled == skein::fleet::Rolled::Back {
            "back"
        } else {
            "forward"
        };
        Ok(serde_json::json!({ "rolled": way }))
    })
    .await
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
pub(super) async fn api_seal(Json(body): Json<SealTo>) -> Answer<serde_json::Value> {
    use skein::volume::NotSealed;
    let refuse = |why| match why {
        NotSealed::Moved => unpressed(
            "moved",
            "Not sealed: the build changed after this page read it, so nothing was done. The pane \
             now shows it as it is.",
        ),
        NotSealed::Failed(why) => failed(why),
    };
    answered(refuse, move || {
        skein::volume::seal_update(&skein::config::skein_home(), body.to)
            .map(|schema| serde_json::json!({ "schema": schema }))
    })
    .await
}

#[derive(serde::Deserialize)]
pub(super) struct SealTo {
    #[serde(default)]
    to: u32,
}

/// Who holds the cockpit's port, asked by whichever server answers — `GET /api/update/restart`,
/// read by the page when a restart did not bring the new build up.
pub(super) async fn api_holder() -> Answer<skein::update::PortHolder> {
    let sandbox = skein::place::fleet_sandbox();
    blocking(move || skein::update::port_holder(&sandbox))
        .await
        .map(Json)
}

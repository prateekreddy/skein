//! The board's boxes: what needs you, creating a box and watching its act, and the per-box
//! routes — its transcript, files and mail, and the presses that restart, stop or destroy it.

use super::*;

/// Everything that stopped and is waiting on you, most urgent first.
///
/// **Not on the two-second tick.** It is a surface's call rather than the board's, which is what
/// keeps `signal::board_tick` honest.
pub(super) async fn api_queue() -> Result<Json<serde_json::Value>, Died> {
    queue_body(skein::queue::who_needs_you).await
}

/// [`api_queue`]'s answer, over the Inbox as `read` finds it.
async fn queue_body(
    read: impl FnOnce() -> Vec<skein::queue::Row> + Send + 'static,
) -> Result<Json<serde_json::Value>, Died> {
    let rows = blocking(read).await?;
    // **The standing travels with the rows it was derived from.** `queue::standing` reads the same
    // list, so a client that asked for one and computed the other would be a second implementation
    // of the rule — and the two disagree the day the rule changes, in the direction of a board that
    // says "nothing needs you" over a list of things that do.
    //
    // `waiting` rather than `rows`, because `Standing::NeedsYou` serialises its own `rows` count and
    // two fields of that name in one document is a footgun for whoever reads it next.
    Ok(Json(serde_json::json!({
        "standing": skein::queue::standing(&rows),
        "waiting": rows,
    })))
}

/// Start creating a box, and hand back the act to watch.
///
/// **Not a POST that returns 201.** Creating a box is minutes of clone, substrate and provisioning,
/// and docs/decisions/five-nouns-replace-the-primitives.md is explicit that an Act is streaming and unacknowledged — so what a caller gets is the
/// identity of something running, which it can watch, poll, or come back to after its stream has
/// closed. That last one is the property a plain POST would lose and the reason
/// `fleet::remember_start_failure` had to exist.
pub(super) async fn api_create_box(
    Path(name): Path<String>,
    Json(body): Json<CreateBox>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    // **A box is not a branch** (rebuild 0.3, SKEIN-1584). `name` is the box's key, `<repo>-<short
    // name>`; `repo` says which repo it is made in, so a key the prefix rule would hand to another
    // repo is still made where the person asked; `branch` is optional and empty means the repo's
    // base. Admitting records the repo and refuses a key a box already has — which is what replaces
    // one box per branch.
    let mut branch = body.branch.trim().to_string();
    let mut agent = body.agent.filter(|a| !a.is_empty());
    // One skein does not have is refused, not made with the repo's own (SKEIN-2097). `again` reads
    // the box's record instead.
    if let Some(unknown) = agent
        .as_deref()
        .filter(|a| !body.again && !skein::runtime::valid_runtime(a))
    {
        let why = format!(
            "{}. No box was made.",
            skein::runtime::runtime_refusal(unknown)
        );
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": why })),
        )
            .into_response();
    }
    // Refused before the box is admitted, so a task that cannot be given makes no box.
    if let Err(why) = skein::sandbox::first_task_fits(&body.task) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": why })),
        )
            .into_response();
    }
    let admitted = {
        let (name, repo, again) = (name.clone(), body.repo.clone(), body.again);
        tokio::task::spawn_blocking(move || match again {
            true => skein::fleet::admit_again(&name).map(Some),
            false => skein::fleet::admit_new_box(&name, &repo).map(|_| None),
        })
        .await
    };
    match admitted {
        Ok(Ok(None)) => {}
        // What the box was first asked for, from skein's record of it and not from this request.
        Ok(Ok(Some(spec))) => {
            branch = spec.branch;
            agent = Some(spec.agent).filter(|a| skein::runtime::valid_runtime(a));
        }
        Ok(Err(skein::fleet::Refused::Bad(why))) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": why })),
            )
                .into_response()
        }
        Ok(Err(skein::fleet::Refused::Taken(why))) => {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({ "error": why })),
            )
                .into_response()
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": e.to_string() })),
            )
                .into_response()
        }
    }
    // Kept for the box's first agent session, which the first attach makes; written for every new
    // box, so an empty task also forgets one left by an earlier box of the same name. A create sent
    // again leaves the kept one, which no session has been given yet.
    let given = {
        let (name, task, again) = (name.clone(), body.task.clone(), body.again);
        tokio::task::spawn_blocking(move || match again {
            true => Ok(()),
            false => skein::sandbox::give_first_task(&name, &task),
        })
        .await
    };
    if let Ok(Err(why)) | Err(why) = given.map_err(|e| e.to_string()) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(
                serde_json::json!({ "error": format!("the first task could not be kept: {why}") }),
            ),
        )
            .into_response();
    }
    let id = skein::act::creating(&name);
    let boxed = name.clone();
    // `Attach::No`: the terminal path ends by attaching because a person is already looking at it.
    // A surface that is not a terminal wants the box made and will attach separately, or not at all
    // — and an attach with nobody on the other end is a tmux session talking to a closed pipe.
    let command = blocking(move || {
        skein::sandbox::launch_command_as(
            &name,
            &branch,
            agent.as_deref(),
            skein::sandbox::Attach::No,
        )
    })
    .await;
    // An empty command would run, end well, and read as a box that was made.
    let command = match command {
        Ok(command) => command,
        Err(died) => return died.into_response(),
    };
    match skein::act::begin(&id, &command) {
        Ok(look) => {
            keep_a_launch_that_never_ran(id.clone(), boxed.to_string());
            (StatusCode::ACCEPTED, Json(look)).into_response()
        }
        // 409, because the thing that stops a second create is that one is already running — which
        // is a conflict rather than a bad request, and the message says which act to watch.
        Err(why) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": why })),
        )
            .into_response(),
    }
}

/// Follow a create act to its end, settle in this server what it disturbed, and keep the reason
/// when its command never ran.
///
/// **The transcript is not the record.** An act holds what the command said for `act::RETENTION`
/// and then forgets it, and it is only ever in this server's memory — so a create that died because
/// `skein` could not be executed leaves nothing behind, and the next surface to ask about the box
/// reads `starts/<box>.err`, finds nothing, and says no start was attempted (SKEIN-589).
fn keep_a_launch_that_never_ran(id: String, name: String) {
    tokio::spawn(async move {
        let Some((_, mut rest)) = skein::act::watch(&id) else {
            return;
        };
        // An act that ended before the watch began sent its empty chunk to nobody, and waiting for
        // it would wait for ever, with the add dialog waiting on the stream behind it (SKEIN-1938).
        // Looked at after subscribing: the act says `Ended` before it sends that chunk, so one still
        // running here sends it to this receiver.
        let ended = matches!(
            skein::act::look(&id).map(|l| l.state),
            Some(skein::act::State::Ended { .. })
        );
        // Drained to the end rather than polled: the empty chunk is the act's own "there will be no
        // more", and a closed channel is the only other thing that cannot be mistaken for a slow act.
        if !ended {
            loop {
                match rest.recv().await {
                    Ok(chunk) if chunk.is_empty() => break,
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => break,
                }
            }
        }
        // The create ran in a child, whose settle reached the child's gates; these are this
        // server's, which the board reads (SKEIN-1887). However it ended, as the child's does.
        skein::fleet::settle(skein::operation::BoxLifecycle::Start);
        // The add dialog that made the box waits on this act's route rather than asking it every
        // second (SKEIN-1938): it ended, so its answer changed.
        skein::stream::stale(&format!("/api/acts/{id}"));
        let Some(look) = skein::act::look(&id) else {
            return;
        };
        // `-1` is act's word for "killed by a signal", which is not an exit code and not this
        // failure; `u32::try_from` is what refuses it rather than a second check that could disagree.
        let skein::act::State::Ended { code } = look.state else {
            return;
        };
        let Ok(code) = u32::try_from(code) else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || {
            skein::sandbox::remember_launch_never_ran(&name, code)
        })
        .await;
    });
}

#[derive(serde::Deserialize)]
pub(super) struct CreateBox {
    /// The repo id the box is made in. Required: empty is refused by `fleet::admit_new_box`.
    #[serde(default)]
    repo: String,
    /// A branch to start on; absent or empty is the repo's base branch.
    #[serde(default)]
    branch: String,
    /// The agent it runs; absent or empty is the repo's own.
    #[serde(default)]
    agent: Option<String>,
    /// What the box's agent starts on, in the owner's words: its first prompt (SKEIN-1675).
    /// Absent or empty, the agent opens idle, as it always has.
    #[serde(default)]
    task: String,
    /// Send again the create of a box whose first start failed, on the branch, the agent and the
    /// task it was given then (`fleet::admit_again`). The fields above are not read.
    #[serde(default)]
    again: bool,
}

/// A short name for a new box of this repo that no box of it has — what the create dialog fills
/// in, two words, for the person to keep or type over.
///
/// `name` is the short name and `box` the key the create route takes, so a page has no join to
/// get wrong. A suggestion reserves nothing: two dialogs offered the same name meet the create's
/// 409 rather than one box.
pub(super) async fn api_suggest_box_name(Path(id): Path<String>) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        skein::repos::load_repos()
            .iter()
            .any(|r| r.id == id)
            .then(|| {
                let short = skein::fleet::suggest_short_name(&id);
                let key = skein::fleet::box_key(&id, &short);
                (short, key)
            })
    })
    .await;
    match answer {
        Ok(Some((short, key))) => {
            Json(serde_json::json!({ "name": short, "box": key })).into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "no registered repo by that id" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// What an act is doing, and everything it has said. Readable after it has ended, which is the
/// whole point.
pub(super) async fn api_act(Path(id): Path<String>) -> Response {
    match skein::act::look(&id) {
        Some(look) => Json(look).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "no such act — it may have finished longer ago than the warden keeps them"
            })),
        )
            .into_response(),
    }
}

/// Snapshot of the fleet, on request. `load_views` is blocking, so it runs on the blocking pool and
/// never inline on an async worker — see `start_producing` for why blocking a worker stalls every
/// terminal websocket scheduled on it.
///
/// Still here after the stream became one producer, and for two reasons: a surface that wants the
/// picture once should not have to open a stream to get it, and it is what a client re-syncs from
/// when it is told it has fallen behind.
pub(super) async fn api_boxes() -> Result<Json<Vec<BoxView>>, Died> {
    blocking(load_views).await.map(Json)
}

/// The box's conversation as its own record has it — survives a reboot, a server restart, a page
/// reload and the scrollback limit, none of which the rendered terminal does. `?bytes=` is how much
/// of the tail to read; the cockpit doubles it to page backwards. `?before=<RFC 3339>&steps=N` is
/// instead the last N messages before that moment — what led up to an ask (SKEIN-1590).
pub(super) async fn api_transcript(
    Path(name): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    if let Some(before) = q.get("before").filter(|b| !b.is_empty()) {
        let Ok(before) = chrono::DateTime::parse_from_rfc3339(before) else {
            return (StatusCode::BAD_REQUEST, "before is an RFC 3339 time").into_response();
        };
        let steps = match q.get("steps").filter(|s| !s.is_empty()) {
            None => 5,
            Some(steps) => match steps.parse::<usize>() {
                Ok(steps) if steps > 0 => steps,
                _ => return (StatusCode::BAD_REQUEST, "steps is a count").into_response(),
            },
        };
        let before = before.with_timezone(&chrono::Utc);
        return match tokio::task::spawn_blocking(move || {
            skein::transcript::read_transcript_before(&name, before, steps)
        })
        .await
        {
            Ok(Ok(view)) => Json(view).into_response(),
            Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
            Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
        };
    }
    let bytes = q
        .get("bytes")
        .and_then(|b| b.parse::<u64>().ok())
        .unwrap_or(256 * 1024);
    // `?session=&at=` — what a search result names — opens that record around that message.
    let session = q.get("session").filter(|s| !s.is_empty()).cloned();
    let at = match q.get("at").filter(|a| !a.is_empty()) {
        None => None,
        Some(at) => match at.parse::<u64>() {
            Ok(at) => Some(at),
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid message offset").into_response(),
        },
    };
    match tokio::task::spawn_blocking(move || {
        skein::transcript::read_transcript_at(&name, bytes, session.as_deref(), at)
    })
    .await
    {
        Ok(Ok(view)) => Json(view).into_response(),
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

/// Search the box's conversation: `?q=` as plain text, case-insensitive; `who=user|assistant|both`
/// (both by default); `scope=session` (the newest record, whole — the default) or `scope=all`.
pub(super) async fn api_transcript_search(
    Path(name): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    let query = q.get("q").cloned().unwrap_or_default();
    let Some(who) = skein::transcript::Who::parse(q.get("who").map_or("", |w| w.as_str())) else {
        return (StatusCode::BAD_REQUEST, "who is user, assistant or both").into_response();
    };
    let all = match q.get("scope").map_or("session", |s| s.as_str()) {
        "" | "session" => false,
        "all" => true,
        _ => return (StatusCode::BAD_REQUEST, "scope is session or all").into_response(),
    };
    match tokio::task::spawn_blocking(move || {
        skein::transcript::search_transcript(&name, &query, who, all)
    })
    .await
    {
        Ok(Ok(found)) => Json(found).into_response(),
        Ok(Err(error)) => (StatusCode::BAD_REQUEST, error).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

/// What a destroy would take with it (SKEIN-1313, SKEIN-1596): commits no remote has, uncommitted
/// paths and stashes, asked of a running box and read from a stopped one's checkout
/// (`sandbox::destroy_loss`). `{"known": false, "why"}` when it cannot be read, so the page says
/// that rather than guessing in either direction; `from` says which of the two answered.
pub(super) async fn api_unpushed(Path(name): Path<String>) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    let got = tokio::task::spawn_blocking(move || skein::sandbox::destroy_loss(&name)).await;
    Json(match got {
        Ok(skein::sandbox::Loss::Known { unpushed: u, from }) => serde_json::json!({
            "known": true,
            "commits": u.commits,
            "changes": u.changes,
            "stashes": u.stashes,
            "from": from.as_str(),
        }),
        Ok(skein::sandbox::Loss::Unknown { why }) => {
            serde_json::json!({ "known": false, "why": why })
        }
        Err(e) => serde_json::json!({ "known": false, "why": e.to_string() }),
    })
    .into_response()
}

/// "Save to this Mac" (SKEIN-1658): the box's branches that no remote has, as a git bundle the
/// browser saves (`sandbox::bundle_box`). A download rather than a file kept under `~/.skein`: the
/// cockpit is a page in the owner's browser, so the file lands on the machine they are at, and
/// skein holds no copy to become a backup nobody asked for. `X-Skein-File` names the file and
/// `X-Skein-Branches` lists what it holds, each percent-encoded and comma-separated, so the page
/// can say both. A box with nothing to save, or one that could not be read, is a 409 in words.
/// Nothing here touches a removal: Delete and Remove neither wait on this nor ask for it.
pub(super) async fn api_bundle(Path(name): Path<String>) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    let file = format!(
        "{name}-{}.bundle",
        chrono::Utc::now().format("%Y-%m-%d-%H%M")
    );
    let got = tokio::task::spawn_blocking(move || skein::sandbox::bundle_box(&name)).await;
    let bundle = match got {
        Ok(Ok(bundle)) => bundle,
        Ok(Err(why)) => return (StatusCode::CONFLICT, why).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let branches = bundle
        .branches
        .iter()
        .map(|b| percent_encoded(b))
        .collect::<Vec<_>>()
        .join(",");
    let mut response = bundle.bytes.into_response();
    let headers = response.headers_mut();
    for (key, value) in [
        ("content-type", "application/octet-stream".to_string()),
        (
            "content-disposition",
            format!("attachment; filename=\"{file}\""),
        ),
        ("x-skein-file", file.clone()),
        ("x-skein-branches", branches),
    ] {
        if let Ok(value) = axum::http::HeaderValue::from_str(&value) {
            headers.insert(axum::http::HeaderName::from_static(key), value);
        }
    }
    response
}

/// `s` with every byte outside `[A-Za-z0-9._/-]` as `%XX`, which the page reads back with
/// `decodeURIComponent`. A branch name may hold any character a header value cannot.
fn percent_encoded(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'/' | b'-' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// List a directory in a box's host-side workspace (`?path=rel/dir`, default root). Traversal,
/// absolute paths, and symlink escapes are rejected in the lib (resolve_in_workspace).
/// `?scope=box` lists the whole box from its own `/`, inside the box (SKEIN-1593).
pub(super) async fn api_files(
    Path(name): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    let rel = q.get("path").cloned().unwrap_or_default();
    let scope = skein::files::Scope::from_query(q.get("scope").map(String::as_str));
    let res =
        tokio::task::spawn_blocking(move || skein::files::list_box_files_in(scope, &name, &rel))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
    match res {
        Ok(listing) => Json(listing).into_response(),
        Err(e) => (StatusCode::NOT_FOUND, e).into_response(),
    }
}

/// Read a file in a box's host-side workspace (`?path=rel/file`). Text-ish types are served as
/// text/plain (the UI renders markdown itself), images with their own type so <img> works, and
/// anything else as octet-stream. `X-Truncated: 1` marks a read capped at FILE_READ_CAP.
/// `?scope=box` reads from the whole box, as the listing does.
pub(super) async fn api_file(
    Path(name): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    let rel = q.get("path").cloned().unwrap_or_default();
    let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let scope = skein::files::Scope::from_query(q.get("scope").map(String::as_str));
    let res =
        tokio::task::spawn_blocking(move || skein::files::read_box_file_in(scope, &name, &rel))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
    let (bytes, truncated) = match res {
        Ok(v) => v,
        Err(e) => return (StatusCode::NOT_FOUND, e).into_response(),
    };
    // **An SVG is a document, not a picture**, and this route serves whatever is in a box's tree.
    //
    // It used to answer `image/svg+xml`, which means a `.svg` a box wrote — or one that arrived in a
    // cloned repo — rendered as markup in the cockpit's own origin as soon as anybody navigated to
    // this URL, with the session cookie attached to everything it then did. The in-page path was
    // never the problem: the file viewer draws images with `<img src=…>`, which does not run script
    // in an SVG. Direct navigation was, and a markdown link reaches it.
    //
    // So the inert types are named and everything else is a download. `octet-stream` plus an
    // attachment disposition is the pair that matters — the type alone still lets a browser sniff,
    // which is what `nosniff` on every response now also refuses.
    let ct = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        _ if bytes.contains(&0) => "application/octet-stream", // NUL byte ⇒ not text
        _ => "text/plain; charset=utf-8",
    };
    // `text/plain` is safe to render inline and is most of what this route serves, so only the
    // genuinely opaque answers are pushed to a download.
    let inline = ct != "application/octet-stream";
    let mut response = (
        [
            (axum::http::header::CONTENT_TYPE, ct),
            (
                axum::http::HeaderName::from_static("x-truncated"),
                if truncated { "1" } else { "0" },
            ),
        ],
        bytes,
    )
        .into_response();
    if !inline {
        response.headers_mut().insert(
            axum::http::header::CONTENT_DISPOSITION,
            axum::http::HeaderValue::from_static("attachment"),
        );
    }
    response
}

/// The most of one message from the Inbox to a box, in characters.
const SAY_MAX: usize = 8000;

#[derive(Deserialize)]
pub(super) struct SayReq {
    text: String,
    /// The finish the page drew the box at (`queue::Row::finish`), when it was listed as finished:
    /// the box has its answer, so it is listed no more for that one.
    #[serde(default)]
    finish: Option<String>,
}

/// The owner's own words to a box, from its item in the Inbox (SKEIN-2085): a message in its
/// read-only inbox (`mailbox::send_message`), which its agent reads at its next turn boundary or,
/// idle, is woken with (`src/plugin/hooks/wake.ts`). Never typed into its terminal, where the same
/// keys could answer a dialog that is open there. It answers no request: one that is open stays so.
pub(super) async fn api_say(Path(name): Path<String>, Json(req): Json<SayReq>) -> Response {
    let text = req.text.trim().to_string();
    if text.is_empty() {
        return (StatusCode::BAD_REQUEST, "There is nothing to send.").into_response();
    }
    let long = text.chars().count();
    if long > SAY_MAX {
        let said =
            format!("That is {long} characters, and a message holds {SAY_MAX}. Nothing was sent.");
        return (StatusCode::BAD_REQUEST, said).into_response();
    }
    on_a_box(name, move |name| {
        skein::mailbox::send_message(name, skein::mailbox::OWNER_WORDS_KIND, &text)?;
        // Sent by now, so a mark that does not keep is not a message that did not go.
        if let Some(finish) = req.finish {
            let _ = skein::seen::put_aside(name, &finish);
        }
        Ok(())
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct SetAsideReq {
    finish: String,
}

/// Dismiss a finished box from the Inbox, for the finish the page drew it at (`skein::seen`).
pub(super) async fn api_set_aside(
    Path(name): Path<String>,
    Json(req): Json<SetAsideReq>,
) -> Response {
    on_a_box(name, move |name| skein::seen::put_aside(name, &req.finish)).await
}

/// `act` on the box `name`, when skein has one, and the Inbox drawn again after it.
async fn on_a_box(
    name: String,
    act: impl FnOnce(&skein::util::Name) -> Result<(), String> + Send + 'static,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        let said = skein::util::box_name_refusal(&name);
        return (StatusCode::BAD_REQUEST, said).into_response();
    };
    let done = tokio::task::spawn_blocking(move || {
        if skein::place::shared_record(&name).is_none() {
            let said = format!("There is no box {name}.");
            return (StatusCode::NOT_FOUND, said).into_response();
        }
        match act(&name) {
            Ok(()) => {
                skein::queue::forget_decisions();
                Json(serde_json::json!({ "ok": true })).into_response()
            }
            Err(why) => (StatusCode::INTERNAL_SERVER_ERROR, why).into_response(),
        }
    })
    .await;
    done.unwrap_or_else(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response())
}

/// The Inbox came on a screen or left it (`skein::seen`): how many seconds ago the visit before
/// this one ended, or null in the first there ever was.
pub(super) async fn api_inbox_visit() -> Response {
    match tokio::task::spawn_blocking(skein::seen::visited).await {
        Ok(Ok(ago)) => Json(serde_json::json!({ "last_visit_secs": ago })).into_response(),
        Ok(Err(why)) => (StatusCode::INTERNAL_SERVER_ERROR, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// All cross-box messages, newest first.
pub(super) async fn api_mailbox() -> Json<Vec<skein::mailbox::ShownMessage>> {
    Json(skein::mailbox::load_shown_mailbox())
}

#[derive(Deserialize, Default)]
pub(super) struct RestartAgentReq {
    #[serde(default)]
    runtime: String,
}

/// End the agent's session, which the terminal's next attach starts again. The box goes on.
///
/// **Not for a box a whole start would change** (SKEIN-2061): that one is left as it is and
/// answered with `stale`, the reasons `fleet::why_cover_is_stale` gives and the board's row carries,
/// so the page asks about restarting the whole box. The page picks the restart from its row, which
/// can be from before an update. A box whose launcher is unknown is one of them, as on the board.
/// So is a running box whose last start did not finish (SKEIN-2063), answered with `unfinished`.
pub(super) async fn api_restart_agent(
    Path(name): Path<String>,
    body: Option<Json<RestartAgentReq>>,
) -> Json<serde_json::Value> {
    let Some(name) = skein::util::Name::new(&name) else {
        return Json(
            serde_json::json!({ "ok": false, "error": skein::util::box_name_refusal(&name) }),
        );
    };
    let runtime = body
        .map(|Json(value)| value.runtime)
        .filter(|value| !value.trim().is_empty());
    let result = tokio::task::spawn_blocking(move || {
        if let Some(older) = older_box_answer(&name) {
            return older;
        }
        match skein::sandbox::restart_agent_session(&name, runtime.as_deref()) {
            Ok(()) => serde_json::json!({ "ok": true }),
            Err(error) => serde_json::json!({ "ok": false, "error": error }),
        }
    })
    .await;
    Json(result.unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() })))
}

/// What `restart-agent` answers for a running box that only a whole start brings up to date, or
/// whose last start did not finish; `None` for any other, a stopped one included, whose refusal is
/// the restart's own.
fn older_box_answer(name: &skein::util::Name) -> Option<serde_json::Value> {
    let record = skein::place::shared_record(name)?;
    if skein::fleet::fleet_liveness().get(name.as_str()) != Some(&true) {
        return None;
    }
    // As the board reads it for a box that is up (`state::box_status`), and first, as in the page's
    // plan: the whole box's start is what finishes it.
    if skein::fleet::last_failed_step(name).is_some_and(|s| s >= skein::fleet::StartStep::Provision)
    {
        if let Some(why) = skein::fleet::start_failure_now(name) {
            return Some(serde_json::json!({
                "ok": false,
                "unfinished": why,
                "error": format!(
                    "{name}'s last start did not finish, and restarting its agent alone won't \
                     finish it. Restart the whole box instead"
                ),
            }));
        }
    }
    let stale = skein::fleet::why_cover_is_stale(name, &record);
    if stale.is_empty() {
        return None;
    }
    let keys: Vec<String> = stale.iter().map(|key| key.to_string()).collect();
    Some(serde_json::json!({
        "ok": false,
        "stale": stale,
        "error": format!(
            "{name} started before {}, which restarting its agent alone won't pick up. Restart the \
             whole box instead",
            skein::fleet::restart_reasons_said(&keys)
        ),
    }))
}

/// Boxes with a whole-box restart asked for in this server, so a second press — from another tab,
/// or a page reloaded mid-restart — is told so. Only that refusal: what keeps two starts of a box
/// apart is `fleet::hold_start`, which `sandbox::restart_box` takes under this and would wait on
/// for a second press, and then restart the box twice.
static RESTARTING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// This server's hold on one box's restart, released when it is dropped — on every way out of the
/// route, a panic in the blocking task included.
pub(super) struct Restarting(String);

impl Restarting {
    pub(super) fn take(name: &str) -> Option<Self> {
        let mut held = RESTARTING.lock().unwrap_or_else(|e| e.into_inner());
        if held.iter().any(|n| n == name) {
            return None;
        }
        held.push(name.to_string());
        Some(Restarting(name.to_string()))
    }
}

impl Drop for Restarting {
    fn drop(&mut self) {
        RESTARTING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|n| n != &self.0);
    }
}

/// What `POST /api/boxes/:name/restart` may carry. The cockpit sends nothing; `skein restart`
/// sends its `--branch`, where empty is the repo's base branch and absent is the branch the box was
/// last on ([`skein::sandbox::start_target`]).
#[derive(Deserialize, Default)]
pub(super) struct RestartBoxReq {
    #[serde(default)]
    branch: Option<String>,
}

/// Restart the WHOLE box: stop it and start it again through the launcher this skein installs
/// (SKEIN-1326). The cockpit's one Restart button sends this for a box whose board row reads
/// `cover: "older"` — started under a launcher that is not the current one — and `restart-agent`
/// for every other box. `skein restart` sends it too (SKEIN-1932), and attaches afterwards in its
/// own terminal.
///
/// Waits for the start, which can be minutes, and answers `{ok, branch, warnings}` or
/// `{ok:false, error}`:
/// the person pressed one button and is looking at the row, and a "restarting…" that ends in
/// silence is what a slow start was once reported as. [`skein::sandbox::restart_box`] is the one
/// path, and it keeps a failed start's reason and step for the board. `warnings` is what the start
/// handed back for the person rather than printing to this server's log (SKEIN-1937), an uncapped
/// box's warning: `skein restart` prints it, and the cockpit's Inbox already lists an uncapped box
/// as a failed memory check.
///
/// **One restart of a box at a time, from anywhere** ([`Restarting`]): a second press, a terminal's
/// `skein restart` and the update pane's restart all take the same hold, so none of them stops a
/// box another is still bringing up.
///
/// A box skein never placed is started as `skein start` would start it, a manual box, when a start
/// of it is on record: a first start that failed before placement is exactly the box a person
/// restarts from a terminal. A name with nothing of a box here is refused (SKEIN-2065), since a page
/// that has not heard its box was deleted can still ask.
pub(super) async fn api_restart_box(
    Path(name): Path<String>,
    body: Option<Json<RestartBoxReq>>,
) -> Json<serde_json::Value> {
    let Some(name) = skein::util::Name::new(&name) else {
        return Json(restart_answer(Err(skein::util::box_name_refusal(&name))));
    };
    let Some(held) = Restarting::take(&name) else {
        return Json(restart_answer(Err(format!(
            "{name} is already being restarted — wait for that to finish"
        ))));
    };
    let branch = body.and_then(|Json(req)| req.branch);
    let result = tokio::task::spawn_blocking(move || {
        let _held = held;
        skein::sandbox::restart_box(
            &name,
            branch.as_deref(),
            skein::reports::StopReason::Restart,
        )
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    Json(restart_answer(result))
}

/// What the restart route answers. Its own function so both halves can be asserted without a
/// fleet: a failure carries its reason whole, because the page shows it as the notice, and a cut
/// reason is how a person gets the complaint without the cure.
fn restart_answer(result: Result<skein::sandbox::Restarted, String>) -> serde_json::Value {
    match result {
        Ok(skein::sandbox::Restarted { branch, warnings }) => {
            serde_json::json!({ "ok": true, "branch": branch, "warnings": warnings })
        }
        Err(error) => serde_json::json!({ "ok": false, "error": error.trim() }),
    }
}

/// Stop a box: halt the sandbox (frees compute; resume later via attach). Non-destructive — the box
/// stays listed and goes stale until resumed. Returns {ok} or {ok:false, error}.
///
/// The body says who asked, for the box's row (SKEIN-2008): `{"by": "command"}` from `skein stop`,
/// and anything else, the cockpit's empty body included, is the cockpit's Stop.
pub(super) async fn api_stop(
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> Json<serde_json::Value> {
    let Some(name) = skein::util::Name::new(&name) else {
        return Json(
            serde_json::json!({ "ok": false, "error": skein::util::box_name_refusal(&name) }),
        );
    };
    let why = match serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("by").and_then(|b| b.as_str()).map(str::to_string))
        .as_deref()
    {
        Some("command") => skein::reports::StopReason::Command,
        _ => skein::reports::StopReason::Cockpit,
    };
    let r = tokio::task::spawn_blocking(move || skein::sandbox::stop_box(&name, why)).await;
    Json(match r {
        Ok(Ok(())) => serde_json::json!({ "ok": true }),
        Ok(Err(e)) => serde_json::json!({ "ok": false, "error": e }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    })
}

/// Destroy a box: tear the sandbox down (sbx rm — reclaims its resources) then delist it.
/// Destructive, so the body has to carry the box's name as the person typed it,
/// `{"name": "<box>"}` (SKEIN-1596): a press that did not ask for it is refused before anything is
/// touched. Returns {ok} or {ok:false, error}.
pub(super) async fn api_destroy(Path(name): Path<String>, body: axum::body::Bytes) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return Json(
            serde_json::json!({ "ok": false, "error": skein::util::box_name_refusal(&name) }),
        )
        .into_response();
    };
    let typed = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string));
    if let Err(error) = skein::sandbox::destroy_typed_name(&name, typed.as_deref()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": error })),
        )
            .into_response();
    }
    let r = tokio::task::spawn_blocking(move || skein::sandbox::destroy_box(&name)).await;
    Json(match r {
        Ok(Ok(None)) => serde_json::json!({ "ok": true }),
        // Gone, with something the person has to do about it (SKEIN-1333).
        Ok(Ok(Some(warning))) => serde_json::json!({ "ok": true, "warning": warning }),
        Ok(Err(e)) => serde_json::json!({ "ok": false, "error": e }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    })
    .into_response()
}

/// A box's standing rules (SKEIN-1614): every rule with who set it, its state and its history,
/// and the box's asks to change the owner's — `box_rules::BoxRules`.
pub(super) async fn api_box_rules(Path(name): Path<String>) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    match tokio::task::spawn_blocking(move || skein::box_rules::read_box_rules(&name)).await {
        Ok(Ok(rules)) => Json(rules).into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// The owner's change to a box's rules — add, edit, retract, merge, or an answer to the box's ask
/// (`box_rules::Change`) — answered with the rules after it, or the reason it was refused.
pub(super) async fn api_change_box_rules(
    Path(name): Path<String>,
    Json(change): Json<skein::box_rules::Change>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    let done =
        tokio::task::spawn_blocking(move || skein::box_rules::change_box_rules(&name, &change))
            .await;
    match done {
        Ok(Ok(rules)) => {
            // An answered ask leaves the Inbox now, not when its cached read runs out.
            skein::queue::forget_decisions();
            Json(rules).into_response()
        }
        Ok(Err(e)) => {
            // Refused is usually answered already, so the cached queue is stale (SKEIN-1769).
            skein::queue::forget_decisions();
            (StatusCode::CONFLICT, e).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Every box's asks to change a standing rule, waiting and answered in the last day, as the
/// keeper filed them — `box_rules::RuleAsk`. Read off the host: no box is entered (SKEIN-1664).
/// The Inbox lists the answered ones under "Answered today". A box whose asks could not be read is
/// not this list's to say: the Inbox's own read draws it as a "Could not read" row (SKEIN-1941).
pub(super) async fn api_rule_asks() -> Result<Json<Vec<skein::box_rules::RuleAsk>>, Died> {
    blocking(|| skein::box_rules::fleet_rule_asks().0)
        .await
        .map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A panic while the Inbox is read is a 500, never an Inbox with nothing in it**
    /// (SKEIN-2080): the page keeps what it last drew on one, and draws an empty list as nothing
    /// needing the person.
    ///
    /// What would make it fail: [`queue_body`] standing an empty list in for a read that died.
    #[test]
    fn an_inbox_read_that_died_is_not_answered_as_an_empty_inbox() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a tokio runtime for this test's body");
        let answer = |read: fn() -> Vec<skein::queue::Row>| {
            rt.block_on(async { queue_body(read).await.into_response().status() })
        };
        assert_eq!(answer(Vec::new), StatusCode::OK);
        assert_eq!(
            answer(|| panic!("the read this test breaks")),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    /// The whole-box restart's answer, both halves (SKEIN-1326), and a start's warning carried in
    /// it whole (SKEIN-1937). What would make this fail: the error clipped or wrapped in a phrase
    /// of the route's own, so the notice no longer carries the reason `restart_box` gave — its last
    /// clause is usually what to do; or the warnings left out of the answer, so an uncapped box's
    /// warning reaches only the server's log.
    #[test]
    fn the_restart_route_answers_ok_or_the_reason_whole() {
        let warning = "skein: thing-x is running WITHOUT a memory ceiling (no-limit-computed); a \
                       runaway build in it can take down every other box in the fleet.";
        assert_eq!(
            restart_answer(Ok(skein::sandbox::Restarted {
                branch: "feat/x".into(),
                warnings: vec![warning.into()],
            })),
            serde_json::json!({ "ok": true, "branch": "feat/x", "warnings": [warning] })
        );
        let why = "thing-x was stopped, and starting it again failed: the launcher did not \
                   report an anchor pid. Run `skein restart thing-x` to try again";
        assert_eq!(
            restart_answer(Err(format!("{why}\n"))),
            serde_json::json!({ "ok": false, "error": why })
        );
    }

    /// **A create's act that has ended is named on the event stream** (SKEIN-1938): the add dialog
    /// waits for `stale /api/acts/<id>` where it used to ask the act every second, so a create
    /// whose end is not named leaves that dialog saying "starting" for good.
    ///
    /// The act ends before its follower starts, which is the case of a create whose command could
    /// not even run: its end was sent to nobody. What would make this fail: the `stale` call
    /// dropped (nothing heard), or the follower waiting for an end already sent (it never gets to
    /// the call, and the wait below runs out).
    #[test]
    fn a_create_that_has_ended_is_named_on_the_event_stream() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("1938");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &home);
        let id = skein::act::creating("thing-1938");
        let want = format!("/api/acts/{id}");
        let heard = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a tokio runtime for this test's body")
            .block_on(async {
                let (_, mut rest) = skein::stream::subscribe();
                skein::act::begin(&id, "exit 0").expect("an act that runs `exit 0`");
                let ended = || {
                    matches!(
                        skein::act::look(&id).map(|l| l.state),
                        Some(skein::act::State::Ended { .. })
                    )
                };
                for _ in 0..1000 {
                    if ended() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                assert!(ended(), "`exit 0` did not end within ten seconds");
                keep_a_launch_that_never_ran(id.clone(), "thing-1938".into());
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    loop {
                        match rest.recv().await {
                            Ok(skein::stream::Tick::Stale { route }) if route == want => {
                                return true
                            }
                            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            Err(_) => return false,
                        }
                    }
                })
                .await
                .unwrap_or(false)
            });
        assert!(
            heard,
            "a create that ended was not named on the stream as {want}, so the add dialog waiting \
             on it never learns that the box started"
        );
    }

    /// **The destroy route refuses a press that did not carry the box's typed name, before
    /// anything is touched** (SKEIN-1596). The box is placed, so a route that let any of these
    /// through would go on to its teardown.
    ///
    /// What would make this fail: the guard dropped or moved after the destroy (the answer is then
    /// the teardown's, not the guard's), a body that is not JSON read as consent, or a refusal
    /// that is not a 400 carrying the reason the page shows.
    #[test]
    fn the_destroy_route_refuses_a_press_without_the_box_s_typed_name() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("1596");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", &home)
            // Where nothing listens: a route that let a press through reaches the warden's report.
            .set("SKEIN_WARDEN", "127.0.0.1:1");
        skein::place::record_place(
            "thing-kept",
            &skein::place::PlaceRecord {
                // A sandbox this process is not standing in, so even a route that let a press
                // through could not run the teardown here: the refusal is said in-band instead.
                sandbox: "skein-not-this-one".into(),
                ns_pid: 999_999_999,
                tree: "/boxes/thing-kept/tree".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let run = |body: &'static str| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(async {
                    let r = api_destroy(
                        Path("thing-kept".to_string()),
                        axum::body::Bytes::from_static(body.as_bytes()),
                    )
                    .await;
                    let status = r.status();
                    let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                        .await
                        .unwrap();
                    let said: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                    (status, said)
                })
        };
        for (body, why) in [
            ("", "type the box's name, thing-kept, to destroy it"),
            ("{}", "type the box's name, thing-kept, to destroy it"),
            ("not json", "type the box's name, thing-kept, to destroy it"),
            (
                r#"{"name":"thing-kep"}"#,
                "\"thing-kep\" is not thing-kept: type the box's name exactly to destroy it",
            ),
        ] {
            let (status, said) = run(body);
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {said}");
            assert_eq!(
                said,
                serde_json::json!({ "ok": false, "error": why }),
                "{body}"
            );
            assert!(
                skein::place::shared_record("thing-kept").is_some(),
                "{body} destroyed the box"
            );
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The route over the real path: a box whose first start failed before skein placed it is taken,
    /// not refused (SKEIN-1932), so its refusal is the start's own and is kept for the board; a name
    /// with nothing here is refused and nothing is kept (SKEIN-2065); and a second press while the
    /// first restart is running is refused, with nothing kept.
    ///
    /// What would make this fail: the placement check put back (the refusal is then
    /// `place::unplaced`, and nothing is kept), `restart_box` no longer keeping a refusal from
    /// before its start, or dropping the in-flight hold (the second press then runs the restart
    /// again, and its refusal is kept).
    #[test]
    fn the_restart_route_takes_a_box_it_never_placed_and_refuses_a_second_press() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("1326");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &home);
        let run = |name: &str| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(api_restart_box(Path(name.to_string()), None))
                .0
        };

        let absent = run("thing-nowhere");
        assert!(
            absent["error"]
                .as_str()
                .is_some_and(|why| why.starts_with("there is no box called thing-nowhere")),
            "{absent}"
        );
        assert_eq!(skein::fleet::last_start_failure("thing-nowhere"), None);

        skein::fleet::remember_start_failure("thing-nowhere", "an earlier failure");
        let unplaced = run("thing-nowhere");
        assert_eq!(unplaced["ok"], false, "{unplaced}");
        let why = unplaced["error"].as_str().unwrap_or_default();
        assert!(
            why.starts_with("no registered repo for box thing-nowhere"),
            "a box skein never placed was not taken to its start: {unplaced}"
        );
        assert_eq!(
            skein::fleet::last_start_failure("thing-nowhere").as_deref(),
            Some(why),
            "the restart's refusal was not kept for the board"
        );

        {
            let _held = Restarting::take("thing-busy").expect("nothing holds it yet");
            let second = run("thing-busy");
            assert_eq!(
                second,
                serde_json::json!({ "ok": false,
                    "error": "thing-busy is already being restarted — wait for that to finish" })
            );
            assert_eq!(
                skein::fleet::last_start_failure("thing-busy"),
                None,
                "a press refused for the hold kept a start failure, as if it had started"
            );
        }
        assert!(
            Restarting::take("thing-busy").is_some(),
            "the hold outlived the restart that took it, so this box can never be restarted again"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **Restarting the agent of a box a whole start would change ends nothing, and says why**
    /// (SKEIN-2061): the answer carries the reasons the board's row does. So is one whose last start
    /// did not finish (SKEIN-2063), the answer carrying why; a start that failed before it reached
    /// the box left nothing unfinished in it. One whose launcher is
    /// unknown is one of them, as on the board. A box that is up to date has its agent restarted.
    ///
    /// What would make this fail: `api_restart_agent` not asking `why_cover_is_stale` before it
    /// ends the session (the older boxes' `kill-session` goes out and they answer ok), an unknown
    /// launcher let through, or every box refused (the last one's session is never ended); or the
    /// unfinished start not asked about, or asked about without its step.
    #[test]
    fn restarting_the_agent_of_an_older_box_ends_nothing_and_says_what_it_started_before() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2061");
        let fleet = home.join("fleet");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_WARDEN", "127.0.0.1:1");
        std::fs::create_dir_all(home.join("home")).unwrap();
        skein::config::save_config(&skein::config::Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        // A running box: its record is of another boot, so the sweep asks its socket.
        let sock = fleet.join("thing-x/session.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        let _listening = std::os::unix::net::UnixListener::bind(&sock).expect("a listener");
        let crossed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = crossed.clone();
        let _stood_in = skein::place::seam::install(Box::new(move |argv: &[String]| {
            seen.lock().unwrap().push(argv.join(" "));
            skein::place::seam::nothing(argv, &[&["kill-session -t skein-agent"]])
        }));
        let ask = || {
            skein::fleet::forget_fleet_liveness();
            crossed.lock().unwrap().clear();
            let answer = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a tokio runtime for this test's body")
                .block_on(api_restart_agent(Path("thing-x".to_string()), None))
                .0;
            let ended = crossed
                .lock()
                .unwrap()
                .iter()
                .filter(|argv| argv.contains("kill-session"))
                .count();
            (answer, ended)
        };
        let restart = |launcher: &str| {
            let record = skein::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 1,
                home: "/boxes/thing-x/home".into(),
                tree: "/boxes/thing-x/tree".into(),
                sock: sock.to_string_lossy().into_owned(),
                generation: "test-boot".into(),
                ns_start: 1,
                launcher: launcher.into(),
                ..Default::default()
            };
            skein::place::record_place("thing-x", &record).unwrap();
            ask()
        };

        for older in ["an-older-launcher", ""] {
            assert_eq!(
                restart(older),
                (
                    serde_json::json!({ "ok": false, "stale": ["launcher"],
                        "error": "thing-x started before the last update, which restarting its \
                                  agent alone won't pick up. Restart the whole box instead" }),
                    0
                ),
                "a box on launcher {older:?}"
            );
        }
        assert_eq!(
            restart(&skein::fleet::launcher_revision()),
            (serde_json::json!({ "ok": true }), 1),
            "a box that is up to date"
        );
        // Its last start stopped at `step`, after the record above was written.
        let stopped_at = |step: &str| {
            let current = skein::fleet::launcher_revision();
            restart(&current);
            skein::fleet::remember_start_failure("thing-x", "the kit was not installed");
            let kept = skein::state::starts::step(&home.join("home"), "thing-x");
            std::fs::write(&kept, step).unwrap();
            ask()
        };
        assert_eq!(
            stopped_at("provision"),
            (
                serde_json::json!({ "ok": false, "unfinished": "the kit was not installed",
                    "error": "thing-x's last start did not finish, and restarting its agent alone \
                              won't finish it. Restart the whole box instead" }),
                0
            ),
            "a box whose last start did not finish"
        );
        assert_eq!(
            stopped_at("clone"),
            (serde_json::json!({ "ok": true }), 1),
            "a box that was up before a start that failed early"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A box name is checked where the request enters, and a bad one touches nothing**
    /// (SKEIN-1841). Every `:name` route in this file mints its [`skein::util::Name`] first, and
    /// the paths, sockets and scripts behind it take only that type, so `../x` has to be answered
    /// here — in [`skein::util::box_name_refusal`]'s words, in each route's own shape — and no
    /// file under the fleet's home may appear, vanish or change.
    ///
    /// What would make this fail: `valid_name` loosened to let `..` or `/` through (the routes then
    /// go on to their work and answer something else, and `../x` reaches `box_state` and
    /// `box_root`), or a route that reached its work before minting. A route that skipped the mint
    /// does not compile: nothing outside `util` can build a `Name` around a raw string.
    #[test]
    fn a_climbing_box_name_is_refused_at_every_route_and_nothing_is_touched() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("1841");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            // Where nothing listens, so a route that got past its mint could not report anywhere.
            .set("SKEIN_WARDEN", "127.0.0.1:1");
        // A box beside the climb's target, so the fixture has state that a stray write could land
        // beside, and so the snapshot below is of something rather than of nothing.
        for dir in [
            "home/boxes/web-main",
            "home/declared/web-main",
            "fleet/web-main/tree",
        ] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        std::fs::write(home.join("home/boxes/web-main/rules.jsonl"), "").unwrap();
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

        let bad = "../x";
        let refusal = skein::util::box_name_refusal(bad);
        fn name() -> Path<String> {
            Path("../x".to_string())
        }
        fn query() -> Query<HashMap<String, String>> {
            Query(HashMap::new())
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
        let json_refusal = serde_json::json!({ "ok": false, "error": refusal }).to_string();
        let words = (StatusCode::BAD_REQUEST, refusal.as_str());
        let page = (StatusCode::OK, json_refusal.as_str());
        // Each route, with what it answers a bad name: a 400 in words, or the `{ok:false}` its page
        // reads. Called one at a time and the harmless reads first, so a mint that has stopped
        // refusing fails on one of them before a route that would go on to stop or make something.
        let routes: Vec<(&str, Route, (StatusCode, &str))> = vec![
            (
                "rules",
                Box::new(move || Box::pin(api_box_rules(name()))),
                words,
            ),
            (
                "transcript",
                Box::new(move || Box::pin(api_transcript(name(), query()))),
                words,
            ),
            (
                "transcript search",
                Box::new(move || Box::pin(api_transcript_search(name(), query()))),
                words,
            ),
            (
                "files",
                Box::new(move || Box::pin(api_files(name(), query()))),
                words,
            ),
            (
                "file",
                Box::new(move || Box::pin(api_file(name(), query()))),
                words,
            ),
            (
                "unpushed",
                Box::new(move || Box::pin(api_unpushed(name()))),
                words,
            ),
            (
                "bundle",
                Box::new(move || Box::pin(api_bundle(name()))),
                words,
            ),
            (
                "change rules",
                Box::new(move || {
                    let change = serde_json::json!({ "action": "add", "text": "a rule" });
                    Box::pin(api_change_box_rules(
                        name(),
                        Json(serde_json::from_value(change).unwrap()),
                    ))
                }),
                words,
            ),
            (
                "restart agent",
                Box::new(move || {
                    Box::pin(async move { api_restart_agent(name(), None).await.into_response() })
                }),
                page,
            ),
            (
                "restart box",
                Box::new(move || {
                    Box::pin(async move { api_restart_box(name(), None).await.into_response() })
                }),
                page,
            ),
            (
                "stop",
                Box::new(move || {
                    Box::pin(async move {
                        api_stop(name(), axum::body::Bytes::new())
                            .await
                            .into_response()
                    })
                }),
                page,
            ),
            (
                "destroy",
                Box::new(move || {
                    Box::pin(api_destroy(
                        name(),
                        axum::body::Bytes::from_static(br#"{"name":"../x"}"#),
                    ))
                }),
                page,
            ),
            (
                "create",
                Box::new(move || {
                    let body = serde_json::from_value(serde_json::json!({})).unwrap();
                    Box::pin(api_create_box(name(), Json(body)))
                }),
                words,
            ),
        ];
        assert_eq!(
            routes.len(),
            13,
            "every `:name` route in this file is driven"
        );
        for (route, call, (status, said)) in routes {
            let (got, body) = read(block(call()));
            assert_eq!(
                (got, body.as_str()),
                (status, said),
                "the {route} route did not refuse {bad:?} at the door"
            );
        }
        assert_eq!(
            snapshot(&home),
            before,
            "a refused name still changed something under the fleet's home"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}

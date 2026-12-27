//! The cockpit while this server is still starting: it answers, says which step it is on, and does
//! nothing else (SKEIN-2120).
//!
//! A start repairs before it serves (`serve`, in `main.rs`), which takes tens of seconds on a fleet
//! that just woke. Its port answers from the first of those steps on, with the page and, for
//! everything else, a 503 in the one form a refusal has (`answer.rs`). No request reads or changes
//! anything meanwhile. Whoever asks is told the step; what is the owner's to know, the command that
//! starts skein again and where its log is, goes only to a request with the fleet's token
//! (`apiauth::authorised_so_far`), and never to another machine.
//!
//! **An answer from here is not a server that works**, and [`HEADER`] is on every one so that what
//! waits for a build to work goes on waiting: the doorway, which rolls back a new build that stays at
//! one step long after it says `slow` (`src/server-doorway.py`), the install, `skein-fleet wait`, and a
//! test that needs a ready one.

use super::*;
use axum::extract::{FromRequestParts, Request};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// On every answer of a server that is still starting.
pub(super) const HEADER: &str = "x-skein-starting";

/// How long one step may take before the page also says what to do about it. A repair's commands are
/// each given up sooner than this, and a fleet that just woke is done with all of them. The doorway
/// starts its own, longer count for a new build here (`STEP_SECONDS`, `src/server-doorway.py`).
const LONG: Duration = Duration::from_secs(60);

/// What this start is doing, and since when. `None` once it is over, and in a process that serves
/// without one.
static NOW: Mutex<Option<(&'static str, Instant)>> = Mutex::new(None);

fn now() -> std::sync::MutexGuard<'static, Option<(&'static str, Instant)>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

/// The start has come to `doing`, which finishes the sentence "It is …".
pub(super) fn step(doing: &'static str) {
    *now() = Some((doing, Instant::now()));
}

/// The refusal a request gets now, or `None` once the start is over. `owner` is whether it is the
/// owner's.
fn refusal(owner: bool) -> Option<Refused> {
    let (doing, since) = (*now())?;
    Some(said(doing, since.elapsed(), owner))
}

/// The refusal of a start that has been `doing` one thing for `so_far`: `slow` when that is too
/// long, and for the `owner` `command`, what then starts it again. Their page is given it from the
/// first, for a server that never stays up long enough to be slow.
fn said(doing: &str, so_far: Duration, owner: bool) -> Refused {
    let why = format!("skein is starting. It is {doing}.");
    let refused = |why: String| {
        let refused = Refused::new(StatusCode::SERVICE_UNAVAILABLE, why).with("starting", true);
        match owner {
            true => {
                let (command, ends) = start_again();
                refused.with("command", command).with("ends", ends)
            }
            false => refused,
        }
    };
    if so_far < LONG {
        return refused(why);
    }
    let minutes = match so_far.as_secs() / 60 {
        1 => "a minute".to_string(),
        n => format!("{n} minutes"),
    };
    let log = match owner {
        true => format!(" {} says what it met.", skein::fleet::server_log_path()),
        false => String::new(),
    };
    refused(format!(
        "{why} It has been doing that for {minutes}, which is longer than it should take. Your \
         boxes go on running.{log}"
    ))
    .with("slow", true)
}

/// What a person runs on their host to start the server again, and what else that ends.
fn start_again() -> (String, &'static str) {
    skein::place::Way::here().start_server(
        &skein::fleet::fleet_sandbox(),
        &skein::fleet::start_door_path(),
    )
}

/// The page, its files, and the refusal for all else.
fn router() -> Router {
    vendored()
        .route("/", get(|| async { plain_page() }))
        .fallback(refuse_meanwhile)
        .layer(axum::middleware::map_response(marked))
        .layer(axum::middleware::from_fn(security_headers))
}

async fn marked(mut answer: Response) -> Response {
    let yes = axum::http::HeaderValue::from_static("1");
    answer.headers_mut().insert(HEADER, yes);
    answer
}

/// A terminal is told in its own pane, which then tries again by itself; a page's script is shown
/// nothing of a handshake answered 503. The login dialog's does not try again, and its close says
/// so. Everything else gets the 503.
async fn refuse_meanwhile(request: Request) -> Response {
    // The start can end between the choice of this router and here: then asking again is right.
    let owner =
        skein::apiauth::authorised_so_far(request.method(), request.uri(), request.headers());
    let refused = refusal(owner).unwrap_or_else(|| said("nearly ready", Duration::ZERO, owner));
    let (mut parts, _) = request.into_parts();
    let Ok(socket) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await else {
        return refused.into_response();
    };
    let after = match parts.uri.path().starts_with("/api/login/") {
        true => AFTER_NO_WATCH,
        false => AFTER_RETRY,
    };
    let sentence = format!("{}\r\n", refused.why());
    socket.on_upgrade(move |mut socket| async move {
        refuse(&mut socket, sentence, after).await;
    })
}

/// In front of the machine port's routes: while this server starts, a paired machine is told so and
/// nothing it asks is done.
pub(super) async fn hold(request: Request, next: axum::middleware::Next) -> Response {
    match refusal(false) {
        Some(refused) => marked(refused.into_response()).await,
        None => next.run(request).await,
    }
}

/// What the cockpit's port serves: this module's answers until [`Front::ready`], and from then on
/// the router it is given, on connections already open too.
#[derive(Clone, Default)]
pub(super) struct Front(Arc<OnceLock<Router>>);

impl Front {
    pub(super) fn router(&self) -> Router {
        let front = self.0.clone();
        let meanwhile = router();
        Router::new().fallback(move |request: Request| {
            let mut app = front.get().unwrap_or(&meanwhile).clone();
            async move { tower::Service::call(&mut app, request).await }
        })
    }

    /// The start is over: serve `app`.
    pub(super) fn ready(&self, app: Router) {
        let _ = self.0.set(app);
        *now() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn body(answer: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
        serde_json::from_slice(&bytes.unwrap()).unwrap()
    }

    /// **A step that takes too long says so, and what to run.** What would make it fail: the same
    /// words however long it has been, or no word that the boxes still run.
    #[test]
    fn a_step_that_takes_too_long_says_so() {
        let _env = env_lock();
        let mut pins = env_pins();
        let home = scratch_dir("starting-slow");
        pins.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &home);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let said = |secs, owner| {
            let refused = said("mending the fleet", Duration::from_secs(secs), owner);
            rt.block_on(body(refused.into_response()))
        };
        assert_eq!(
            said(5, true),
            serde_json::json!({
                "error": "skein is starting. It is mending the fleet.", "starting": true,
                "command": start_again().0, "ends": "",
            })
        );
        let slow = said(150, true);
        let why = slow["error"].as_str().unwrap();
        assert!(
            why.contains("for 2 minutes") && why.contains("server.log"),
            "{why}"
        );
        assert_eq!(slow["slow"], true);
        assert!(start_again().0.contains("start-door.sh"));
        // In skein's own VM the command is a restart of the VM, and says what that ends.
        std::fs::create_dir_all(home.join("usr/lib/skein")).unwrap();
        std::fs::write(home.join("usr/lib/skein/skein-cockpit"), "").unwrap();
        pins.set("SKEIN_LXC_PROBE_ROOT", &home);
        let slow = said(150, true);
        assert_eq!(slow["command"], "skein-fleet stop && skein-fleet start");
        let ends = slow["ends"].as_str().unwrap();
        assert!(ends.contains("everything running in your boxes ends"));
        assert_eq!(
            said(150, false),
            serde_json::json!({
                "error": "skein is starting. It is mending the fleet. It has been doing that for 2 \
                          minutes, which is longer than it should take. Your boxes go on running.",
                "starting": true, "slow": true,
            })
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}

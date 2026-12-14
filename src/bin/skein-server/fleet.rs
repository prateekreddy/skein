//! The fleet sandbox: its substrate requests, load, resources and plan, the machine's sandboxes,
//! doorstep and pressure, and create, resize, save and the per-box ceilings.

use super::*;

/// Push the current per-box ceilings onto every running box.
///
/// Separate from resize, and cheap where that is expensive: a cgroup limit is live, so this changes
/// the cap on a running box with no restart, no snapshot and nothing to restore. 200 with the boxes
/// that could not be adjusted — one box missing its cgroup must not stop the rest being corrected.
pub(super) async fn api_fleet_limits() -> Response {
    match skein::fleet::apply_box_limits() {
        Ok(failed) => Json(serde_json::json!({ "failed": failed })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// What boxes have asked the fleet to install.
pub(super) async fn api_substrate() -> Json<Vec<skein::substrate::Request>> {
    // Blocking: it execs into the sandbox to read the queue.
    Json(
        tokio::task::spawn_blocking(skein::substrate::fleet_requests)
            .await
            .unwrap_or_default(),
    )
}

#[derive(serde::Deserialize)]
pub(super) struct DecideReq {
    approve: bool,
    /// Whether an approval is also recorded, so a rebuilt sandbox reinstalls it unprompted.
    /// Defaults to true — the cockpit sends `false` only when its owner unticks it.
    #[serde(default = "yes")]
    remember: bool,
    /// **What the page actually showed.** The decision is made on these, not on a re-read.
    ///
    /// The queue lives in the sandbox and every box can write it, so between the render that
    /// produced the card and the click on it — seconds to minutes — the box that filed the request
    /// can change what it says. Re-reading by id at click time approves whatever it says *then*.
    /// Echoing the rendered fields back means the thing approved is the thing seen.
    #[serde(rename = "box", default)]
    box_name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    packages: Vec<String>,
}

fn yes() -> bool {
    true
}

/// Approve or deny one request.
///
/// The decision is recorded synchronously and the install is *not* awaited: apt on a cold index is
/// minutes, and a cockpit button that hangs for minutes is one its owner clicks again. The request's
/// own state is the progress — `approved` while it runs, then `installed` or `failed` — and the
/// panel polls it like everything else on the board.
pub(super) async fn api_substrate_decide(
    Path(id): Path<String>,
    Json(r): Json<DecideReq>,
) -> Response {
    let decided = {
        let id = id.clone();
        tokio::task::spawn_blocking(move || {
            let rendered = skein::substrate::Request {
                id,
                box_name: r.box_name,
                kind: r.kind,
                packages: r.packages,
                state: "pending".into(),
                ..Default::default()
            };
            skein::substrate::fleet_decide(&rendered, r.approve, r.remember)
        })
        .await
    };
    match decided {
        Ok(Ok(req)) => {
            skein::queue::forget_decisions();
            if r.approve {
                // Detached deliberately: nothing here reads the result, because the request file is
                // where the result goes and that is what the cockpit is already watching.
                // By box as well as id: an id is chosen by the box that filed it, so another box can
                // file the same one, and only the pair names this decision (ISO-7).
                let asker = req.box_name.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = skein::substrate::fleet_install(&asker, &id);
                });
            }
            Json(req).into_response()
        }
        Ok(Err(e)) => {
            // Refused is usually answered already, so the cached queue is stale (SKEIN-1769).
            skein::queue::forget_decisions();
            (StatusCode::BAD_REQUEST, e).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// The fleet's shared Playwright browsers: each entry's size, the boxes that link it, and whether
/// requests are waiting for room (SKEIN-1341).
pub(super) async fn api_browsers() -> Json<skein::fleet::browsers::StoreView> {
    // Blocking: it walks the store and reads the queue in the sandbox.
    Json(
        tokio::task::spawn_blocking(|| {
            skein::fleet::browsers::store_view(&skein::place::fleet_sandbox())
        })
        .await
        .unwrap_or_default(),
    )
}

/// Per-box CPU, memory and process count.
///
/// Its own endpoint rather than a field on `/api/fleet/resources`, because the two are asked for at
/// different moments and cost different amounts: the gauge strip polls every 30 seconds and must
/// stay cheap, while this measures a rate over half a second and is only wanted when something looks
/// wrong. Folding it in would have put that half-second into every poll.
pub(super) async fn api_fleet_load() -> Json<Vec<skein::fleet::BoxLoad>> {
    Json(
        tokio::task::spawn_blocking(skein::fleet::box_loads)
            .await
            .unwrap_or_default(),
    )
}

/// Every heavy job waiting or running in the fleet, and the cores, for the cockpit's jobs list
/// (SKEIN-1422): what the queue's last tick wrote, with `running: false` when that tick is old.
pub(super) async fn api_fleet_jobs() -> Response {
    static READING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let read = || skein::jobs::read_fleet_view(chrono::Utc::now());
    Json(fleet_jobs_body(read, &READING, &skein::jobs::pulse::PULSE, JOBS_READ_WITHIN).await)
        .into_response()
}

/// How long `/api/fleet/jobs` waits for the jobs list to be read before it answers without it.
const JOBS_READ_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);

/// The jobs list, with what the sandbox's pulse says (SKEIN-1613), and **never held up by a
/// sandbox that does not answer**. The list is a file the queue's look writes, on the disk the
/// boxes share; a stalled disk makes that read hang, and the page asks every 5 s. So the read is
/// given `within`, and past it the answer is an empty list with `running: false` and
/// `answered: false`, beside the pulse, which is in memory. While one read is still out
/// (`reading`), no other is started: a stall that lasts an hour must not pile up a blocked thread
/// per ask.
async fn fleet_jobs_body<F>(
    read: F,
    reading: &'static std::sync::atomic::AtomicBool,
    pulse: &skein::jobs::pulse::Pulse,
    within: std::time::Duration,
) -> serde_json::Value
where
    F: FnOnce() -> (skein::jobs::FleetView, bool) + Send + 'static,
{
    use std::sync::atomic::Ordering;
    let got = match reading.swap(true, Ordering::AcqRel) {
        true => None,
        false => {
            let job = tokio::task::spawn_blocking(move || {
                let got = read();
                reading.store(false, Ordering::Release);
                got
            });
            tokio::time::timeout(within, job)
                .await
                .ok()
                .and_then(|r| r.ok())
        }
    };
    let answered = got.is_some();
    let (view, fresh) = got.unwrap_or_default();
    let mut body = serde_json::to_value(view).unwrap_or_default();
    if let Some(map) = body.as_object_mut() {
        map.insert("running".into(), (fresh && answered).into());
        map.insert("answered".into(), answered.into());
        map.insert(
            "sandbox".into(),
            serde_json::to_value(pulse.seen(skein::jobs::pulse::Clocks::now())).unwrap_or_default(),
        );
    }
    body
}

/// Stop one job, waiting or running, as the owner (SKEIN-1422). The token gate is what makes this
/// the owner's: a box reaching this port has no token. Answers once the queue has stopped it, or
/// with `stopped: false` when the queue has not looked within a few ticks.
pub(super) async fn api_fleet_job_stop(Path((name, id)): Path<(String, String)>) -> Response {
    match tokio::task::spawn_blocking(move || skein::jobs::stop_from_cockpit(&name, &id)).await {
        Ok(Ok(stopped)) => Json(serde_json::json!({ "stopped": stopped })).into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// This machine's name, fleet, architecture and two switches (`skein::machine::status`).
pub(super) async fn api_machine_status() -> Json<skein::machine::Status> {
    Json(
        tokio::task::spawn_blocking(skein::machine::status)
            .await
            .unwrap_or_else(|_| skein::machine::status()),
    )
}

/// How hard the front door is being leaned on — `signal::Signal::MachineDoorstep`.
///
/// `knock` makes a flood **harmless** (§9.4) and that is exactly what makes it **invisible**: the
/// cockpit keeps answering, and the only trace is a counter inside this process. A steady eviction
/// rate means one of two opposite things — something is flooding the port, or the room is too small
/// for how the cockpit is really used and honest handshakes are being displaced — and neither can be
/// told from "the board felt slow once".
///
/// Not a log line per eviction, which was the obvious alternative and is the same denial by another
/// route: a flood would become a log flood. A number that is read when somebody asks costs nothing
/// however hard the door is pushed.
///
/// Behind the token like everything else, so the flooder cannot watch its own progress.
///
/// The machine port has a doorstep of its own (SKEIN-1780), so its numbers are served beside the
/// cockpit's under `machine_port`, the same three (SKEIN-1793): a flood from another machine is as
/// invisible as one at the cockpit unless they are. Zero on a machine whose port is off.
pub(super) async fn api_machine_doorstep() -> Json<serde_json::Value> {
    let door = skein::knock::doorstep();
    let machine = super::pairing::machine_doorstep();
    Json(serde_json::json!({
        "room": skein::knock::ROOM,
        "knocking": door.knocking(),
        "turned_away": door.turned_away(),
        "grace_secs": skein::knock::grace().as_secs(),
        "machine_port": {
            "room": super::pairing::MACHINE_ROOM,
            "knocking": machine.knocking(),
            "turned_away": machine.turned_away(),
        },
    }))
}

/// How hard the fleet is being squeezed — `signal::Signal::MachinePressure`.
///
/// The counters are files under `/sys/fs/cgroup` and `/proc` in the sandbox this process runs in,
/// so this is a handful of reads and no subprocess. Asked when somebody wants it, never on a tick.
/// It used to be an HTTP call to the in-sandbox agent, which could fail to answer; it cannot now
/// (SKEIN-521), so the 503 arm that meant "no agent" is gone with it.
///
/// A rate rather than a total, because everything the kernel keeps here is monotonic since boot: a
/// raw `98305` says the same enormous thing for ever and never says whether it is happening now.
pub(super) async fn api_machine_pressure() -> Response {
    match tokio::task::spawn_blocking(skein::fleet::pressure).await {
        Ok(p) => Json(p).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// What the fleet's VM is using right now: memory, disk, and the cores in use (SKEIN-1588).
///
/// `spawn_blocking` for the same reason `api_events` uses it — behind this is an `sbx exec`, and
/// running one on an async worker stalls every terminal websocket that worker is pumping.
///
/// 204 rather than an error when there is no fleet: a board with each box in its own sandbox has no
/// single machine to gauge, and that is a normal configuration rather than something to warn about.
pub(super) async fn api_fleet_resources() -> Response {
    match tokio::task::spawn_blocking(skein::fleet::fleet_resources).await {
        Ok(Some(r)) => Json(r).into_response(),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

/// What the fleet sandbox takes, and from what.
///
/// The fleet sandbox is the largest thing skein builds on someone's machine, it is sized by
/// `fleet_memory` and its neighbours, and it cannot be changed afterwards without a rebuild: sbx
/// fixes memory, CPUs and disk at creation. So the numbers are worth showing beside what the machine
/// has, even where nothing on this page can set them.
///
/// So this is what the fleet pane has to say about the sandbox in one call: what the host has, what
/// skein would take of it, why sbx could not be asked, and the lines to run on the host in place of
/// a rebuild.
///
/// **It no longer says whether the sandbox is there, and there is no longer a question to ask**
/// (SKEIN-627). `exists` was a tri-state here, and the create-fleet dialog was its only reader:
/// `exists === false` was the one state that meant "there is none", and it opened the dialog. From
/// inside the sandbox `fleet::fleet_exists` answers `Some(true)` for the fleet this process is
/// standing in and `None` for every other name — `Some(false)` cannot arise — so the field carried
/// one value, nothing branched on it, and the dialog it existed for is deleted.
pub(super) async fn api_fleet_plan() -> Json<serde_json::Value> {
    let (host, sandbox, refusal) = tokio::task::spawn_blocking(|| {
        let sandbox = skein::place::fleet_sandbox();
        // What the rebuild route would refuse with, verbatim — null on a host, where it refuses
        // nothing. It is here because the page HIDES that button in-fleet, and a hidden control
        // with no replacement is a dead end: this is the `sbx` lines to run on the host instead.
        // Rendering the refusal itself rather than the page composing its own means what somebody
        // is told here and what pressing would have said cannot drift.
        let refusal = skein::fleet::fleet_lifecycle_refusal("rebuild", true);
        (skein::fleet::host_capacity(), sandbox, refusal)
    })
    .await
    .unwrap_or_else(|_| (skein::fleet::host_capacity(), String::new(), None));
    let proposed = skein::fleet::proposed_fleet_size(&host);
    Json(serde_json::json!({
        "sandbox": sandbox,
        "why": skein::sbx::fleet_failure(),
        "lifecycle_refusal": refusal,
        "host": host,
        "proposed": proposed,
    }))
}

/// Create a fleet sandbox, at the size in the request.
///
/// **No cockpit surface calls this any more, and it is kept deliberately** (SKEIN-627). The
/// create-fleet dialog was its only caller, and the dialog is deleted because the state that opened
/// it — `exists === false` — cannot arise for a skein running inside its own fleet. What is deleted
/// with it is creating *this* fleet, which was always the impossible one. Creating a
/// **differently-named** sandbox is still a coherent act, the warden is still on the host with the
/// capability, and `fleet::request_fleet_create` still carries the attempt lease it needs — so the
/// route stays rather than being rebuilt the day something wants to reach it.
///
/// The numbers are saved before the create, not after: `create_argv` and `create_env` read the
/// config, so a size that was only passed here would be ignored by the very command it is for. It
/// also means the sandbox and the settings agree afterwards, which is what a later resize starts
/// from.
///
/// **In-fleet this asks the warden rather than refusing** (SKEIN-576). It used to refuse before the
/// config write, on the reasoning that fleet lifecycle lives on the host — but §7.5's argument is
/// about where the *doer* runs, and it never said who may ask. §2.3 already has `http` reaching
/// "GitHub, and the warden", and the warden is on the host with the capability. So this is the
/// explicit act a person initiates, and `fleet::request_fleet_create` is what puts it.
///
/// What is NOT restored is a fallback: with no warden reachable this refuses and prints the line,
/// exactly as `docs/delivery.md:143` requires. Nothing here runs `sbx`, in either deployment.
pub(super) async fn api_fleet_create(Json(r): Json<FleetSizeReq>) -> Response {
    let out = tokio::task::spawn_blocking(move || {
        let sandbox = skein::config::update_config(|config| {
            for (field, value) in [
                (&mut config.fleet_memory, &r.memory),
                (&mut config.fleet_cpus, &r.cpus),
                (&mut config.fleet_disk, &r.disk),
            ] {
                // Empty means "leave what is configured", so a client sending only what it changed
                // does not clear the rest.
                if !value.trim().is_empty() {
                    *field = value.trim().to_string();
                }
            }
            Ok(config.fleet_sandbox.trim().to_string())
        })?;
        if sandbox.is_empty() {
            return Err("no fleet sandbox is named (fleet_sandbox is empty)".to_string());
        }
        // **The SERVING mount set, which is what `create_line` hands the same act** (SKEIN-678).
        // The two differ by one entry — the volume root — and it is the entry the install cannot
        // start without: `bootstrap.sh` finds the volume by scanning mountinfo for a mount point
        // ending in `/.skein`, and refuses rather than guessing when it finds none. `fleet_mounts`
        // contributes only the two directories *beneath* the volume, so a fleet created from here
        // came up with nothing for that scan to find and stopped at the refusal. sbx fixes mounts
        // at create and no verb adds one afterwards, so the sandbox had to be destroyed and remade.
        skein::fleet::request_fleet_create(&sandbox, &skein::fleet::fleet_serve_mounts())
            .map(|said| (sandbox, said))
    })
    .await;
    match out {
        Ok(Ok((sandbox, said))) => {
            Json(serde_json::json!({ "sandbox": sandbox, "said": said })).into_response()
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Changing the fleet sandbox's memory, CPUs or disk: **refused, always, with the lines to run on
/// the host.**
///
/// sbx fixes all three at creation, so a resize is a destroy followed by a create, and this process
/// is inside the sandbox the destroy takes. The destroy is the half that cannot be undone, and
/// in-fleet it is the half that would succeed (SKEIN-467). So this answers with
/// [`skein::fleet::fleet_lifecycle_refusal`], the same refusal `skein resize` gives.
///
/// It used to go on, past that refusal, to `fleet::resize_fleet`, which copied every box out and
/// asked the warden for the destroy. The refusal has always answered first since SKEIN-576, so
/// that body was never reached, and it was deleted (SKEIN-1811). The route stays for the reason
/// `cockpit_routes` gives: a post can still arrive, and what should meet it is this refusal, not a
/// 404.
///
/// **No body is read.** What was asked for changes nothing here, so a page's JSON, a script's or
/// none at all get the same refusal. They do not get a 415 or a 422 about the shape of a request
/// this was never going to act on.
pub(super) async fn api_fleet_resize() -> Response {
    let why = skein::fleet::fleet_lifecycle_refusal("rebuild", true).unwrap_or_else(|| {
        "skein is running inside the fleet sandbox, so it cannot rebuild it from here, and no \
         `sbx create` line could be worked out to give you instead. `skein doctor` prints what it \
         can work out about this installation."
            .to_string()
    });
    (StatusCode::CONFLICT, why).into_response()
}

#[derive(serde::Deserialize)]
pub(super) struct FleetSizeReq {
    #[serde(default)]
    memory: String,
    #[serde(default)]
    cpus: String,
    /// Root filesystem size. Empty keeps the configured one — see [`skein::config::Config::fleet_disk`].
    #[serde(default)]
    disk: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use skein::jobs::pulse::{Clocks, Pulse};
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    type Held = std::sync::Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>;
    type Count = std::sync::Arc<std::sync::atomic::AtomicUsize>;

    /// A read of the jobs list that does not answer until `wait`'s sender is dropped.
    fn ask(
        reads: Count,
        wait: Held,
    ) -> impl FnOnce() -> (skein::jobs::FleetView, bool) + Send + 'static {
        move || {
            reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = wait.lock().unwrap().recv();
            (skein::jobs::FleetView::default(), true)
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// **`/api/fleet/jobs` answers in bounds when the sandbox does not**, and does not start a
    /// second read while the first is still out (SKEIN-1613).
    ///
    /// What would make it fail: the read awaited without a bound (the request hangs as long as the
    /// fake does), a second read started per ask, or the unanswered body still claiming the queue
    /// runs.
    #[test]
    fn the_jobs_list_answers_in_bounds_when_its_read_never_does() {
        static READING: AtomicBool = AtomicBool::new(false);
        let rt = runtime();
        let pulse = Pulse::new(
            Duration::from_secs(2),
            Duration::from_secs(10),
            Duration::from_secs(30),
        );
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // A read that does not answer until the test ends: its sender is dropped last.
        let (hold, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
        let began = Instant::now();
        let first = rt.block_on(fleet_jobs_body(
            ask(reads.clone(), wait.clone()),
            &READING,
            &pulse,
            Duration::from_millis(200),
        ));
        let second = rt.block_on(fleet_jobs_body(
            ask(reads.clone(), wait.clone()),
            &READING,
            &pulse,
            Duration::from_millis(200),
        ));
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "two asks took {:?}",
            began.elapsed()
        );
        for body in [&first, &second] {
            assert_eq!(body["answered"], false, "{body}");
            assert_eq!(body["running"], false, "{body}");
            assert!(body["sandbox"].is_object(), "{body}");
        }
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a second read was started while the first was still out"
        );
        drop(hold);
        rt.shutdown_timeout(Duration::from_secs(5));
    }

    /// What the queue's pulse has seen rides on the jobs list, and a read that answers is the list.
    ///
    /// What would make it fail: `sandbox` left off the body, or read from somewhere that can lag
    /// what the pulse knows.
    #[test]
    fn the_jobs_list_carries_what_the_pulse_saw() {
        static READING: AtomicBool = AtomicBool::new(false);
        let rt = runtime();
        let pulse = Pulse::new(
            Duration::from_secs(2),
            Duration::from_secs(10),
            Duration::from_millis(50),
        );
        let now = Clocks::now();
        pulse.began(Clocks {
            mono: now.mono,
            wall: now.wall - chrono::Duration::seconds(1),
        });
        std::thread::sleep(Duration::from_millis(120));
        let view = skein::jobs::FleetView {
            cores: 8,
            ..Default::default()
        };
        let body = rt.block_on(fleet_jobs_body(
            move || (view, true),
            &READING,
            &pulse,
            Duration::from_secs(2),
        ));
        assert_eq!(body["answered"], true, "{body}");
        assert_eq!(body["running"], true, "{body}");
        assert_eq!(body["cores"], 8, "{body}");
        assert!(
            body["sandbox"]["stalled_secs"].is_u64(),
            "the look now out is past its bound, and the body does not say so: {body}"
        );
    }

    /// **The rebuild route refuses, with the host lines, and asks the warden nothing** (SKEIN-1811).
    ///
    /// Driven for real, which this test could not do while the route went on to
    /// `fleet::resize_fleet`: on the day the gate broke that call copied every box out and asked
    /// the warden to destroy the sandbox. That body is deleted, so what is left can be called.
    /// The warden is pinned at a listener this test holds, so a destroy the route asked for is a
    /// connection that arrived.
    ///
    /// What would make it fail: any answer but 409 (an `OK` reads to a page as a resize under way);
    /// a body without the destroy and create lines, which leaves a person nothing to run; or a
    /// route that asks the warden for anything.
    #[test]
    fn the_rebuild_route_refuses_with_the_host_lines_and_asks_the_warden_nothing() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("1811");
        let warden = std::net::TcpListener::bind("127.0.0.1:0").expect("a stand-in warden");
        warden.set_nonblocking(true).unwrap();
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", home.join("skein"))
            .set("SKEIN_FLEET_ROOT", home.join("boxes"))
            .set(
                "SKEIN_WARDEN",
                format!("127.0.0.1:{}", warden.local_addr().unwrap().port()),
            );
        let (status, said) = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a tokio runtime for this test's body")
            .block_on(async {
                let response = api_fleet_resize().await;
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                    .await
                    .unwrap();
                (status, String::from_utf8_lossy(&body).to_string())
            });
        assert_eq!(status, StatusCode::CONFLICT, "{said}");
        assert!(
            said.contains("cannot rebuild it from here"),
            "the refusal does not say what was refused: {said}"
        );
        assert!(
            said.contains("'rm' '-f'") && said.contains("create it on the host with"),
            "the refusal does not carry the destroy and create lines a person runs: {said}"
        );
        assert!(
            matches!(warden.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "the rebuild route asked the warden for something, and the only act it has ever had to \
             ask for is the destroy"
        );
        drop(env);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **The create route reaches a create only through the act that asks the warden** (SKEIN-576).
    ///
    /// `api_fleet_create` no longer refuses in-fleet, because §7.5 is about where the *doer* runs
    /// and never about who may ask. What replaces the refusal is narrower and stronger: the route
    /// may reach a create **only** through `fleet::request_fleet_create`, which asks the warden and,
    /// with no warden, refuses and prints. So what is asserted here is that it calls that and does
    /// not call `ensure_fleet` — the caller it used to have, which would create as a side effect of
    /// making sure a fleet was ready.
    ///
    /// Read out of the source rather than by calling the handler, because `api_fleet_create` writes
    /// the settings and asks a warden for a create. Same technique as `cockpit_routes` below, which
    /// reads the router out of this file for its own reason.
    #[test]
    fn the_create_route_reaches_its_work_only_through_the_act_that_asks_the_warden() {
        // Production code only. This test names the handler in its own body, and a scan that
        // read itself would find the call in its own assertion.
        let production: String = server_production()
            .lines()
            .take_while(|l| !l.starts_with("#[cfg(test)]"))
            .collect::<Vec<_>>()
            .join("\n");
        let handler = |name: &str| -> &str {
            production
                .split(name)
                .nth(1)
                .unwrap_or_else(|| panic!("{name} is gone"))
        };

        // The create half: one way in, and it is the one that asks the warden.
        let create = handler("async fn api_fleet_create");
        assert!(
            create.contains("skein::fleet::request_fleet_create("),
            "api_fleet_create reaches a create by some path other than the explicit act, which is \
             the only path that refuses when no warden answers"
        );
        assert!(
            !create.contains("skein::fleet::ensure_fleet("),
            "api_fleet_create is back to creating through `ensure_fleet`, which creates as a side \
             effect of making a fleet ready and has no warden-less refusal of its own"
        );
    }
}

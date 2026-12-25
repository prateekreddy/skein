//! The fleet sandbox: its substrate requests, load, resources and plan, the machine's sandboxes,
//! doorstep, and resize, save and the per-box ceilings.

use super::*;

/// Push the current per-box ceilings onto every running box.
///
/// Separate from resize, and cheap where that is expensive: a cgroup limit is live, so this changes
/// the cap on a running box with no restart, no snapshot and nothing to restore. 200 with the boxes
/// that could not be adjusted — one box missing its cgroup must not stop the rest being corrected.
pub(super) async fn api_fleet_limits() -> Response {
    // Blocking: a command in the sandbox for each box, up to 30 s each.
    match blocking(skein::fleet::apply_box_limits).await {
        Ok(Ok(failed)) => Json(serde_json::json!({ "failed": failed })).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(died) => died.into_response(),
    }
}

/// What boxes have asked the fleet to install.
pub(super) async fn api_substrate() -> Result<Json<Vec<skein::substrate::Request>>, Died> {
    // Blocking: it execs into the sandbox to read the queue.
    blocking(skein::substrate::fleet_requests).await.map(Json)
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

/// Approve or deny one card: the request it was drawn from, and every other box's request for the
/// same packages that still waits (`substrate::merged_cards`).
///
/// The decision is recorded synchronously and the install is *not* awaited: apt on a cold index is
/// minutes, and a cockpit button that hangs for minutes is one its owner clicks again. The request's
/// own state is the progress — `approved` while it runs, then `installed` or `failed` — and the
/// panel polls it like everything else on the board.
pub(super) async fn decide_package(id: String, r: DecideReq) -> Response {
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
        Ok(Ok(reqs)) => {
            skein::queue::forget_decisions();
            if r.approve {
                // Detached deliberately: nothing here reads the result, because the record is
                // where the result goes and that is what the cockpit is already watching.
                // By box as well as id: an id is chosen by the box that filed it, so another box can
                // file the same one, and only the pair names this decision (ISO-7). One after the
                // other, for every box the card named: two package installs at once would wait on
                // each other's lock, and the second is quick once the first has run.
                let asked: Vec<(String, String)> = reqs
                    .iter()
                    .map(|q| (q.box_name.clone(), q.id.clone()))
                    .collect();
                tokio::task::spawn_blocking(move || {
                    for (asker, id) in asked {
                        let _ = skein::substrate::fleet_install(&asker, &id);
                    }
                });
            }
            let _ = id;
            Json(reqs.into_iter().next()).into_response()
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
pub(super) async fn api_browsers() -> Result<Json<skein::fleet::browsers::StoreView>, Died> {
    // Blocking: it walks the store and reads the queue in the sandbox.
    blocking(|| skein::fleet::browsers::store_view(&skein::place::fleet_sandbox()))
        .await
        .map(Json)
}

/// Per-box CPU, memory and process count.
///
/// Its own endpoint rather than a field on `/api/fleet/resources`, because the two are asked for at
/// different moments and cost different amounts: the gauge strip polls every 30 seconds and must
/// stay cheap, while this measures a rate over half a second and is only wanted when something looks
/// wrong. Folding it in would have put that half-second into every poll.
pub(super) async fn api_fleet_load() -> Result<Json<Vec<skein::fleet::BoxLoad>>, Died> {
    blocking(skein::fleet::box_loads).await.map(Json)
}

/// Every heavy job waiting or running in the fleet, and the cores, for the cockpit's jobs list
/// (SKEIN-1422): what the queue's last tick wrote, with `running: false` when that tick is old.
pub(super) async fn api_fleet_jobs() -> Response {
    static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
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
/// `answered: false`, beside the pulse, which is in memory. One read is out at a time
/// (`reading`): a stall that lasts an hour must not pile up a blocked thread per ask. An ask that
/// finds one out waits for its turn within the same bound, so two tabs asking at once are both
/// told the jobs (SKEIN-2080). The read holds `reading` itself, and a panic in it lets go.
async fn fleet_jobs_body<F>(
    read: F,
    reading: &'static tokio::sync::Mutex<()>,
    pulse: &skein::jobs::pulse::Pulse,
    within: std::time::Duration,
) -> serde_json::Value
where
    F: FnOnce() -> (skein::jobs::FleetView, bool) + Send + 'static,
{
    let asked = async {
        let turn = reading.lock().await;
        let job = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            read()
        });
        job.await.ok()
    };
    let got = tokio::time::timeout(within, asked).await.ok().flatten();
    let answered = got.is_some();
    let (view, fresh) = got.unwrap_or_default();
    let mut body = serde_json::to_value(view).unwrap_or_default();
    if let Some(map) = body.as_object_mut() {
        map.insert("running".into(), (fresh && answered).into());
        map.insert("answered".into(), answered.into());
        // The host command that says whether the machine is running, for when it does not answer.
        map.insert("status".into(), skein::place::Way::here().status.into());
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

/// Move one waiting job ahead of every other waiting job in the fleet, as the owner (SKEIN-1890),
/// gated as the stop is. Answers once the queue has moved it, or with `moved: false` when the
/// queue has not looked within a few ticks.
pub(super) async fn api_fleet_job_front(Path((name, id)): Path<(String, String)>) -> Response {
    match tokio::task::spawn_blocking(move || skein::jobs::front_from_cockpit(&name, &id)).await {
        Ok(Ok(moved)) => Json(serde_json::json!({ "moved": moved })).into_response(),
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
/// `knock` makes a flood **harmless** (docs/decisions/the-cockpit-port-is-never-free.md) and that is exactly what makes it **invisible**: the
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

/// What the fleet's VM is using right now: memory, disk, and the cores in use (SKEIN-1588).
///
/// `spawn_blocking` for the same reason `api_events` uses it — behind this is an `sbx exec`, and
/// running one on an async worker stalls every terminal websocket that worker is pumping.
///
/// 204 rather than an error when there is no reading of the fleet's sandbox to give (none set up
/// yet, or no answer from it): the page shows no gauges then, which is not something to warn about.
pub(super) async fn api_fleet_resources() -> Response {
    match tokio::task::spawn_blocking(skein::fleet::fleet_resources).await {
        Ok(Some(r)) => Json(r).into_response(),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

/// The Claude 5-hour and weekly limits for the windows now running, each from the box status line
/// that saw it highest (`fleet::claude_limits`, SKEIN-1631, SKEIN-1984), or 204 when none has. The event stream carries the same reading (`gauges`); this is
/// what a page that fell behind it asks.
pub(super) async fn api_claude_limits() -> Response {
    match tokio::task::spawn_blocking(skein::fleet::claude_limits).await {
        Ok(Some(limits)) => Json(limits).into_response(),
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
/// **It does not say whether the sandbox is there** (SKEIN-627): this process is standing in it,
/// so the answer is always yes and nothing would branch on it.
pub(super) async fn api_fleet_plan() -> Json<serde_json::Value> {
    let (host, sandbox, refusal) = tokio::task::spawn_blocking(|| {
        let sandbox = skein::place::fleet_sandbox();
        // What the rebuild route would refuse with, verbatim — null only if this blocking task
        // itself failed. It is here because the page HIDES that button in-fleet, and a hidden control
        // with no replacement is a dead end: this is the `sbx` lines to run on the host instead.
        // Rendering the refusal itself rather than the page composing its own means what somebody
        // is told here and what pressing would have said cannot drift.
        let refusal = Some(skein::fleet::fleet_lifecycle_refusal("rebuild", true));
        (skein::fleet::host_capacity(), sandbox, refusal)
    })
    .await
    .unwrap_or_else(|_| (skein::fleet::host_capacity(), String::new(), None));
    let proposed = skein::fleet::proposed_fleet_size(&host);
    Json(serde_json::json!({
        "sandbox": sandbox,
        "lifecycle_refusal": refusal,
        // The page's words about the size, which differ by what the host line does.
        "size": skein::place::Way::here().size_page,
        "host": host,
        "proposed": proposed,
    }))
}

/// Changing the fleet sandbox's memory, CPUs or disk: **refused, always, with the lines to run on
/// the host.**
///
/// sbx fixes all three at creation, so a resize is a destroy followed by a create, and this process
/// is inside the sandbox the destroy takes. The destroy is the half that cannot be undone, and
/// in-fleet it is the half that would succeed (SKEIN-467). So this answers with
/// [`skein::fleet::fleet_lifecycle_refusal`], the same refusal `skein resize` gives.
///
/// The route stays, declared in `tools/route-check.py` as one no page asks: a post can still
/// arrive, and what should meet it is this refusal, not a 404.
///
/// **No body is read.** What was asked for changes nothing here, so a page's JSON, a script's or
/// none at all get the same refusal. They do not get a 415 or a 422 about the shape of a request
/// this was never going to act on.
pub(super) async fn api_fleet_resize() -> Response {
    let why = skein::fleet::fleet_lifecycle_refusal("rebuild", true);
    (StatusCode::CONFLICT, why).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use skein::jobs::pulse::{Clocks, Pulse};
    use std::time::{Duration, Instant};
    use tokio::sync::Mutex;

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
        static READING: Mutex<()> = Mutex::const_new(());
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

    /// **Two tabs asking at the same moment are both told the jobs, and a read that panicked is
    /// followed by one that answers** (SKEIN-2080).
    ///
    /// What would make it fail: an ask that finds a read out being answered at once with no jobs,
    /// which the page draws as none running; or a panic leaving the turn taken.
    #[test]
    fn two_asks_at_once_both_get_the_jobs_and_a_panic_holds_up_none() {
        static READING: Mutex<()> = Mutex::const_new(());
        let rt = runtime();
        let pulse = Pulse::new(
            Duration::from_secs(2),
            Duration::from_secs(10),
            Duration::from_secs(30),
        );
        let within = Duration::from_secs(10);
        let cores = |cores| skein::jobs::FleetView {
            cores,
            ..Default::default()
        };
        // The first read is out until the second ask has been made and polled once.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (first, second) = rt.block_on(async {
            let first = fleet_jobs_body(
                move || {
                    let _ = wait.recv();
                    (cores(8), true)
                },
                &READING,
                &pulse,
                within,
            );
            let second = async {
                let ask = fleet_jobs_body(move || (cores(8), true), &READING, &pulse, within);
                tokio::pin!(ask);
                let early = tokio::time::timeout(Duration::from_millis(50), &mut ask).await;
                drop(go);
                match early {
                    Ok(body) => body,
                    Err(_) => ask.await,
                }
            };
            tokio::join!(first, second)
        });
        for body in [&first, &second] {
            assert_eq!(body["answered"], true, "an ask was told no jobs: {body}");
            assert_eq!(body["cores"], 8, "{body}");
        }

        let died = rt.block_on(fleet_jobs_body(
            || panic!("the read this test breaks"),
            &READING,
            &pulse,
            within,
        ));
        assert_eq!(died["answered"], false, "{died}");
        let next = rt.block_on(fleet_jobs_body(
            move || (cores(4), true),
            &READING,
            &pulse,
            Duration::from_secs(2),
        ));
        assert_eq!(next["cores"], 4, "nothing was read after a panic: {next}");
    }

    /// What the queue's pulse has seen rides on the jobs list, and a read that answers is the list.
    ///
    /// What would make it fail: `sandbox` left off the body, or read from somewhere that can lag
    /// what the pulse knows.
    #[test]
    fn the_jobs_list_carries_what_the_pulse_saw() {
        static READING: Mutex<()> = Mutex::const_new(());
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
        assert_eq!(body["status"], skein::place::Way::here().status, "{body}");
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
            // state-paths: the fleet root, beside the skein home at `skein/`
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

    /// **The plan carries the size page's words for how this fleet runs** (SKEIN-2079), and the
    /// jobs answer the command that says whether it is running. What would make it fail: the page
    /// told a VM's or an Incus container's size is fixed until the sandbox is made again.
    #[test]
    fn the_plan_says_how_this_fleets_size_changes() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2079");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", home.join("skein"))
            // state-paths: the fleet root, beside the skein home at `skein/`
            .set("SKEIN_FLEET_ROOT", home.join("boxes"));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a tokio runtime for this test's body");
        for (way, mark, line, status) in [
            ("sbx", None, "'rm' '-f'", "sbx ls"),
            (
                "incus",
                Some("dev/.lxc/x"),
                "incus config set",
                "incus list",
            ),
            (
                "vm",
                Some("usr/lib/skein/skein-cockpit"),
                "skein-fleet resize",
                "skein-fleet status",
            ),
        ] {
            let root = home.join(way);
            std::fs::create_dir_all(&root).unwrap();
            if let Some(mark) = mark {
                let mark = root.join(mark);
                std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
                std::fs::write(mark, "").unwrap();
            }
            env.set("SKEIN_LXC_PROBE_ROOT", &root);
            let axum::Json(plan) = rt.block_on(api_fleet_plan());
            let refusal = plan["lifecycle_refusal"].as_str().unwrap();
            assert!(refusal.contains(line), "{way}: {refusal}");
            let why = plan["size"]["host_why"].as_str().unwrap();
            assert_eq!(why.contains("fixed"), way == "sbx", "{way}: {why}");
            assert_eq!(skein::place::Way::here().status, status);
        }
        drop(env);
        let _ = std::fs::remove_dir_all(&home);
    }
}

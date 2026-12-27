//! The machine port, open while the switch is on (SKEIN-2087, `skein::machine::letin`): the
//! switch's two routes, and [`settle`], which makes the port what the switch says. Closing it drops
//! the listener and every connection it carried at once.

use super::pairing::{look_soon, serve_machine_port, served, unix_now, IDLE};
use super::*;
use skein::machine::letin::{self, Listening, Place, State as LetIn};
use std::net::SocketAddr;
use tokio::sync::watch;

struct Port {
    stop: watch::Sender<bool>,
    ended: tokio::task::JoinHandle<()>,
}

/// The port this process holds. Held locked while it is opened or closed, so two turns of the
/// switch come one after the other.
fn port() -> &'static tokio::sync::Mutex<Option<Port>> {
    static PORT: std::sync::OnceLock<tokio::sync::Mutex<Option<Port>>> = std::sync::OnceLock::new();
    PORT.get_or_init(Default::default)
}

fn said() -> std::sync::MutexGuard<'static, Listening> {
    static SAID: std::sync::Mutex<Listening> = std::sync::Mutex::new(Listening {
        at: None,
        problem: None,
    });
    SAID.lock().unwrap_or_else(|e| e.into_inner())
}

/// The switch and the port now.
pub(super) fn now(home: &std::path::Path) -> LetIn {
    let listening = said().clone();
    letin::state(home, &listening)
}

/// Where the port is bound: [`letin::PORT`] on every address, since the way in is through whatever
/// is around the fleet. `$SKEIN_MACHINE_ADDR` names another place to a test; it opens nothing.
fn bind_at() -> String {
    std::env::var("SKEIN_MACHINE_ADDR")
        .ok()
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| format!("0.0.0.0:{}", letin::PORT))
}

async fn open(home: &std::path::Path) -> Result<(Port, SocketAddr), String> {
    let at = home.to_path_buf();
    let (ours, config) = tokio::task::spawn_blocking(move || {
        let id = skein::machine::pair::identity(&at)?;
        let config = skein::machine::tls::server_config(&id)?;
        Ok::<_, String>((id.fingerprint, config))
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|made| made)
    .map_err(|e| format!("This machine could not make its certificate: {e}."))?;
    let addr = bind_at();
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("skein could not take {addr} inside the fleet's machine: {e}."))?;
    let bound = listener.local_addr().map_err(|e| e.to_string())?;
    let (stop, stopped) = watch::channel(false);
    let ended = tokio::spawn(serve_machine_port(
        listener,
        config,
        ours,
        stopped,
        served(),
        IDLE,
    ));
    Ok((Port { stop, ended }, bound))
}

/// Make the port what the switch says. Safe to call at any time: a port that would not open is
/// tried again (each look at the paired machines calls this).
pub(super) async fn settle(home: &std::path::Path) {
    let mut held = port().lock().await;
    let on = letin::is_on(home);
    let vm = Place::here() == Place::Vm;
    if !on {
        // First the computer's side, then this one.
        if let Err(e) = letin::withdraw_ask(home) {
            eprintln!("skein-server: the VM's launcher may keep the machine port open: {e}");
        }
        skein::machine::pair::not_answering(home);
        *said() = Listening::default();
        if let Some(port) = held.take() {
            let _ = port.stop.send(true);
            let _ = port.ended.await;
            println!("skein-server: the machine port is closed");
        }
        return;
    }
    if held.is_none() {
        // An earlier run's request is not this one's: nothing is passed in until this process
        // holds the port.
        let _ = letin::withdraw_ask(home);
        match open(home).await {
            Ok((port, bound)) => {
                *held = Some(port);
                *said() = Listening {
                    at: Some(bound),
                    problem: None,
                };
                if let Err(e) = skein::machine::pair::now_answering_at(home, &bound) {
                    eprintln!("skein-server: the machine port's number was not recorded: {e}");
                }
                println!("skein-server: answering other machines on {bound}");
            }
            Err(why) => {
                skein::machine::pair::not_answering(home);
                let mut said = said();
                if said.problem.as_deref() != Some(&why) {
                    eprintln!("skein-server: cannot answer other machines: {why}");
                }
                *said = Listening {
                    at: None,
                    problem: Some(why),
                };
                return;
            }
        }
    }
    if vm {
        if let Err(e) = letin::ask_host(home) {
            eprintln!("skein-server: the VM's launcher was not asked for the machine port: {e}");
        }
    }
}

/// How long a turn of the switch waits for the VM's launcher to say what it did. It looks five
/// times a second.
const HOST_ANSWERS_WITHIN: Duration = Duration::from_secs(5);

/// Wait until the launcher has done what the switch says, or says why not. Whether it has.
async fn host_followed(home: &std::path::Path) -> bool {
    if Place::here() != Place::Vm {
        return true;
    }
    let deadline = tokio::time::Instant::now() + HOST_ANSWERS_WITHIN;
    let on = letin::is_on(home);
    loop {
        match letin::host_says(home) {
            // No launcher that knows the request: there is nothing to wait for.
            None => return true,
            Some(h) if h.open == on || (on && h.why.is_some()) => return true,
            Some(_) if tokio::time::Instant::now() >= deadline => return false,
            Some(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// The switch, the port, and where this machine is reached.
pub(super) async fn api_let_in() -> Response {
    let home = skein::config::skein_home();
    match tokio::task::spawn_blocking(move || now(&home)).await {
        Ok(state) => Json(state).into_response(),
        Err(e) => pairing::refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub(super) struct TurnReq {
    on: bool,
}

/// Turn the switch. The answer is the state after it, and, turned off, what stopped (`stops`).
pub(super) async fn api_turn_let_in(Json(req): Json<TurnReq>) -> Response {
    let home = skein::config::skein_home();
    if let Err(why) = letin::set(&home, req.on) {
        return pairing::refused(StatusCode::INTERNAL_SERVER_ERROR, why);
    }
    settle(&home).await;
    let followed = host_followed(&home).await;
    skein::stream::stale("/api/machine/let-in");
    // The machines it can reach hear of it now rather than at the next look.
    look_soon();
    let answered = tokio::task::spawn_blocking(move || {
        let mut answer = serde_json::to_value(now(&home)).unwrap_or_default();
        if !req.on {
            let mut stops = what_stopped(&home);
            if !followed {
                stops.push(format!(
                    "This computer has not said that it closed port {}. Nothing of skein's answers \
                     on it any more.",
                    letin::PORT
                ));
            }
            answer["stops"] = serde_json::json!(stops);
        }
        answer
    })
    .await;
    match answered {
        Ok(answer) => Json(answer).into_response(),
        Err(e) => pairing::refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// What turning the switch off stopped, and what it did not, in sentences.
fn what_stopped(home: &std::path::Path) -> Vec<String> {
    let mut said = vec![
        "The port is closed. No other machine reaches this skein, and none can pair with it."
            .to_string(),
    ];
    let fresh = skein::machine::look::FRESH_FOR.as_secs();
    let peers = skein::machine::pair::peers(home);
    let came: Vec<&str> = peers
        .iter()
        .filter(|p| {
            skein::machine::look::heard(&p.fleet_id)
                .and_then(|h| h.asked_at)
                .is_some_and(|at| unix_now().saturating_sub(at) < fresh)
        })
        .map(|p| p.name.as_str())
        .collect();
    if !came.is_empty() {
        said.push(format!(
            "{} can no longer send jobs or repos here.",
            came.join(" and ")
        ));
    }
    let (view, _) = skein::jobs::read_fleet_view(chrono::Utc::now());
    let mut running: std::collections::BTreeMap<String, usize> = Default::default();
    for job in view.jobs.iter().filter(|j| j.state == "granted") {
        // A count for a sentence: one whose record cannot be read is left out of it.
        if let Ok(Some(v)) = skein::repos::visiting::for_box(&job.box_name) {
            *running.entry(v.from_machine).or_default() += 1;
        }
    }
    let unread = skein::remotejob::UNREAD_STOP.as_secs() / 60;
    for (machine, n) in running {
        said.push(match n {
            1 => format!(
                "A job from {machine} is still running here. {machine} loses touch with it, and it \
                 is stopped after {unread} minutes unless you turn this on again before then."
            ),
            n => format!(
                "{n} jobs from {machine} are still running here. {machine} loses touch with them, \
                 and they are stopped after {unread} minutes unless you turn this on again before \
                 then."
            ),
        });
    }
    if peers.iter().any(|p| p.address.is_some()) {
        said.push("Jobs this machine sends to others go on as before.".to_string());
    }
    said
}

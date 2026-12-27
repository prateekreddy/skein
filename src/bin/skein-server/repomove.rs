//! Moving a repo to another machine from the cockpit (`docs/designs/move-a-repo.md`, screen 13,
//! build item 6): what the move carries, the move by file with its progress and its Cancel, the
//! sealed file to download, and its import on the other machine.
//!
//! The move and the import are the `skein` commands themselves, run beside this server: `skein
//! send-repo <id> <file> --seal --passphrase-fd 0` and `skein receive-repo <file> --passphrase-fd 0`,
//! each handed the passphrase on its standard input and never on its command line. A child process,
//! and not the library called here, because sealing catches SIGINT, SIGTERM and SIGHUP to remove
//! its partial file, which in this process would take those signals from the server; and because a
//! child is what Cancel can stop partway.
//!
//! **A move is its record** ([`skein::repos::Move`]), and [`advance`] takes it one step further: a
//! press begins one and [`drive`]s it, and the `moves` reconciler drives each that nothing drives,
//! which is one a skein that stopped had under way (SKEIN-2115). Past the last chunk of a stream it
//! asks the other machine what became of it, and until that is answered the repo starts nowhere.
//!
//! **To a paired machine** (SKEIN-1805, `skein::machine::repo`): the target is asked for room
//! first, then `skein send-repo <id> <bundle> --for-machine <name>` stops and packs the repo as a
//! move by file does, into a hidden plain bundle in the moves folder, and this server streams it
//! through `machine::call`, carries the import's code back as the two codes a file has the person
//! carry, and removes the bundle however the stream ends. The target's three routes are below
//! (`machine_repo_*`), pinned on the machine port.
//!
//! **Cancel stops the command at once** (SKEIN-1806): the command runs in a process group of its
//! own, which is signalled, and killed if it has not ended within [`CANCEL_GRACE`].

use super::*;
use skein::machine::repo as link;
use skein::repos::{move_of, update_move, Move, MoveTo, Stage};
use std::collections::BTreeMap;
use std::os::unix::process::CommandExt;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use skein::util::still_runs;

/// How long Cancel lets the command end by itself before it is killed.
const CANCEL_GRACE: Duration = Duration::from_secs(3);

/// How long until a machine that said it is still starting is asked again.
const STARTING_AGAIN: Duration = Duration::from_secs(1);

/// The `skein` beside this server, the build that matches it, or the one on `$PATH`.
fn skein_program() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("skein")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "skein".into())
}

/// The moves a thread of this server is driving, each with the bytes it has streamed: the one thing
/// of a move that is not on its record, since it is of this process and ends with it.
fn driven() -> std::sync::MutexGuard<'static, BTreeMap<String, Arc<AtomicU64>>> {
    static DRIVEN: Mutex<BTreeMap<String, Arc<AtomicU64>>> = Mutex::new(BTreeMap::new());
    DRIVEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The one driver of a repo's move, for as long as it is held.
struct Driver {
    id: String,
    sent: Arc<AtomicU64>,
}

impl Driver {
    fn of(id: &str) -> Option<Driver> {
        let mut all = driven();
        if all.contains_key(id) {
            return None;
        }
        let sent = Arc::new(AtomicU64::new(0));
        all.insert(id.into(), sent.clone());
        let id = id.to_string();
        Some(Driver { id, sent })
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        driven().remove(&self.id);
    }
}

/// The files a move by file leaves beside its sealed file while it runs: the plain bundle and the
/// sealed copy growing (`volume::send_repo_sealed`, `volume::migrate_seal`), both hidden.
fn beside(file: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Some(name) = file.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return Vec::new();
    };
    let dir = file.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.starts_with(&format!(".{name}.unsealed."))
                        || n.starts_with(&format!(".{name}.partial."))
                })
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

/// What moving repo `id` would carry, with sizes, or why it is not one to move: `volume::move_plan`.
pub(super) async fn api_move_plan(Path(id): Path<String>) -> Response {
    match tokio::task::spawn_blocking(move || skein::volume::move_plan(&id)).await {
        Ok(Ok(plan)) => Json(plan).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct MoveToFileReq {
    #[serde(default)]
    passphrase: String,
    #[serde(default)]
    with_caches: bool,
}

/// **Move repo `id` by file**, given `{"passphrase", "with_caches"}`: stop it, pack it and seal it
/// into a new file in skein's moves folder, as `skein send-repo --seal` does, in a child this
/// answers before. Answers `{"file"}`; `GET …/move-progress` says how it goes.
pub(super) async fn api_move_to_file(
    Path(id): Path<String>,
    Json(req): Json<MoveToFileReq>,
) -> Response {
    if req.passphrase.trim().is_empty() || req.passphrase.contains('\n') {
        return (
            StatusCode::BAD_REQUEST,
            "Type a passphrase: the file holds conversations and .env files, and it is sealed with it.",
        )
            .into_response();
    }
    if !skein::util::valid_name(&id) {
        return (StatusCode::BAD_REQUEST, "not a repo id").into_response();
    }
    let Some(driver) = Driver::of(&id) else {
        return already_moving(&id);
    };
    let id_ = id.clone();
    let refused = tokio::task::spawn_blocking(move || skein::volume::move_refusal(&id_))
        .await
        .unwrap_or_else(|e| Some(e.to_string()));
    if let Some(why) = refused {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let file = skein::volume::moves_dir().join(format!("{id}-{stamp}.sealed"));
    let on = Move {
        to: MoveTo::File(file.display().to_string()),
        with_caches: req.with_caches,
        ..Move::default()
    };
    match begin(driver, on, Some(req.passphrase)).await {
        Ok(()) => Json(serde_json::json!({ "file": file })).into_response(),
        Err(why) => (StatusCode::CONFLICT, why).into_response(),
    }
}

fn already_moving(id: &str) -> Response {
    let why = format!("{id} is already being moved.");
    (StatusCode::CONFLICT, why).into_response()
}

/// Record the move `on` of the repo `driver` holds, and drive it on a thread of its own.
async fn begin(driver: Driver, on: Move, pass: Option<String>) -> Result<(), String> {
    blocking(move || {
        let boxes = skein::volume::repo_boxes(&driver.id)?;
        let running = skein::fleet::may_be_running(boxes);
        skein::repos::begin_move(&driver.id, on, &running)?;
        std::thread::spawn(move || drive(&driver, pass, false));
        Ok(())
    })
    .await
    .unwrap_or_else(|_| Err("The move did not start.".into()))
}

/// Take the move `driver` holds as far as it goes now. `found` is a move nothing drove until now.
/// What cannot be read or written ends the drive with the record as it is, for the next one.
fn drive(driver: &Driver, mut pass: Option<String>, found: bool) {
    let mut found = found;
    loop {
        match advance(driver, &mut pass, found) {
            Ok(true) => found = false,
            Ok(false) => return,
            Err(why) => return eprintln!("skein-server: moving {}: {why}", driver.id),
        }
    }
}

/// **Drive every move that nothing here drives**, one pass of the `moves` reconciler: those under
/// way when the skein that drove them stopped, and those waiting for a machine that did not answer.
/// On the machine a repo was moved to, the boxes still to be started there are.
pub(super) fn drive_moves() -> Result<(), String> {
    static STARTED: AtomicBool = AtomicBool::new(false);
    let first = !STARTED.swap(true, Ordering::SeqCst);
    let moves = skein::volume::moves_dir();
    for repo in skein::repos::read_repos_or_why()? {
        if !repo.to_start.is_empty() {
            // Beside this pass: a start takes as long as it takes, and other moves go on.
            let id = repo.id.clone();
            std::thread::spawn(move || {
                let said = skein::sandbox::start_the_rest_of(&id);
                for line in said.unwrap_or_else(|why| vec![format!("starting {id}'s boxes: {why}")])
                {
                    eprintln!("skein-server: {line}");
                }
            });
        }
        let Some(on) = repo.moving else { continue };
        // A file written elsewhere is a command's run by hand, which is run again by hand.
        let by_hand =
            matches!(&on.to, MoveTo::File(f) if !std::path::Path::new(f).starts_with(&moves));
        let over = matches!(on.stage, Some(Stage::Done | Stage::Failed)) && !on.cancel;
        if by_hand || (over && !first) {
            continue;
        }
        let Some(driver) = Driver::of(&repo.id) else {
            continue;
        };
        // Read again: its driver may have ended since the list was read.
        let Some(on) = move_of(&repo.id)?.filter(|now| now.stage == on.stage) else {
            continue;
        };
        if !on.restarted && on.stage != Some(Stage::Done) && !(on.arrived && on.stage.is_none()) {
            skein::repos::update_repo(&repo.id, |r| {
                if let Some(on) = r.moving.as_mut() {
                    on.restarted = true;
                }
                Ok(())
            })?;
        }
        std::thread::spawn(move || drive(&driver, None, true));
    }
    Ok(())
}

/// **Take a move one step further**, from its record and nothing else, and answer whether there is
/// another step to take now. `found` is a move this server did not bring to where it stands, so
/// what the other machine has of it is asked, not known.
///
/// The order that keeps the repo on one machine: the last chunk goes once the record says it may
/// have; the arrival is recorded before the other machine is told to start; and Cancel is refused
/// once it is, as the arrival is once Cancel is written ([`skein::repos::record_arrival`]).
fn advance(driver: &Driver, pass: &mut Option<String>, found: bool) -> Result<bool, String> {
    let id = driver.id.as_str();
    let Some(on) = move_of(id)? else {
        return Ok(false);
    };
    let to = match &on.to {
        MoveTo::Machine(name) => name.as_str(),
        MoveTo::File(_) => "",
    };
    let set = |stage, said: String| {
        update_move(id, &on.at, |on| (on.stage, on.said) = (Some(stage), said)).map(|()| true)
    };
    let packing = matches!(on.stage, Some(Stage::Stop | Stage::Pack | Stage::Seal));
    if let Some(by) = on.by.as_ref().filter(|by| packing && still_runs(by)) {
        wait_for(by.0, || !still_runs(by), || wanted(id, &on.at));
        return Ok(true);
    }
    if on.cancel {
        let said = match () {
            _ if to.is_empty() => back_and_no_file(id),
            _ if on.whole => runs_here_and_a_copy_may_land(id, to),
            _ => runs_here_again(id, to),
        };
        return skein::repos::call_off(id, &on.at, said).map(|()| false);
    }
    let home = skein::config::skein_home();
    let peer = || {
        let name = if on.peer.is_empty() { to } else { &on.peer };
        skein::machine::call::peer_named(&home, name)
            .ok_or_else(|| format!("{to} is not paired with this machine any more."))
    };
    let copy = link::BecameAsk {
        id: id.into(),
        code: skein::repos::arrival_code(&on.bundle),
    };
    let became = || link::ask_became(&home, &peer()?, &copy);
    let start = || {
        let answer = skein::repos::arrived_code(&on.bundle);
        let ask = link::StartAsk {
            id: id.into(),
            answer,
        };
        link::ask_start(&home, &peer()?, &ask)
    };
    match on.stage {
        // An earlier skein's, which wrote no stage. One that arrived is asked after once, and left
        // as it was whatever is said; one that was packed may be there.
        None if on.arrived => {
            if !to.is_empty() && became().is_ok_and(|b| b.waiting) {
                let _ = start();
            }
            set(Stage::Done, String::new())
        }
        None if on.bundle.is_empty() => {
            let said = match to {
                "" => back_and_no_file(id),
                _ => runs_here_again(id, to),
            };
            skein::repos::call_off(
                id,
                &on.at,
                format!(
                    "skein was updated before {id} was packed, so its move was called off. {said}"
                ),
            )
            .map(|()| false)
        }
        None if to.is_empty() => set(Stage::Done, String::new()),
        None => {
            update_move(id, &on.at, |on| {
                (on.stage, on.whole) = (Some(Stage::Send), true)
            })?;
            advance(driver, pass, found)
        }
        Some(Stage::Stop | Stage::Pack | Stage::Seal) if to.is_empty() && pass.is_none() => {
            let said = format!(
                "skein restarted before {id}'s file was written, and it does not keep the \
                 passphrase, so the move was called off. {}",
                back_and_no_file(id)
            );
            skein::repos::call_off(id, &on.at, said).map(|()| false)
        }
        Some(Stage::Stop | Stage::Pack | Stage::Seal) => pack(id, &on, pass.take()),
        Some(Stage::Send) if found => match became() {
            Err(why) => set(
                Stage::Send,
                format!(
                    "{why}\nskein restarted during this move, so {to} is asked what it has of {id} \
                     before anything else is done, every half minute until it answers. Until then \
                     {id} runs on neither machine. Start {to}, or put the link to it right. Cancel \
                     brings {id} back here, and a copy there stays switched off."
                ),
            )
            .map(|_| false),
            Ok(b) if b.waiting => {
                skein::repos::record_arrival(id, &copy.code, Stage::Start).map(|_| true)
            }
            Ok(b) if b.importing => {
                set(Stage::Send, format!("{to} is still taking {id} in.")).map(|_| false)
            }
            // It has none of it, so it is sent whole again.
            Ok(_) => {
                let kept = std::path::Path::new(&on.outgoing).is_file();
                let stage = if kept { Stage::Send } else { Stage::Stop };
                update_move(id, &on.at, |on| {
                    (on.stage, on.whole) = (Some(stage), false);
                    on.said.clear();
                })
                .map(|()| true)
            }
        },
        Some(Stage::Send) => {
            let sent = match peer() {
                Ok(peer) => send(driver, &on, &home, &peer),
                Err(why) => Err(why),
            };
            let _ = std::fs::remove_file(&on.outgoing);
            let Some(now) = move_of(id)?.filter(|now| now.at == on.at && !now.cancel) else {
                return Ok(true);
            };
            match sent {
                // Recorded here first, then carried back: the order that keeps it running on one
                // machine.
                Ok(landed) => match skein::repos::record_arrival(id, &landed.code, Stage::Start) {
                    Ok(_) => Ok(true),
                    Err(_) if move_of(id)?.is_none_or(|on| on.cancel) => Ok(true),
                    Err(why) => set(
                        Stage::Failed,
                        format!(
                            "{to} imported {id} and ended with the code {}, which this machine did \
                             not accept: {why}",
                            landed.code
                        ),
                    ),
                },
                Err(why) if now.whole => set(
                    Stage::Failed,
                    format!(
                        "{why}\nThe whole copy went to {to}, so {id} stays archived here. If {to} \
                         has it, its import ended with a code: type it on {id}'s page here, under \
                         Move. If it does not, Unarchive on that page calls the move off."
                    ),
                ),
                Err(why) => set(
                    Stage::Failed,
                    format!(
                        "Copying stopped: {why}\nNothing was started on {to}, and it kept nothing \
                         of {id}. {id} stays archived for the move: Cancel brings it back here."
                    ),
                ),
            }
        }
        Some(Stage::Start) => {
            // With what is left to say of its boxes' tracker tokens, revoked as it was recorded.
            let done = |said: String| {
                let left = skein::tracking::left_by_move(id).map(|left| format!("\n{left}"));
                set(Stage::Done, said + &left.unwrap_or_default())
            };
            let there = if found {
                became().map(|b| b.waiting)
            } else {
                Ok(true)
            };
            let started = match there {
                Ok(true) => start(),
                Ok(false) => {
                    return done(format!(
                        "{id} is on {to}, checked and running there. {to} starts the boxes of it \
                         that were running here; how each went is on its page there. The copy here \
                         stays, switched off."
                    ))
                }
                Err(why) => Err(why),
            };
            let answer = skein::repos::arrived_code(&on.bundle);
            match started {
                Ok(Some(started)) => done(started_there(id, to, &started)),
                Ok(None) => {
                    let said = format!(
                        "{id} is on {to} and checked, and recorded here as moved. skein is still \
                         starting on {to}, and is asked to start {id} until it does."
                    );
                    if on.said != said {
                        set(Stage::Start, said)?;
                    }
                    std::thread::sleep(STARTING_AGAIN);
                    Ok(true)
                }
                Err(why) if on.restarted => set(
                    Stage::Start,
                    format!(
                        "{why}\n{id} is on {to} and checked, and recorded here as moved. skein \
                         restarted before {to} said it had started it, and asks it again every \
                         half minute; until then {id} may run on neither machine. Start {to}, or \
                         put the link to it right. Or, on {id}'s page there, type this code to \
                         start it: {answer}"
                    ),
                )
                .map(|_| false),
                Err(why) => done(
                    format!(
                        "{id} is on {to} and checked, and recorded here as moved, but {to} did not \
                         start it: {why}\nOn {id}'s page there, type this code to start it: {answer}"
                    ),
                ),
            }
        }
        Some(Stage::Done | Stage::Failed | Stage::Cancelled) => Ok(false),
    }
}

/// Whether the move of `id` that began `at` still goes on. A list that cannot be read does not
/// call it off.
fn wanted(id: &str, at: &str) -> bool {
    move_of(id).map_or(true, |on| on.is_some_and(|on| on.at == at && !on.cancel))
}

/// Run `skein send-repo` for the move `on`, which writes how far it is to the record, and wait for
/// it to end.
fn pack(id: &str, on: &Move, pass: Option<String>) -> Result<bool, String> {
    let _ = std::fs::remove_file(&on.outgoing);
    let mut command = std::process::Command::new(skein_program());
    command.args(["send-repo", id]);
    match &on.to {
        MoveTo::File(file) => {
            command.args([file, "--seal", "--passphrase-fd", "0"]);
        }
        MoveTo::Machine(name) => {
            let outgoing = skein::volume::outgoing_bundle(id);
            update_move(id, &on.at, |on| {
                on.outgoing = outgoing.display().to_string();
                on.bundle.clear();
            })?;
            command.arg(outgoing).args(["--for-machine", name]);
        }
    }
    if on.with_caches {
        command.arg("--with-caches");
    }
    let spawned = command
        .arg("--now")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let why = match spawned {
        Ok(mut child) => {
            if let (Some(mut stdin), Some(pass)) = (child.stdin.take(), pass) {
                let _ = writeln!(stdin, "{pass}");
            }
            let pid = child.id();
            wait_for(
                pid,
                || !matches!(child.try_wait(), Ok(None)),
                || wanted(id, &on.at),
            );
            "skein send-repo ended before it had packed it.".to_string()
        }
        Err(e) => format!("skein could not be run to move {id}: {e}"),
    };
    // It wrote how it ended, unless it was killed, or another that packs this move still runs.
    skein::repos::update_repo(id, |repo| {
        match repo.moving.as_mut().filter(|now| now.at == on.at) {
            Some(on)
                if matches!(on.stage, Some(Stage::Stop | Stage::Pack | Stage::Seal))
                    && !on.by.as_ref().is_some_and(still_runs) =>
            {
                on.not_packed(id, &why)
            }
            _ => {}
        }
        Ok(())
    })
    .map(|_| true)
}

/// Wait until the command that leads the process group `pid` is `gone`. Once the move is not
/// `wanted` the whole group is asked to end, and killed if it has not within [`CANCEL_GRACE`].
fn wait_for(pid: u32, mut gone: impl FnMut() -> bool, wanted: impl Fn() -> bool) {
    let mut asked: Option<std::time::Instant> = None;
    while !gone() {
        let signal = match asked {
            None if !wanted() => libc::SIGTERM,
            Some(at) if at.elapsed() > CANCEL_GRACE => libc::SIGKILL,
            _ => 0,
        };
        if signal != 0 {
            asked.get_or_insert_with(std::time::Instant::now);
            // SAFETY: kill(2) on the process group of a command started as its leader
            // (`process_group(0)`), which `gone` has just said still runs.
            unsafe { libc::kill(-(pid as libc::pid_t), signal) };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Stream the bundle of `on` to `peer`, and wait for its import there.
fn send(
    driver: &Driver,
    on: &Move,
    home: &std::path::Path,
    peer: &skein::machine::pair::Peer,
) -> Result<link::Landed, String> {
    driver.sent.store(0, Ordering::Relaxed);
    let (id, at) = (driver.id.clone(), on.at.clone());
    let sending = link::Sending {
        sent: driver.sent.clone(),
        goes_on: Box::new(move |last| match last {
            true => update_move(&id, &at, |on| on.whole = true).is_ok(),
            false => wanted(&id, &at),
        }),
    };
    link::send_bundle(home, peer, std::path::Path::new(&on.outgoing), &sending)
}

fn started_there(id: &str, to: &str, started: &link::Started) -> String {
    let boxes = match started.started.len() {
        0 => "None of its boxes was running here, so none was started there.".to_string(),
        _ => format!("Started there: {}.", started.started.join(", ")),
    };
    let warned: String = started.warnings.iter().map(|w| format!("\n{w}")).collect();
    format!(
        "{id} is on {to}, checked and running there. {boxes} The copy here stays, switched \
         off.{warned}"
    )
}

/// The command's words without the colour it gives a terminal.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// How repo `id`'s move goes: `{stage, file, to, said, bytes, written, left}`,
/// `left` what of the work was not packed ([`Move::left`]) and `written` the bytes of the
/// file being written now, or of the bundle sent so far once a move to a machine is sending. A move
/// to a machine whose whole stream has gone reads `check` while the machine imports it, and one
/// called off is read until the next begins. `null` when there is none.
pub(super) async fn api_move_progress(Path(id): Path<String>) -> Response {
    let repo = match blocking(skein::repos::read_repos_or_why).await {
        Ok(Ok(repos)) => repos.into_iter().find(|r| r.id == id),
        Ok(Err(why)) => return (StatusCode::INTERNAL_SERVER_ERROR, why).into_response(),
        Err(died) => return died.into_response(),
    };
    let on = match repo {
        Some(repo) => repo.moving.or(repo.move_ended.map(|ended| Move {
            to: ended.to,
            said: ended.said,
            stage: Some(Stage::Cancelled),
            ..Move::default()
        })),
        None => None,
    };
    let Some(on) = on else {
        return Json(serde_json::Value::Null).into_response();
    };
    let size = |p: &std::path::Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let bytes = size(std::path::Path::new(&on.outgoing));
    let (file, to) = match &on.to {
        MoveTo::File(file) => (file.as_str(), ""),
        MoveTo::Machine(name) => ("", name.as_str()),
    };
    let written = match on.stage {
        Some(Stage::Send) => driven()
            .get(&id)
            .map_or(0, |sent| sent.load(Ordering::Relaxed)),
        _ if file.is_empty() => bytes,
        _ => {
            let file = std::path::PathBuf::from(file);
            let all = beside(&file).into_iter().chain([file]);
            all.map(|p| size(&p)).max().unwrap_or(0)
        }
    };
    let stage = match on.stage {
        Some(Stage::Send) if on.whole => serde_json::json!("check"),
        stage => serde_json::json!(stage.unwrap_or(Stage::Stop)),
    };
    Json(serde_json::json!({
        "stage": stage,
        "file": file,
        "to": to,
        "said": on.said,
        "bytes": bytes,
        "bytes_size": skein::repos::sized(bytes),
        "written": written,
        "written_size": skein::repos::sized(written),
        "left": on.left.unwrap_or_default(),
    }))
    .into_response()
}

/// **Cancel a move before the other side has answered**: by file, until the file is written; to a
/// machine, until its answer that the copy is there and checked is recorded. It is written on the
/// record, and whoever drives the move stops the command, cuts the stream short or ends the wait,
/// and calls it off ([`advance`]); with no driver that is done here. The machine discards what it
/// had of a stream cut short; a whole copy it may import, and that one never starts, since only the
/// answer from here starts it. Refused after that: from then on the repo's page offers Unarchive,
/// which says what calling a move off means.
pub(super) async fn api_move_cancel(Path(id): Path<String>) -> Response {
    let done = blocking(move || {
        let mut refused = None;
        let wrote = skein::repos::update_repos(|repos| {
            let on = repos.iter_mut().find(|r| r.id == id);
            let why = match on.and_then(|r| r.moving.as_mut()) {
                None => (
                    StatusCode::NOT_FOUND,
                    format!("{id} is not being moved here."),
                ),
                Some(on) => {
                    let ended = |how| format!("The move of {id} has already ended ({how}).");
                    let why = match on.stage {
                        Some(Stage::Start) => format!(
                            "{} has checked its copy of {id} and starts it, so the move goes on: it \
                             is no longer called off from here.",
                            skein::repos::move_to_text(&on.to)
                        ),
                        Some(Stage::Done) => ended("done"),
                        Some(Stage::Failed) if on.whole => ended("failed"),
                        _ if on.arrived => ended("done"),
                        _ => {
                            on.cancel = true;
                            return Ok(());
                        }
                    };
                    (StatusCode::CONFLICT, why)
                }
            };
            refused = Some(why);
            Err(String::new())
        });
        if let Err(why) = wrote {
            return Err(refused.unwrap_or((StatusCode::INTERNAL_SERVER_ERROR, why)));
        }
        if let Some(driver) = Driver::of(&id) {
            drive(&driver, None, true);
        }
        Ok(())
    });
    match done.await {
        Ok(Ok(())) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(Err(refused)) => refused.into_response(),
        Err(died) => died.into_response(),
    }
}

/// What a move by file called off says.
fn back_and_no_file(id: &str) -> String {
    format!(
        "{id} is back here, and no file was kept. Its boxes are stopped: start each from its page."
    )
}

/// What a move to a machine called off says, in the design's words.
fn runs_here_again(id: &str, to: &str) -> String {
    format!("{id} runs here again. Nothing was started on {to}. Its boxes are stopped: start each from its page.")
}

/// What a move called off while the machine had the whole copy says: that copy may land there yet.
fn runs_here_and_a_copy_may_land(id: &str, to: &str) -> String {
    format!(
        "{id} runs here again. {to} had the whole copy: if it keeps one, it stays switched off \
         there. Remove it there before you move {id} to it again. Its boxes here are stopped: start \
         each from its page."
    )
}

/// **The sealed file of repo `id`'s move by file**, to download: only the file its move records,
/// and only from skein's moves folder.
pub(super) async fn api_move_file(Path(id): Path<String>) -> Response {
    let recorded = move_of(&id)
        .ok()
        .flatten()
        .and_then(|m| match m.to {
            MoveTo::File(path) => Some(std::path::PathBuf::from(path)),
            MoveTo::Machine(_) => None,
        })
        .filter(|p| p.parent() == Some(skein::volume::moves_dir().as_path()));
    let Some(path) = recorded else {
        return (
            StatusCode::NOT_FOUND,
            format!("{id} has no file to carry here."),
        )
            .into_response();
    };
    let Ok(mut file) = std::fs::File::open(&path) else {
        return (
            StatusCode::NOT_FOUND,
            format!("{} is not there any more.", path.display()),
        )
            .into_response();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{id}.sealed"));
    // Read a megabyte at a time on a thread of its own, so a file of many gigabytes costs the
    // server one buffer and no blocked async thread.
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(4);
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 1 << 20];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx
                        .blocking_send(Ok(axum::body::Bytes::copy_from_slice(&buf[..n])))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                    break;
                }
            }
        }
    });
    let body = axum::body::Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx));
    Response::builder()
        .header("Content-Type", "application/octet-stream")
        .header("Content-Length", len)
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"{}\"", name.replace('"', "")),
        )
        .body(body)
        .unwrap_or_else(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response())
}

/// The repo waiting here to start whose arrival's code is `of` this import, and that code. The code is
/// its bundle's, so another repo that arrives meanwhile is never taken for it (SKEIN-2159).
fn arrived_with(of: impl Fn(&str) -> bool) -> Result<Option<(String, String)>, String> {
    Ok(skein::repos::reread_repos()?.into_iter().find_map(|r| {
        let code = skein::repos::arrival_code(&r.arrival?.bundle);
        (!code.is_empty() && of(&code)).then_some((r.id, code))
    }))
}

/// What an import that ended by saying `said` answers the machine that sent it.
fn landed(said: String) -> Result<link::Landed, String> {
    let (repo, code) = arrived_with(|code| said.contains(code))?
        .ok_or("the import ended without a repo waiting to start")?;
    Ok(link::Landed { repo, code, said })
}

/// Where a sealed file sent to be imported waits for its passphrase: under skein's home, where no
/// box reads, a file per ticket.
fn import_file(ticket: &str) -> Result<std::path::PathBuf, String> {
    if ticket.len() != 32 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("not an import ticket".into());
    }
    Ok(
        skein::state::home::import_files(&skein::config::skein_home())
            .join(format!("{ticket}.sealed")),
    )
}

/// **Take back each import over the link that ended with the server running it**, and say what went
/// (SKEIN-2081). Its bundle is still here and nobody holds its lock ([`keep_body`]). The machine
/// that sent it was told only that this one stopped answering, and sends the repo again from a new
/// pack, which the half of it here would refuse. Asked before a repo is taken, and at each start.
fn abandoned_imports() -> Vec<String> {
    let dir = skein::state::home::import_files(&skein::config::skein_home());
    let mut said = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "bundle") {
            continue;
        }
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        if !matches!(skein::state::locks::try_take(&file), Ok(true)) {
            continue;
        }
        said.extend(skein::volume::take_back_import(&path));
        let _ = std::fs::remove_file(&path);
    }
    said
}

/// Why repo `id` is not taken while a copy of it is taken in here, or `None` when none is. A move
/// called off once its whole copy was here is imported to its end. Asked after
/// [`abandoned_imports`], so a bundle still here is one an import reads.
fn still_taking(id: &str) -> Option<String> {
    let dir = skein::state::home::import_files(&skein::config::skein_home());
    let bundles = std::fs::read_dir(dir).into_iter().flatten().flatten();
    bundles
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "bundle"))
        .any(|path| skein::volume::repo_in_bundle(&path).is_some_and(|held| held == id))
        .then(|| {
            let machine = skein::fence::machine_name();
            format!(
                "{machine} is still taking in a copy of {id} that was sent to it before, so it was \
                 not moved. Wait until that has ended. If {id} is on {machine} then, remove it \
                 there, then move it again."
            )
        })
}

/// Remove what an import left behind, and say what went: a file nobody imported a day after it
/// came, and a part of one an hour after its last byte, which is a file whose sending ended with
/// the server that was taking it. Run by the `uploads` reconciler.
pub(super) fn sweep_imports() -> Vec<String> {
    let dir = skein::state::home::import_files(&skein::config::skein_home());
    let hour = Duration::from_secs(3600);
    let mut gone = abandoned_imports();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let part = path.extension().is_some_and(|e| e == "partial");
        let keep = if part { hour } else { hour * 24 };
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > keep);
        if old && std::fs::remove_file(&path).is_ok() {
            gone.push(format!(
                "removed {}, sent here to be imported and left",
                path.display()
            ));
        }
    }
    gone
}

/// Why a file of `bytes` sent to be imported cannot be taken into `dir`, or `None` when it fits.
/// Asked before its first byte is written, since `dir` is on the disk skein's own records are on.
fn import_no_room(dir: &std::path::Path, bytes: u64) -> Option<String> {
    match skein::volume::available_kb(dir) {
        Some(free) if free >= bytes.div_ceil(1024) => None,
        Some(free) => Some(format!(
            "this file is {} and the disk of {} has {} free. Free room there, then choose the \
             file again. Nothing was kept.",
            skein::repos::sized(bytes),
            dir.display(),
            skein::repos::sized(free * 1024)
        )),
        None => Some(format!(
            "the free space at {} could not be read, so the file was not taken. Check that its \
             disk is mounted, then choose the file again.",
            dir.display()
        )),
    }
}

/// A file that arrived whole ([`keep_body`]). It goes when this does, so a request dropped after its
/// last byte leaves nothing either, unless it was [`Whole::leave`]d.
struct Whole {
    bytes: u64,
    path: std::path::PathBuf,
    left: bool,
    /// Its lock.
    _held: std::fs::File,
}

impl Whole {
    /// Leave the file where it is, for whoever is told of it. Its size.
    fn leave(mut self) -> u64 {
        self.left = true;
        self.bytes
    }
}

impl Drop for Whole {
    fn drop(&mut self) {
        if !self.left {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Write `body` to `partial`, and move it to `path` once it is whole and on the disk. Answers its
/// size; what is refused is worded by `cut` when the body stopped, and by `unwritten` when it could
/// not be written.
///
/// The writing is on a thread of its own: a file of many GB is written and synced beside every
/// terminal the server carries (SKEIN-2080). A file that does not arrive whole leaves nothing,
/// a request that was dropped included: only [`None`] sent after its last byte says it is whole.
///
/// The file is answered as [`Whole`], holding its lock since before its first byte: while that is
/// held, whoever sent it is waiting here ([`abandoned_imports`]).
async fn keep_body(
    body: axum::body::Body,
    partial: std::path::PathBuf,
    path: std::path::PathBuf,
    cut: &str,
    unwritten: impl Fn(&std::path::Path, std::io::Error) -> String + Send + 'static,
) -> Result<Whole, String> {
    let (send, mut chunks) = tokio::sync::mpsc::channel::<Option<axum::body::Bytes>>(16);
    let writing = tokio::task::spawn_blocking(move || {
        let write = || -> std::io::Result<Option<Whole>> {
            let mut out = std::fs::File::create(&partial)?;
            let _ = skein::state::locks::try_take(&out);
            let mut total = 0u64;
            while let Some(next) = chunks.blocking_recv() {
                let Some(chunk) = next else {
                    out.sync_all()?;
                    std::fs::rename(&partial, &path)?;
                    return Ok(Some(Whole {
                        bytes: total,
                        path,
                        left: false,
                        _held: out,
                    }));
                };
                out.write_all(&chunk)?;
                total += chunk.len() as u64;
            }
            Ok(None)
        };
        let wrote = write();
        if !matches!(wrote, Ok(Some(_))) {
            let _ = std::fs::remove_file(&partial);
        }
        wrote.map_err(|e| unwritten(&partial, e))
    });
    let mut stream = body.into_data_stream();
    let mut stopped = None;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(chunk) => {
                // A writer that has ended says why below.
                if send.send(Some(chunk)).await.is_err() {
                    break;
                }
            }
            Err(e) => {
                stopped = Some(format!("{cut}: {e}"));
                break;
            }
        }
    }
    if stopped.is_none() {
        let _ = send.send(None).await;
    }
    drop(send);
    let wrote = writing
        .await
        .map_err(|e| format!("the file was not kept: {e}"))??;
    match (stopped, wrote) {
        (None, Some(kept)) => Ok(kept),
        (stopped, _) => Err(stopped.unwrap_or_else(|| cut.to_string())),
    }
}

/// **Receive a sealed file to import**, its bytes the body: `POST /api/repo-imports`. Streamed to
/// disk and answered with `{"ticket"}`, which `POST /api/repo-imports/:ticket` opens with the
/// passphrase. Nothing is read from it here. Refused before any of it is written when it is larger
/// than the disk has room for.
pub(super) async fn api_receive_import(
    headers: axum::http::HeaderMap,
    body: axum::body::Body,
) -> Response {
    let mut raw = [0u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .is_err()
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "no randomness for a ticket",
        )
            .into_response();
    }
    let ticket: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let Ok(path) = import_file(&ticket) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let partial = path.with_extension("partial");
    let dir = path.parent().unwrap_or(&path).to_path_buf();
    let size = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let ready = blocking(move || {
        std::fs::create_dir_all(&dir).map_err(|e| format!("creating the import folder: {e}"))?;
        match size.and_then(|bytes| import_no_room(&dir, bytes)) {
            Some(why) => Err(why),
            None => Ok(()),
        }
    });
    let wrote = match ready.await {
        Ok(Ok(())) => {
            keep_body(body, partial, path, "the file stopped arriving", |at, e| {
                format!("writing {}: {e}", at.display())
            })
            .await
        }
        Ok(Err(why)) => Err(why),
        Err(died) => return died.into_response(),
    };
    match wrote {
        Ok(whole) => {
            Json(serde_json::json!({ "ticket": ticket, "bytes": whole.leave() })).into_response()
        }
        Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct ImportReq {
    #[serde(default)]
    passphrase: String,
}

/// **Import the repo in a sealed file received before**, given `{"passphrase"}`: `skein
/// receive-repo <file> --passphrase-fd 0`. Answers `{"repo", "said"}`, the repo now here, archived
/// and waiting for the machine it left to record it. A wrong passphrase keeps the file, so it can
/// be typed again; an import that ends either way removes it.
pub(super) async fn api_import_repo(
    Path(ticket): Path<String>,
    Json(req): Json<ImportReq>,
) -> Response {
    let path = match import_file(&ticket) {
        Ok(path) if path.is_file() => path,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                "That file is not here any more. Choose it again.",
            )
                .into_response()
        }
    };
    if req.passphrase.is_empty() || req.passphrase.contains('\n') {
        return (
            StatusCode::BAD_REQUEST,
            "Type the passphrase the file was sealed with.",
        )
            .into_response();
    }
    let ran = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, String> {
        let mut child = std::process::Command::new(skein_program())
            .arg("receive-repo")
            .arg(&path)
            .args(["--passphrase-fd", "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("skein could not be run to import the file: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = writeln!(stdin, "{}", req.passphrase);
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("the import did not finish: {e}"))?;
        let said = strip_ansi(
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .trim(),
        );
        if !out.status.success() {
            if !said.contains(skein::volume::WRONG_PASSPHRASE) {
                let _ = std::fs::remove_file(&path);
            }
            return Err(said
                .trim_start_matches("skein: ")
                .trim_start_matches("error: ")
                .to_string());
        }
        let _ = std::fs::remove_file(&path);
        // The command wrote the list; this server's copy of it is up to a second older.
        // The import is done whether or not the list reads now, so the page is told what it said.
        let arrived = arrived_with(|code| said.contains(code)).ok().flatten();
        let repo = arrived.map(|(id, _)| id);
        Ok(serde_json::json!({ "repo": repo, "said": said }))
    })
    .await;
    match ran {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// A sealed file the import dialog gave up on, removed at once.
pub(super) async fn api_forget_import(Path(ticket): Path<String>) -> Response {
    match import_file(&ticket) {
        Ok(path) => {
            let _ = std::fs::remove_file(path);
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
    }
}

// ───────────────────────────── to a paired machine ─────────────────────────────

#[derive(Deserialize)]
pub(super) struct MoveToMachineReq {
    /// The paired machine, by its fleet id or the name it paired with.
    #[serde(default)]
    machine: String,
    #[serde(default)]
    with_caches: bool,
}

/// **Move repo `id` straight to a paired machine**, given `{"machine", "with_caches"}` (SKEIN-1805).
/// The machine is asked first whether it would take the repo, and its refusal is answered here with
/// nothing stopped; then the repo is stopped and packed by `skein send-repo --for-machine`, in a
/// child this answers before, and the bundle streamed ([`advance`]). Answers `{"to"}`;
/// `GET …/move-progress` says how it goes.
pub(super) async fn api_move_to_machine(
    Path(id): Path<String>,
    Json(req): Json<MoveToMachineReq>,
) -> Response {
    if !skein::util::valid_name(&id) {
        return (StatusCode::BAD_REQUEST, "not a repo id").into_response();
    }
    let Some(driver) = Driver::of(&id) else {
        return already_moving(&id);
    };
    let home = skein::config::skein_home();
    let Some(peer) = skein::machine::call::peer_named(&home, &req.machine) else {
        return (
            StatusCode::BAD_REQUEST,
            format!(
                "{} is not a machine this one is paired with. Pair it under Settings, Other machines.",
                req.machine
            ),
        )
            .into_response();
    };
    let (id_, peer_, with_caches) = (id.clone(), peer.clone(), req.with_caches);
    let asked = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let plan = skein::volume::move_plan(&id_)?;
        let caches = if with_caches { plan.caches.bytes } else { 0 };
        // The bundle lands whole under the machine's home before it is imported, then the repo's
        // directory and rules beside it; the boxes land under its fleet root.
        let room = link::RoomAsk {
            id: id_.clone(),
            boxes: plan.boxes.iter().map(|b| b.key.clone()).collect(),
            fleet_root: skein::util::resolved(&skein::util::fleet_root()),
            home_bytes: plan.total.bytes + caches + plan.shared.bytes + plan.memories.bytes,
            fleet_bytes: plan.boxes_total.bytes + caches,
        };
        link::ask_room(&home, &peer_, &room)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    if let Err(why) = asked {
        return (StatusCode::CONFLICT, why).into_response();
    }
    let to = peer.name.clone();
    let on = Move {
        to: MoveTo::Machine(peer.name),
        peer: peer.fleet_id,
        with_caches: req.with_caches,
        ..Move::default()
    };
    match begin(driver, on, None).await {
        Ok(()) => Json(serde_json::json!({ "to": to })).into_response(),
        Err(why) => (StatusCode::CONFLICT, why).into_response(),
    }
}

// ─────────────── the machine port's routes, on the machine a repo is moved to ───────────────

fn machine_refused(status: StatusCode, said: String) -> Response {
    (status, Json(serde_json::json!({ "error": said }))).into_response()
}

/// **Would this machine take the repo?** Asked by the machine it leaves before anything stops
/// there (`skein::volume::import_refusal`): the Holds repos and boxes switch, the repo or its
/// boxes already here or on their way in ([`still_taking`]), and the room. Answers `{"machine"}`, or 409 with the reason.
pub(super) async fn machine_repo_room(Json(ask): Json<link::RoomAsk>) -> Response {
    let refused = tokio::task::spawn_blocking(move || {
        for said in abandoned_imports() {
            eprintln!("skein-server: {said}");
        }
        // Read again for what follows, which refuses a list that cannot be read.
        let _ = skein::repos::reread_repos();
        still_taking(&ask.id).or_else(|| {
            let root = &ask.fleet_root;
            skein::volume::import_refusal(
                &ask.id,
                &ask.boxes,
                root,
                ask.home_bytes,
                ask.fleet_bytes,
            )
        })
    })
    .await
    .unwrap_or_else(|e| Some(e.to_string()));
    match refused {
        Some(why) => machine_refused(StatusCode::CONFLICT, why),
        None => {
            Json(serde_json::json!({ "machine": skein::fence::machine_name() })).into_response()
        }
    }
}

/// How many repos are being taken in from a paired machine by this server now.
static IMPORTING: AtomicUsize = AtomicUsize::new(0);

/// Counts in [`IMPORTING`] for as long as it is held.
struct Importing;

impl Importing {
    fn begin() -> Importing {
        IMPORTING.fetch_add(1, Ordering::SeqCst);
        Importing
    }
}

impl Drop for Importing {
    fn drop(&mut self) {
        IMPORTING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// **What became of a copy sent here** ([`link::Became`]), asked by the machine that sent it: while
/// it waits for the import, and once it has restarted. A server started again is taking in none.
/// Refused while the repo list cannot be read, which is not the same as holding no copy.
pub(super) async fn machine_repo_importing(Json(ask): Json<link::BecameAsk>) -> Response {
    // Read before the list: an import writes its row before it stops counting.
    let importing = IMPORTING.load(Ordering::SeqCst) > 0;
    let waits = move |r: &skein::repos::Repo| {
        let code = r
            .arrival
            .as_ref()
            .map(|a| skein::repos::arrival_code(&a.bundle));
        r.id == ask.id && code.is_some_and(|code| code == ask.code)
    };
    match blocking(skein::repos::read_repos_or_why).await {
        Ok(Ok(repos)) => Json(link::Became {
            importing,
            waiting: repos.iter().any(waits),
        })
        .into_response(),
        Ok(Err(why)) => machine_refused(StatusCode::SERVICE_UNAVAILABLE, why),
        Err(died) => died.into_response(),
    }
}

/// **A repo's bundle, streamed from the machine it leaves**: written under skein's home as it
/// arrives, and imported once it is whole, as `skein receive-repo` does. A stream cut short, which
/// is what Cancel there makes, is discarded with nothing imported. The bundle is removed however
/// the import ends, so nothing can rerun it: an import that fails takes back what it placed and its
/// receipt (`skein::volume::receive_repo_once`, SKEIN-1833), and the next move is taken. Answers
/// `link::Landed`.
pub(super) async fn machine_repo_send(body: axum::body::Body) -> Response {
    if let Some(why) = tokio::task::spawn_blocking(skein::config::holds_refusal)
        .await
        .unwrap_or(None)
    {
        return machine_refused(StatusCode::SERVICE_UNAVAILABLE, why);
    }
    let mut raw = [0u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .is_err()
    {
        return machine_refused(StatusCode::INTERNAL_SERVER_ERROR, "no randomness".into());
    }
    let name: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let dir = skein::state::home::import_files(&skein::config::skein_home());
    let path = dir.join(format!("{name}.bundle"));
    let partial = dir.join(format!("{name}.partial"));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        let why = format!("creating {}: {e}", dir.display());
        return machine_refused(StatusCode::BAD_REQUEST, why);
    }
    let unwritten = |_: &std::path::Path, e| {
        format!(
            "{} ran out of room or could not write: {e}",
            skein::fence::machine_name()
        )
    };
    // Goes on with the import when the request is dropped, as the import does.
    let importing = Importing::begin();
    let to = path.clone();
    let kept = keep_body(body, partial, to, "the repo stopped arriving", unwritten).await;
    let whole = match kept {
        Ok(whole) => whole,
        Err(why) => return machine_refused(StatusCode::BAD_REQUEST, why),
    };
    let imported = tokio::task::spawn_blocking(move || {
        let (_whole, _importing) = (whole, importing);
        let said = skein::volume::receive_repo_once(&path.to_string_lossy())?;
        landed(said)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    match imported {
        Ok(landed) => Json(landed).into_response(),
        Err(why) => machine_refused(StatusCode::BAD_REQUEST, why),
    }
}

/// **Start a repo moved here**, given the answer of the machine it left, carried back by it:
/// `skein::sandbox::start_arrived_repo`, as the repo page's field and `skein unarchive --arrived`
/// do. Answers `link::Started`.
pub(super) async fn machine_repo_start(Json(ask): Json<link::StartAsk>) -> Response {
    let started = tokio::task::spawn_blocking(move || {
        skein::sandbox::start_arrived_repo(&ask.id, &ask.answer)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    match started {
        Ok(arrived) => Json(link::Started {
            started: arrived.started,
            warnings: arrived.warnings,
        })
        .into_response(),
        Err(why) => machine_refused(StatusCode::BAD_REQUEST, why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **This machine says it is importing for as long as an import runs here**, and no longer
    /// (SKEIN-2104), which is what ends the wait of the machine that sent it.
    ///
    /// What would make it fail: the count not read by the route, or not given back.
    #[test]
    fn the_machine_says_whether_it_is_importing() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2104-importing");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let says = || -> serde_json::Value {
            rt.block_on(async {
                let body = machine_repo_importing(Json(Default::default()))
                    .await
                    .into_body();
                let body = axum::body::to_bytes(body, 1 << 10).await.unwrap();
                serde_json::from_slice(&body).unwrap()
            })
        };
        assert_eq!(says()["importing"], false);
        let one = Importing::begin();
        assert_eq!(says()["importing"], true);
        drop(one);
        assert_eq!(says()["importing"], false);
    }

    /// **A file sent to be imported is refused when the disk has no room for it, and one that does
    /// not arrive whole leaves nothing**, whether its bytes stopped or its request went (SKEIN-2080).
    ///
    /// What would make it fail: `api_receive_import` not asking the free space (the file is taken
    /// and answered 200); or the part written not removed when the request is dropped.
    #[test]
    fn an_import_that_does_not_fit_or_does_not_arrive_leaves_nothing() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2080-import");
        let mut env = super::super::env_pins();
        // 2 MiB free.
        env.set("SKEIN_HOME", &home)
            .set(skein::util::TEST_DISK, "1000 998 2");
        let held = || -> Vec<String> {
            std::fs::read_dir(skein::state::home::import_files(&home))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        };
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let send = |bytes: usize| {
            rt.block_on(async {
                let mut headers = axum::http::HeaderMap::new();
                headers.insert("content-length", bytes.into());
                let answer = api_receive_import(headers, vec![7u8; bytes].into()).await;
                let status = answer.status();
                let body = axum::body::to_bytes(answer.into_body(), 1 << 16).await;
                (status, String::from_utf8(body.unwrap().to_vec()).unwrap())
            })
        };
        let (status, why) = send(3 << 20);
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "a file there is no room for was taken: {why}"
        );
        assert!(
            why.contains("this file is 3.0 MB") && why.contains("2.0 MB free"),
            "{why}"
        );
        assert_eq!(held(), Vec::<String>::new());
        assert_eq!(send(1 << 20).0, StatusCode::OK);
        assert_eq!(held().len(), 1);

        // A body that stops with an error, and one whose request is dropped half way.
        type Piece = Result<Vec<u8>, std::io::Error>;
        let body = |pieces: Vec<Piece>| {
            let (say, hear) = tokio::sync::mpsc::channel::<Piece>(4);
            for piece in pieces {
                say.blocking_send(piece).unwrap();
            }
            let stream = tokio_stream::wrappers::ReceiverStream::new(hear);
            (say, axum::body::Body::from_stream(stream))
        };
        let (_open, cut) = body(vec![Ok(vec![7; 10]), Err(std::io::Error::other("reset"))]);
        let answer = rt.block_on(api_receive_import(axum::http::HeaderMap::new(), cut));
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
        assert_eq!(held().len(), 1, "a file cut short was kept: {:?}", held());

        let (_open, endless) = body(vec![Ok(vec![7; 10])]);
        rt.block_on(async {
            let taking = api_receive_import(axum::http::HeaderMap::new(), endless);
            tokio::pin!(taking);
            let until = tokio::time::Instant::now() + Duration::from_secs(10);
            while held().len() < 2 {
                assert!(tokio::time::Instant::now() < until, "nothing was written");
                let _ = tokio::time::timeout(Duration::from_millis(20), &mut taking).await;
            }
        });
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while held().len() > 1 {
            assert!(
                std::time::Instant::now() < until,
                "the part of a dropped request's file stayed: {:?}",
                held()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A file whose sender stopped as it ended is not kept** (SKEIN-2129): every byte came, and
    /// nobody is there to be told of it.
    ///
    /// The one thread that writes files is busy until the request is gone, so the file is moved into
    /// place for nobody each time. What would make it fail: [`Whole`] not removing it.
    #[test]
    fn a_file_whose_sender_stopped_as_it_ended_is_not_kept() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2129-ended");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home);
        let dir = home.join("files");
        std::fs::create_dir_all(&dir).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let (partial, path) = (dir.join("a.partial"), dir.join("a.bundle"));
        let take = |body: Vec<u8>| {
            let unwritten = |_: &std::path::Path, e: std::io::Error| e.to_string();
            keep_body(body.into(), partial.clone(), path.clone(), "cut", unwritten)
        };
        rt.block_on(async {
            let (free, busy) = std::sync::mpsc::channel::<()>();
            tokio::task::spawn_blocking(move || busy.recv());
            {
                let mut taking = Box::pin(take(vec![7; 1000]));
                let polled = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(
                        std::future::Future::poll(taking.as_mut(), cx).is_pending(),
                    )
                });
                assert!(polled.await, "it was answered before it was written");
            }
            free.send(()).unwrap();
            // Its turn on that thread comes once the file has been written.
            tokio::task::spawn_blocking(|| ()).await.unwrap();
            let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
            assert!(left.is_empty(), "kept for nobody: {left:?}");

            assert_eq!(take(vec![7; 1000]).await.unwrap().leave(), 1000);
            assert!(path.is_file(), "a file somebody was told of went");
        });
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **The `uploads` reconciler removes what an import left**: a part an hour after its last
    /// byte, a whole file after a day, and neither before (SKEIN-2080).
    ///
    /// What would make it fail: nothing but the next import sweeping, or a part kept as long as a
    /// whole file.
    #[test]
    fn what_an_import_left_behind_is_swept_without_another_import() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2080-sweep");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let dir = skein::state::home::import_files(&home);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, minutes) in [
            ("new.partial", 30),
            ("old.partial", 90),
            ("new.sealed", 90),
            ("old.sealed", 25 * 60),
        ] {
            let file = std::fs::File::create(dir.join(name)).unwrap();
            let at = std::time::SystemTime::now() - Duration::from_secs(minutes * 60);
            file.set_modified(at).unwrap();
        }
        let said = sweep_uploads().unwrap();
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["new.partial", "new.sealed"], "{said:?}");
        assert_eq!(said.len(), 2, "{said:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    fn spawned(script: &str) -> std::process::Child {
        std::process::Command::new("sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap()
    }

    /// **Cancel stops the whole command, and kills what will not stop** (SKEIN-1806): the group is
    /// asked to end, and killed after [`CANCEL_GRACE`] if it has not. Broken by: signalling the
    /// command's pid alone (the child it started goes on), or no kill after the grace (the command
    /// that ignores the signal goes on).
    #[test]
    fn cancel_stops_the_whole_command_and_kills_what_will_not_stop() {
        // It says when its traps are set and its child started, so the signal does not arrive
        // before them and end it the ordinary way.
        let ready = std::env::temp_dir().join(format!("skein-stop-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&ready);
        let mut child = spawned(&format!(
            "trap '' TERM; sleep 60 & touch '{}'; wait",
            ready.display()
        ));
        let pid = child.id();
        let began = std::time::Instant::now();
        wait_for(
            pid,
            || !matches!(child.try_wait(), Ok(None)),
            || !ready.exists(),
        );
        let took = began.elapsed();
        let _ = std::fs::remove_file(&ready);
        assert!(
            took < CANCEL_GRACE + Duration::from_secs(10),
            "a command that ignores SIGTERM was not killed: {took:?}"
        );
        // The sleep it started went with it: nothing of the group is left once the killed are
        // reaped.
        let gone = std::time::Instant::now() + Duration::from_secs(5);
        // SAFETY: kill(2) with signal 0 only asks whether the group exists.
        while unsafe { libc::kill(-(pid as libc::pid_t), 0) } == 0 {
            assert!(
                std::time::Instant::now() < gone,
                "a process of the command's group outlived Cancel"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// **A machine that is itself still starting is asked again until it starts the repo**
    /// (SKEIN-2123), and the move says that it waits for it.
    ///
    /// What would make it fail: its 503 taken for its answer, so that the move ends with a code to
    /// type there; the wait said as nothing.
    #[test]
    fn a_move_waits_for_a_machine_that_is_still_starting() {
        use skein::machine::{pair, tls};
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2123-starting");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let own = skein::state::home::machine(&home);
        std::fs::create_dir_all(&own).unwrap();
        let id = pair::identity(&home).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        // Its own peer: the one home has the record of both ends.
        let peer = serde_json::json!([{ "fleet_id": "mini", "name": "mini-01",
            "address": listener.local_addr().unwrap().to_string(), "paired_at": 0,
            "fingerprint": id.fingerprint }]);
        std::fs::write(own.join("peers.json"), peer.to_string()).unwrap();
        async fn starts() -> Response {
            Json(link::Started {
                started: vec!["web-one".into()],
                warnings: Vec::new(),
            })
            .into_response()
        }
        let (_stop, stopped) = tokio::sync::watch::channel(false);
        rt.spawn(super::super::pairing::serve_machine_port(
            listener,
            tls::server_config(&id).unwrap(),
            id.fingerprint.clone(),
            stopped,
            vec![(&link::START, post(starts))],
            Duration::from_secs(30),
        ));
        let row = serde_json::json!([{ "id": "web", "source": "https://example.com/web.git",
            "store": "/s", "archived": true, "moving": { "to": { "machine": "mini-01" },
            "at": "2026-12-11T10:00:00Z", "bundle": "abcdef", "whole": true, "arrived": true,
            "stage": "start" } }]);
        std::fs::write(skein::state::home::repos(&home), row.to_string()).unwrap();
        let now = || {
            let web = skein::repos::read_repos_or_why().unwrap().remove(0);
            web.moving.expect("the move is not on its record")
        };

        super::super::starting::step("mending the fleet");
        let driver = Driver::of("web").unwrap();
        let driving = std::thread::spawn(move || drive(&driver, None, false));
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while now().said.is_empty() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(STARTING_AGAIN * 2);
        let waits = now();
        super::super::starting::Front::default().ready(Router::new());
        driving.join().unwrap();
        assert_eq!(waits.stage, Some(Stage::Start), "{waits:?}");
        assert!(
            waits.said.contains("still starting on mini-01"),
            "{waits:?}"
        );
        let on = now();
        assert_eq!(on.stage, Some(Stage::Done), "{on:?}");
        assert!(on.said.contains("Started there: web-one."), "{on:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A move an earlier skein recorded is carried over or called off at the first start of this
    /// one**, and one whose list cannot be read is neither (SKEIN-2115).
    ///
    /// What would make it fail: a record with no stage left as it is, so nothing drives it and
    /// Cancel is all that is left; one that was packed called off, though its file may have been
    /// carried away; a list that cannot be read taken for one with no moves.
    #[test]
    fn a_move_an_earlier_skein_recorded_is_carried_over_or_called_off() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2115-old");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let file = skein::volume::moves_dir().join("web-1.sealed");
        let list = skein::state::home::repos(&home);
        let row = |moving: serde_json::Value| {
            serde_json::json!([{ "id": "web", "source": "https://example.com/web.git",
                "store": "/s", "archived": true, "moving": moving }])
            .to_string()
        };
        let by_file = |bundle: &str| {
            row(
                serde_json::json!({ "to": { "file": file }, "at": "2026-12-11T10:00:00Z",
                "bundle": bundle }),
            )
        };
        let driven_once = |list_says: String| {
            std::fs::write(&list, list_says).unwrap();
            let driver = Driver::of("web").unwrap();
            drive(&driver, None, true);
        };
        let now = || skein::repos::read_repos_or_why().unwrap().remove(0);

        driven_once(by_file(""));
        let web = now();
        assert!(!web.archived && web.moving.is_none(), "{web:?}");
        let said = web.move_ended.expect("nothing says what became of it").said;
        assert!(said.contains("its move was called off"), "{said}");

        driven_once(by_file("abcdef"));
        let web = now();
        assert!(web.archived, "{web:?}");
        assert_eq!(web.moving.unwrap().stage, Some(Stage::Done));

        // Packed for a machine this one is not paired with now: it may be there, so it waits.
        driven_once(row(
            serde_json::json!({ "to": { "machine": "mac-studio" }, "at": "2026-12-11T10:00:00Z",
                "bundle": "abcdef" }),
        ));
        let web = now();
        let on = web.moving.expect("a copy that may be there was given up");
        assert!(web.archived && on.whole, "{on:?}");
        assert!(on.said.contains("runs on neither machine"), "{on:?}");

        driven_once("[{".into());
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "[{");
        assert!(drive_moves().is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **An import answers with its own repo's code, though another repo arrived meanwhile**
    /// (SKEIN-2159): that repo's row is before its own in the list.
    ///
    /// What would make it fail: the first repo that waits to start taken for the one imported.
    #[test]
    fn an_import_answers_with_its_own_repos_code() {
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2159-two");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home);
        let row = |id: &str, bundle: &str| {
            serde_json::json!({ "id": id, "source": format!("https://example.com/{id}.git"),
                "store": "/s", "archived": true,
                "arrival": { "bundle": bundle, "checked_at": "" } })
        };
        let (small, big) = ("a".repeat(64), "b".repeat(64));
        let rows = serde_json::json!([row("small", &small), row("big", &big)]);
        std::fs::write(skein::state::home::repos(&home), rows.to_string()).unwrap();
        let code = skein::repos::arrival_code(&big);
        let got = landed(format!("Imported big.\n  {code}\n")).unwrap();
        assert_eq!((got.repo.as_str(), got.code), ("big", code));
        assert!(landed("Imported nothing.".into()).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// **A repo whose sender went without a word is given up**, with what came of it, and this
    /// machine no longer says it is taking it in (SKEIN-2159). The connection stays open throughout.
    ///
    /// What would make it fail: the machine port waiting for the rest of a body for ever.
    #[test]
    fn a_repo_that_stops_arriving_without_a_word_is_given_up() {
        use skein::machine::{call::Link, pair, tls};
        let _env = super::super::env_lock();
        let home = super::super::scratch_dir("2159-silent");
        let mut env = super::super::env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let own = skein::state::home::machine(&home);
        std::fs::create_dir_all(&own).unwrap();
        let id = pair::identity(&home).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        // Its own peer: the one home has the record of both ends.
        let peer = serde_json::json!({ "fleet_id": "mini", "name": "mini-01",
            "address": listener.local_addr().unwrap().to_string(), "paired_at": 0,
            "fingerprint": id.fingerprint });
        std::fs::write(own.join("peers.json"), format!("[{peer}]")).unwrap();
        let (_stop, stopped) = tokio::sync::watch::channel(false);
        rt.spawn(super::super::pairing::serve_machine_port(
            listener,
            tls::server_config(&id).unwrap(),
            id.fingerprint.clone(),
            stopped,
            vec![(&link::SEND, post(machine_repo_send))],
            Duration::from_secs(2),
        ));
        let peer: pair::Peer = serde_json::from_value(peer).unwrap();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let from = home.clone();
        let sender = std::thread::spawn(move || {
            let mut write = |w: &mut dyn std::io::Write| {
                w.write_all(&[7; 1000])?;
                w.flush()?;
                let _ = wait.recv();
                Err(std::io::Error::other("gone"))
            };
            let _ =
                Link::to(&from, &peer).send_while(&link::SEND, 2000, &mut write, &mut || Ok(()));
        });
        let dir = skein::state::home::import_files(&home);
        let held = || std::fs::read_dir(&dir).map_or(0, |all| all.count());
        let until = |done: &dyn Fn() -> bool| {
            let end = std::time::Instant::now() + Duration::from_secs(20);
            while !done() && std::time::Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            done()
        };
        let taking = || IMPORTING.load(Ordering::SeqCst) > 0;
        let began = until(&|| taking() && held() == 1);
        let ended = until(&|| !taking() && held() == 0);
        drop(go);
        sender.join().unwrap();
        assert!(began, "nothing of it was taken");
        assert!(ended, "it still waits for the rest");
        let _ = std::fs::remove_dir_all(&home);
    }
}

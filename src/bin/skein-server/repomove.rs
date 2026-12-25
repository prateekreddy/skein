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
//! **To a paired machine** (SKEIN-1805, `skein::machine::repo`): the target is asked for room
//! first, then `skein send-repo <id> <bundle> --for-machine <name>` stops and packs the repo as a
//! move by file does, into a hidden plain bundle in the moves folder, and this server streams it
//! through `machine::call`, carries the import's code back as the two codes a file has the person
//! carry, and removes the bundle however the stream ends. The target's three routes are below
//! (`machine_repo_*`), pinned on the machine port.
//!
//! **Cancel stops the command at once** (SKEIN-1806): the command runs in a process group of its
//! own, Cancel signals the group and kills it if it has not ended within [`CANCEL_GRACE`], and the
//! move ends when the command does, not when the last process holding its error stream lets go.

use super::*;
use skein::machine::repo::Sending;
use std::collections::HashMap as Map;
use std::io::BufRead;
use std::os::unix::process::CommandExt;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// How long Cancel lets the command end by itself before it is killed.
const CANCEL_GRACE: Duration = Duration::from_secs(3);

/// The `skein` beside this server, the build that matches it, or the one on `$PATH`.
fn skein_program() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("skein")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "skein".into())
}

/// A move in flight or just ended, by repo id, by file or to a paired machine. In memory: a server
/// restarted mid-move leaves the repo archived with its move recorded, which its page shows and
/// Unarchive calls off.
#[derive(Clone, serde::Serialize)]
struct FileMove {
    /// `stop`, `pack`, then `seal` by file or `send` to a machine (read as `check` once the whole
    /// stream has gone), `start` once its code is back, then `done`, `failed` or `cancelled`.
    stage: &'static str,
    /// The sealed file, by its path here. Empty for a move to a machine, whose bundle is its own.
    file: String,
    /// The machine a move to a paired machine goes to, by the name it paired with; empty by file.
    to: String,
    /// What the command said at the end, or why it failed or what Cancel did.
    said: String,
    /// The packed bundle's size, once it is packed, for a move to a machine.
    bytes: u64,
    /// Set by Cancel; the stage becomes `cancelled` once the command has ended.
    #[serde(skip)]
    cancel: bool,
    #[serde(skip)]
    pid: u32,
    /// The stream to the machine, while it is sent.
    #[serde(skip)]
    sending: Option<Arc<Sending>>,
    /// The bundle packed for the machine.
    #[serde(skip)]
    outgoing: std::path::PathBuf,
    /// A move to a machine that failed before the machine had the whole stream: Cancel still
    /// brings the repo back here.
    #[serde(skip)]
    undelivered: bool,
}

impl FileMove {
    fn new(file: String, to: String, pid: u32) -> FileMove {
        FileMove {
            stage: "stop",
            file,
            to,
            said: String::new(),
            bytes: 0,
            cancel: false,
            pid,
            sending: None,
            outgoing: Default::default(),
            undelivered: false,
        }
    }
}

/// The stages Cancel still calls a move off in.
const CANCELLABLE: [&str; 4] = ["stop", "pack", "seal", "send"];

fn moves() -> std::sync::MutexGuard<'static, Map<String, FileMove>> {
    static MOVES: std::sync::OnceLock<Mutex<Map<String, FileMove>>> = std::sync::OnceLock::new();
    MOVES
        .get_or_init(|| Mutex::new(Map::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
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
    if let Some(busy) = already_moving(&id) {
        return busy;
    }
    let id_ = id.clone();
    let refused = tokio::task::spawn_blocking(move || skein::volume::move_refusal(&id_))
        .await
        .unwrap_or_else(|e| Some(e.to_string()));
    if let Some(why) = refused {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let file = skein::volume::moves_dir().join(format!("{id}-{stamp}.sealed"));
    let mut command = std::process::Command::new(skein_program());
    command
        .arg("send-repo")
        .arg(&id)
        .arg(&file)
        .args(["--seal", "--passphrase-fd", "0", "--now"]);
    if req.with_caches {
        command.arg("--with-caches");
    }
    let spawned = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("skein could not be run to move {id}: {e}"),
            )
                .into_response()
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{}", req.passphrase);
    }
    let shown = file.display().to_string();
    moves().insert(
        id.clone(),
        FileMove::new(shown.clone(), String::new(), child.id()),
    );
    std::thread::spawn(move || follow_move(id, file, child));
    Json(serde_json::json!({ "file": shown })).into_response()
}

/// A move already under way for `id`, refused.
fn already_moving(id: &str) -> Option<Response> {
    let on = moves().get(id).map(|m| m.stage)?;
    (CANCELLABLE.contains(&on) || matches!(on, "start")).then(|| {
        (
            StatusCode::CONFLICT,
            format!("{id} is already being moved."),
        )
            .into_response()
    })
}

/// Follow `skein send-repo` until it ends: each stage it begins (`stopping`, `packing`, `sealing`
/// on its error stream) recorded for `id`, and its words at the end. Ends when the command does:
/// a process it left holding its error stream does not hold the move up (SKEIN-1806). Answers
/// whether it succeeded and what it said.
fn run_command(id: &str, mut child: std::process::Child) -> (bool, String) {
    let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();
    if let Some(stdout) = child.stdout.take() {
        let tx = tx.clone();
        // Its report is short and comes at the end; read on its own thread so neither pipe fills.
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::BufReader::new(stdout).read_to_string(&mut text);
            let _ = tx.send(Err(text));
        });
    }
    if let Some(stderr) = child.stderr.take() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stderr)
                .lines()
                .map_while(Result::ok)
            {
                if tx.send(Ok(line)).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut out = String::new();
    let mut errors = Vec::new();
    let mut ended: Option<(bool, std::time::Instant)> = None;
    loop {
        // Once the command has ended, what it wrote is read for a moment longer and no more.
        let wait = match ended {
            Some((_, at)) => match Duration::from_secs(1).checked_sub(at.elapsed()) {
                Some(left) => left,
                None => break,
            },
            None => Duration::from_millis(100),
        };
        match rx.recv_timeout(wait) {
            Ok(Ok(line)) => {
                let stage = if line.contains("packing ") {
                    Some("pack")
                } else if line.contains("sealing ") {
                    Some("seal")
                } else {
                    None
                };
                match stage {
                    Some(stage) => {
                        if let Some(on) = moves().get_mut(id) {
                            on.stage = stage;
                        }
                    }
                    None if !line.contains("stopping ") => errors.push(line),
                    None => {}
                }
            }
            Ok(Err(text)) => out = text,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) if ended.is_some() => break,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                let ok = child.wait().is_ok_and(|s| s.success());
                ended = Some((ok, std::time::Instant::now()));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if ended.is_none() {
            if let Ok(Some(status)) = child.try_wait() {
                ended = Some((status.success(), std::time::Instant::now()));
            }
        }
    }
    let ok = ended.is_some_and(|(ok, _)| ok);
    out.push_str(&errors.join("\n"));
    (ok, out)
}

/// Call a move off once its command has ended: what it wrote is removed by `remove`, and the repo
/// unarchived, which also clears its move.
fn called_off(id: &str, remove: impl FnOnce(), said: String) -> (&'static str, String) {
    remove();
    match skein::repos::set_archived(id, false) {
        Ok(_) => ("cancelled", said),
        Err(why) => (
            "cancelled",
            format!("The move was stopped, but {id} is still archived: {why}"),
        ),
    }
}

/// Follow a move by file until its command ends, then record how it ended. A move cancelled is
/// called off: the files beside the sealed one and the sealed one go, and the repo is unarchived.
fn follow_move(id: String, file: std::path::PathBuf, child: std::process::Child) {
    let (ok, out) = run_command(&id, child);
    // The command archived the repo in the list; this server's copy of it is up to a second older.
    skein::repos::reread_repos();
    let cancelled = moves().get(&id).is_some_and(|m| m.cancel);
    let (stage, said) = if cancelled {
        called_off(
            &id,
            || {
                for path in beside(&file) {
                    let _ = std::fs::remove_file(path);
                }
                let _ = std::fs::remove_file(&file);
            },
            format!(
                "{id} is back here, and no file was kept. Its boxes are stopped: start each from \
                 its page."
            ),
        )
    } else if ok {
        ("done", out.trim().to_string())
    } else {
        (
            "failed",
            format!(
                "{}\nNothing has left this machine. {id} stays archived for the move: Cancel \
                 brings it back here.",
                strip_ansi(out.trim())
            ),
        )
    };
    if let Some(on) = moves().get_mut(&id) {
        on.stage = stage;
        on.said = said;
    }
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

/// How repo `id`'s move goes: `{stage, file, to, said, bytes, written}`, `written` the bytes of the
/// file being written now, or of the bundle sent so far once a move to a machine is sending. A move
/// to a machine whose whole stream has gone reads `check` while the machine imports it. `null`
/// when no move was started here since the server started.
pub(super) async fn api_move_progress(Path(id): Path<String>) -> Json<serde_json::Value> {
    let Some(on) = moves().get(&id).cloned() else {
        return Json(serde_json::Value::Null);
    };
    let written = match &on.sending {
        Some(sending) if on.stage == "send" => sending.sent.load(Ordering::Relaxed),
        _ if !on.to.is_empty() => std::fs::metadata(&on.outgoing)
            .map(|m| m.len())
            .unwrap_or(0),
        _ => {
            let file = std::path::PathBuf::from(&on.file);
            beside(&file)
                .iter()
                .chain(std::iter::once(&file))
                .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
                .max()
                .unwrap_or(0)
        }
    };
    let whole = on.sending.as_ref().is_some_and(|s| {
        use skein::machine::repo::{CANCELLED, SENDING};
        !matches!(s.state(), SENDING | CANCELLED)
    });
    let mut body = serde_json::to_value(&on).unwrap_or_default();
    if on.stage == "send" && whole {
        body["stage"] = serde_json::json!("check");
    }
    body["written"] = serde_json::json!(written);
    body["written_size"] = serde_json::json!(skein::repos::sized(written));
    body["bytes_size"] = serde_json::json!(skein::repos::sized(on.bytes));
    Json(body)
}

/// Stop the command of a move, its whole process group: asked to end, then killed if it has not
/// within [`CANCEL_GRACE`] (SKEIN-1806).
fn stop_command(id: String, pid: u32) {
    // SAFETY: kill(2) on the process group of the child this server spawned as its leader
    // (`process_group(0)`) and has not yet reaped: the move still reads a running stage, which
    // only `run_command`'s caller ends, after the reaping.
    unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGTERM) };
    std::thread::spawn(move || {
        std::thread::sleep(CANCEL_GRACE);
        let still = moves()
            .get(&id)
            .is_some_and(|m| m.pid == pid && matches!(m.stage, "stop" | "pack" | "seal"));
        if still {
            // SAFETY: as above; the stage still reads running, so the group is not yet reaped.
            unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        }
    });
}

/// **Cancel a move before the other side has answered**: by file, until the file is written; to a
/// machine, until it says the copy is there and checked. The command is stopped, the stream cut
/// short or the wait ended, what was written is removed and the repo unarchived (`follow_move`,
/// `follow_machine_move`). The machine discards what it had of a stream cut short; a whole copy it
/// may import, and that one never starts, since only the answer from here starts it. Refused after
/// that: from then on the repo's page offers Unarchive, which says what calling a move off means. A
/// move to a machine that failed before the machine had it whole is called off here and now.
pub(super) async fn api_move_cancel(Path(id): Path<String>) -> Response {
    enum Then {
        Stop(u32),
        Cut(Arc<Sending>, String),
        CallOff(String),
    }
    let then = {
        let mut all = moves();
        let Some(on) = all.get_mut(&id) else {
            return (
                StatusCode::NOT_FOUND,
                format!("{id} is not being moved here."),
            )
                .into_response();
        };
        match (on.stage, &on.sending) {
            ("stop" | "pack" | "seal", _) => {
                on.cancel = true;
                Then::Stop(on.pid)
            }
            ("send", Some(sending)) => {
                on.cancel = true;
                Then::Cut(sending.clone(), on.to.clone())
            }
            ("failed", _) if on.undelivered => Then::CallOff(on.to.clone()),
            (stage, _) => {
                return (
                    StatusCode::CONFLICT,
                    format!("The move of {id} has already ended ({stage})."),
                )
                    .into_response()
            }
        }
    };
    match then {
        Then::Stop(pid) => stop_command(id, pid),
        Then::Cut(sending, to) => {
            if !sending.cancel() {
                return (
                    StatusCode::CONFLICT,
                    format!(
                        "{to} has checked its copy of {id} and starts it, so the move goes on: it is \
                         no longer called off from here."
                    ),
                )
                    .into_response();
            }
        }
        Then::CallOff(to) => {
            let id_ = id.clone();
            let (stage, said) = tokio::task::spawn_blocking(move || {
                called_off(&id_, || {}, runs_here_again(&id_, &to))
            })
            .await
            .unwrap_or(("failed", "The move was not called off.".into()));
            if let Some(on) = moves().get_mut(&id) {
                on.stage = stage;
                on.said = said;
                on.undelivered = false;
            }
        }
    }
    Json(serde_json::json!({ "ok": true })).into_response()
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
    let recorded = skein::repos::load_repos()
        .into_iter()
        .find(|r| r.id == id)
        .and_then(|r| r.moving)
        .and_then(|m| match m.to {
            skein::repos::MoveTo::File(path) => Some(std::path::PathBuf::from(path)),
            skein::repos::MoveTo::Machine(_) => None,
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

/// Write `body` to `partial`, and move it to `path` once it is whole and on the disk. Answers its
/// size; what is refused is worded by `cut` when the body stopped, and by `unwritten` when it could
/// not be written.
///
/// The writing is on a thread of its own: a file of many GB is written and synced beside every
/// terminal the server carries (SKEIN-2080). A file that does not arrive whole leaves nothing,
/// a request that was dropped included: only [`None`] sent after its last byte says it is whole.
///
/// The file is answered open, holding its lock since before its first byte: while that is held,
/// whoever sent it is waiting here ([`abandoned_imports`]).
async fn keep_body(
    body: axum::body::Body,
    partial: std::path::PathBuf,
    path: std::path::PathBuf,
    cut: &str,
    unwritten: impl Fn(&std::path::Path, std::io::Error) -> String + Send + 'static,
) -> Result<(u64, std::fs::File), String> {
    let (send, mut chunks) = tokio::sync::mpsc::channel::<Option<axum::body::Bytes>>(16);
    let writing = tokio::task::spawn_blocking(move || {
        let mut write = || -> std::io::Result<Option<(u64, std::fs::File)>> {
            let mut out = std::fs::File::create(&partial)?;
            let _ = skein::state::locks::try_take(&out);
            let mut total = 0u64;
            while let Some(next) = chunks.blocking_recv() {
                let Some(chunk) = next else {
                    out.sync_all()?;
                    std::fs::rename(&partial, &path)?;
                    return Ok(Some((total, out)));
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
        Ok((bytes, _)) => {
            Json(serde_json::json!({ "ticket": ticket, "bytes": bytes })).into_response()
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
        let before: Vec<String> = skein::repos::reread_repos()
            .into_iter()
            .map(|r| r.id)
            .collect();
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
        let repo = skein::repos::reread_repos()
            .into_iter()
            .map(|r| r.id)
            .find(|id| !before.contains(id));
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
/// child this answers before, and the bundle streamed (`follow_machine_move`). Answers `{"to"}`;
/// `GET …/move-progress` says how it goes.
pub(super) async fn api_move_to_machine(
    Path(id): Path<String>,
    Json(req): Json<MoveToMachineReq>,
) -> Response {
    if !skein::util::valid_name(&id) {
        return (StatusCode::BAD_REQUEST, "not a repo id").into_response();
    }
    if let Some(busy) = already_moving(&id) {
        return busy;
    }
    let home = skein::config::skein_home();
    let Some(peer) = skein::machine::call::peer_named(&home, &req.machine) else {
        return (
            StatusCode::BAD_REQUEST,
            format!(
                "{} is not a machine this one is paired with. Pair it under Settings, Fleet.",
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
        let room = skein::machine::repo::RoomAsk {
            id: id_.clone(),
            boxes: plan.boxes.iter().map(|b| b.key.clone()).collect(),
            home_bytes: plan.total.bytes + caches + plan.shared.bytes + plan.memories.bytes,
            fleet_bytes: plan.boxes_total.bytes + caches,
        };
        skein::machine::repo::ask_room(&home, &peer_, &room)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    if let Err(why) = asked {
        return (StatusCode::CONFLICT, why).into_response();
    }
    let outgoing = skein::volume::outgoing_bundle(&id);
    let mut command = std::process::Command::new(skein_program());
    command
        .arg("send-repo")
        .arg(&id)
        .arg(&outgoing)
        .args(["--for-machine", &peer.name, "--now"]);
    if req.with_caches {
        command.arg("--with-caches");
    }
    let spawned = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let child = match spawned {
        Ok(child) => child,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("skein could not be run to move {id}: {e}"),
            )
                .into_response()
        }
    };
    let mut on = FileMove::new(String::new(), peer.name.clone(), child.id());
    on.outgoing = outgoing.clone();
    moves().insert(id.clone(), on);
    let to = peer.name.clone();
    std::thread::spawn(move || follow_machine_move(id, peer, outgoing, child));
    Json(serde_json::json!({ "to": to })).into_response()
}

/// Set how a move ends, or the stage it is at.
fn set_stage(id: &str, stage: &'static str, said: String, undelivered: bool) {
    if let Some(on) = moves().get_mut(id) {
        on.stage = stage;
        on.said = said;
        on.undelivered = undelivered;
    }
}

/// Follow a move to a paired machine: the command that stops and packs it, then the stream, the
/// import there, and the two codes, each recorded as the stage the dialog ticks. The bundle is
/// removed however it ends: a move whose stream did not finish is sent again from a new pack.
fn follow_machine_move(
    id: String,
    peer: skein::machine::pair::Peer,
    outgoing: std::path::PathBuf,
    child: std::process::Child,
) {
    let home = skein::config::skein_home();
    let to = peer.name.clone();
    let remove = || {
        let _ = std::fs::remove_file(&outgoing);
    };
    let (ok, out) = run_command(&id, child);
    // The command archived the repo in the list; this server's copy of it is up to a second older.
    skein::repos::reread_repos();
    if moves().get(&id).is_some_and(|m| m.cancel) {
        let (stage, said) = called_off(&id, remove, runs_here_again(&id, &to));
        return set_stage(&id, stage, said, false);
    }
    if !ok {
        remove();
        return set_stage(
            &id,
            "failed",
            format!(
                "{}\nNothing has left this machine. {id} stays archived for the move: Cancel \
                 brings it back here.",
                strip_ansi(out.trim())
            ),
            true,
        );
    }
    let sending = Arc::new(Sending::default());
    if let Some(on) = moves().get_mut(&id) {
        on.stage = "send";
        on.bytes = std::fs::metadata(&outgoing).map(|m| m.len()).unwrap_or(0);
        on.sending = Some(sending.clone());
    }
    let landed = skein::machine::repo::send_bundle(&home, &peer, &outgoing, &sending);
    remove();
    let landed = match landed {
        Ok(landed) => landed,
        Err(_) if sending.cancelled() => {
            let said = match sending.state() {
                skein::machine::repo::CALLED_OFF => runs_here_and_a_copy_may_land(&id, &to),
                _ => runs_here_again(&id, &to),
            };
            let (stage, said) = called_off(&id, || {}, said);
            return set_stage(&id, stage, said, false);
        }
        Err(why) if sending.state() == skein::machine::repo::WHOLE => {
            return set_stage(
                &id,
                "failed",
                format!(
                    "{why}\nThe whole copy went to {to}, so {id} stays archived here. If {to} \
                     has it, its import ended with a code: type it on {id}'s page here, under \
                     Move. If it does not, Unarchive on that page calls the move off."
                ),
                false,
            )
        }
        Err(why) => {
            return set_stage(
                &id,
                "failed",
                format!(
                    "Copying stopped: {why}\nNothing was started on {to}, and it kept nothing of \
                     {id}. {id} stays archived for the move: Cancel brings it back here."
                ),
                true,
            )
        }
    };
    set_stage(&id, "start", String::new(), false);
    // Recorded here first, then carried back: the order that keeps it running on one machine.
    let answer = match skein::repos::confirm_arrival(&id, &landed.code) {
        Ok(answer) => answer,
        Err(why) => {
            return set_stage(
                &id,
                "failed",
                format!(
                    "{to} imported {id} and ended with the code {}, which this machine did not \
                     accept: {why}",
                    landed.code
                ),
                false,
            )
        }
    };
    let ask = skein::machine::repo::StartAsk {
        id: id.clone(),
        answer: answer.clone(),
    };
    let said = match skein::machine::repo::ask_start(&home, &peer, &ask) {
        Ok(started) => {
            let boxes = match started.started.len() {
                0 => "None of its boxes was running here, so none was started there.".to_string(),
                _ => format!("Started there: {}.", started.started.join(", ")),
            };
            let warned = started
                .warnings
                .iter()
                .map(|w| format!("\n{w}"))
                .collect::<String>();
            format!(
                "{id} is on {to}, checked and running there. {boxes} The copy here stays, \
                 switched off.{warned}"
            )
        }
        Err(why) => format!(
            "{id} is on {to} and checked, and recorded here as moved, but {to} did not start it: \
             {why}\nOn {id}'s page there, type this code to start it: {answer}"
        ),
    };
    skein::repos::reread_repos();
    set_stage(&id, "done", said, false);
}

// ─────────────── the machine port's routes, on the machine a repo is moved to ───────────────

fn machine_refused(status: StatusCode, said: String) -> Response {
    (status, Json(serde_json::json!({ "error": said }))).into_response()
}

/// **Would this machine take the repo?** Asked by the machine it leaves before anything stops
/// there (`skein::volume::import_refusal`): the Holds repos and boxes switch, the repo or its
/// boxes already here, and the room. Answers `{"machine"}`, or 409 with the reason.
pub(super) async fn machine_repo_room(Json(ask): Json<skein::machine::repo::RoomAsk>) -> Response {
    let refused = tokio::task::spawn_blocking(move || {
        for said in abandoned_imports() {
            eprintln!("skein-server: {said}");
        }
        skein::repos::reread_repos();
        skein::volume::import_refusal(&ask.id, &ask.boxes, ask.home_bytes, ask.fleet_bytes)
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

/// **Whether a repo is being taken in here now**, which the machine that sent one asks while it
/// waits: `{"importing"}`. A server started again is taking in none.
pub(super) async fn machine_repo_importing() -> Response {
    let importing = IMPORTING.load(Ordering::SeqCst) > 0;
    Json(serde_json::json!({ "importing": importing })).into_response()
}

/// **A repo's bundle, streamed from the machine it leaves**: written under skein's home as it
/// arrives, and imported once it is whole, as `skein receive-repo` does. A stream cut short, which
/// is what Cancel there makes, is discarded with nothing imported. The bundle is removed however
/// the import ends, so nothing can rerun it: an import that fails takes back what it placed and its
/// receipt (`skein::volume::receive_repo_once`, SKEIN-1833), and the next move is taken. Answers
/// `skein::machine::repo::Landed`.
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
    let held = match kept {
        Ok((_, held)) => held,
        Err(why) => return machine_refused(StatusCode::BAD_REQUEST, why),
    };
    let imported = tokio::task::spawn_blocking(move || {
        let (_held, _importing) = (held, importing);
        let before: Vec<String> = skein::repos::reread_repos()
            .into_iter()
            .map(|r| r.id)
            .collect();
        let said = skein::volume::receive_repo_once(&path.to_string_lossy());
        let _ = std::fs::remove_file(&path);
        let said = said?;
        // The repo the import brought: the row now here that was not before, waiting to start.
        let row = skein::repos::reread_repos()
            .into_iter()
            .find(|r| r.arrival.is_some() && !before.contains(&r.id))
            .ok_or_else(|| "the import ended without a repo waiting to start".to_string())?;
        let bundle = row
            .arrival
            .as_ref()
            .map(|a| a.bundle.clone())
            .unwrap_or_default();
        Ok::<_, String>(skein::machine::repo::Landed {
            repo: row.id,
            code: skein::repos::arrival_code(&bundle),
            said,
        })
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
/// do. Answers `skein::machine::repo::Started`.
pub(super) async fn machine_repo_start(
    Json(ask): Json<skein::machine::repo::StartAsk>,
) -> Response {
    let started = tokio::task::spawn_blocking(move || {
        skein::sandbox::start_arrived_repo(&ask.id, &ask.answer)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    match started {
        Ok(arrived) => Json(skein::machine::repo::Started {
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
        let rt = tokio::runtime::Runtime::new().unwrap();
        let says = || -> serde_json::Value {
            rt.block_on(async {
                let body = machine_repo_importing().await.into_body();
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

    /// **A move ends when its command does**, not when the last process holding its error stream
    /// lets go (SKEIN-1806): a command that left something running with its pipes, as a stop or a
    /// git it ran can, does not hold Cancel up. Broken by: reading the error stream to its end
    /// before waiting for the command, which waits out the `sleep`.
    #[test]
    fn a_move_ends_when_its_command_does() {
        let id = "ends-with-its-command";
        moves().insert(id.into(), FileMove::new(String::new(), String::new(), 0));
        let child = spawned("echo 'skein: packing x' >&2; (sleep 30) & exit 3");
        let began = std::time::Instant::now();
        let (ok, _) = run_command(id, child);
        assert!(!ok, "a command that failed read as done");
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "the move waited {:?} for a process the command left behind",
            began.elapsed()
        );
        assert_eq!(moves().get(id).map(|m| m.stage), Some("pack"));
        moves().remove(id);
    }

    /// **Cancel stops the whole command, and kills what will not stop** (SKEIN-1806): the group is
    /// asked to end, and killed after [`CANCEL_GRACE`] if it has not. Broken by: signalling the
    /// command's pid alone (the child it started goes on), or no kill after the grace (the command
    /// that ignores the signal goes on).
    #[test]
    fn cancel_stops_the_whole_command_and_kills_what_will_not_stop() {
        let id = "stopped-whole";
        // It says when its traps are set and its child started, so the signal does not arrive
        // before them and end it the ordinary way.
        let ready = std::env::temp_dir().join(format!("skein-stop-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&ready);
        let child = spawned(&format!(
            "trap '' TERM; sleep 60 & touch '{}'; wait",
            ready.display()
        ));
        let pid = child.id();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the command never started"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_file(&ready);
        let mut on = FileMove::new(String::new(), String::new(), pid);
        on.stage = "pack";
        moves().insert(id.into(), on);
        let began = std::time::Instant::now();
        stop_command(id.into(), pid);
        let (_, _) = run_command(id, child);
        let took = began.elapsed();
        moves().remove(id);
        assert!(
            took < CANCEL_GRACE + Duration::from_secs(5),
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
}

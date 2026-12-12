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
//! Streaming straight to a paired machine is not here: it needs the machine port to carry a file,
//! which it does not yet. The dialog lists the paired machines and says so.

use super::*;
use std::collections::HashMap as Map;
use std::io::BufRead;
use std::process::Stdio;
use std::sync::Mutex;

/// The `skein` beside this server, the build that matches it, or the one on `$PATH`.
fn skein_program() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("skein")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "skein".into())
}

/// A move by file in flight or just ended, by repo id. In memory: a server restarted mid-move
/// leaves the repo archived with its move recorded, which its page shows and Unarchive calls off.
#[derive(Clone, serde::Serialize)]
struct FileMove {
    /// `stop`, `pack`, `seal`, then `done`, `failed` or `cancelled`.
    stage: &'static str,
    /// The sealed file, by its path here.
    file: String,
    /// What the command said at the end, or why it failed or what Cancel did.
    said: String,
    /// Set by Cancel; the stage becomes `cancelled` once the command has ended.
    #[serde(skip)]
    cancel: bool,
    #[serde(skip)]
    pid: u32,
}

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
    if let Some(on) = moves().get(&id) {
        if matches!(on.stage, "stop" | "pack" | "seal") {
            return (
                StatusCode::CONFLICT,
                format!("{id} is already being moved."),
            )
                .into_response();
        }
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
        .args(["--seal", "--passphrase-fd", "0"]);
    if req.with_caches {
        command.arg("--with-caches");
    }
    let spawned = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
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
        FileMove {
            stage: "stop",
            file: shown.clone(),
            said: String::new(),
            cancel: false,
            pid: child.id(),
        },
    );
    std::thread::spawn(move || follow_move(id, file, child));
    Json(serde_json::json!({ "file": shown })).into_response()
}

/// Read the command's progress off its error stream until it ends, then record how it ended. A
/// move cancelled is called off: the files beside the sealed one and the sealed one go, and the
/// repo is unarchived, which also clears its move.
fn follow_move(id: String, file: std::path::PathBuf, mut child: std::process::Child) {
    let mut out = String::new();
    if let Some(stdout) = child.stdout.take() {
        // Its report is short and comes at the end; read it on its own thread so neither pipe fills.
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::BufReader::new(stdout).read_to_string(&mut text);
            text
        });
        let mut errors = Vec::new();
        if let Some(stderr) = child.stderr.take() {
            for line in std::io::BufReader::new(stderr)
                .lines()
                .map_while(Result::ok)
            {
                let stage = if line.contains("packing ") {
                    Some("pack")
                } else if line.contains("sealing ") {
                    Some("seal")
                } else {
                    None
                };
                match stage {
                    Some(stage) => {
                        if let Some(on) = moves().get_mut(&id) {
                            on.stage = stage;
                        }
                    }
                    None if !line.contains("stopping ") => errors.push(line),
                    None => {}
                }
            }
        }
        out = reader.join().unwrap_or_default();
        out.push_str(&errors.join("\n"));
    }
    let ok = child.wait().is_ok_and(|s| s.success());
    // The command archived the repo in the list; this server's copy of it is up to a second older.
    skein::repos::reread_repos();
    let cancelled = moves().get(&id).is_some_and(|m| m.cancel);
    let (stage, said) = if cancelled {
        for path in beside(&file) {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_file(&file);
        match skein::repos::set_archived(&id, false) {
            Ok(_) => (
                "cancelled",
                format!(
                    "{id} is back here, and no file was kept. Its boxes are stopped: start each \
                     from its page."
                ),
            ),
            Err(why) => (
                "cancelled",
                format!("The move was stopped, but {id} is still archived: {why}"),
            ),
        }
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

/// How repo `id`'s move by file goes: `{stage, file, said, written}`, `written` the bytes of the
/// file being written now. `null` when no move by file was started here since the server started.
pub(super) async fn api_move_progress(Path(id): Path<String>) -> Json<serde_json::Value> {
    let Some(on) = moves().get(&id).cloned() else {
        return Json(serde_json::Value::Null);
    };
    let file = std::path::PathBuf::from(&on.file);
    let written = beside(&file)
        .iter()
        .chain(std::iter::once(&file))
        .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
        .max()
        .unwrap_or(0);
    let mut body = serde_json::to_value(&on).unwrap_or_default();
    body["written"] = serde_json::json!(written);
    body["written_size"] = serde_json::json!(skein::repos::sized(written));
    Json(body)
}

/// **Cancel a move by file before its file is whole**: the command is stopped, what it wrote is
/// removed and the repo unarchived (`follow_move`). Refused once the file is written: from then on
/// the repo's page offers Unarchive, which says what calling a move off means.
pub(super) async fn api_move_cancel(Path(id): Path<String>) -> Response {
    let pid = {
        let mut all = moves();
        let Some(on) = all.get_mut(&id) else {
            return (
                StatusCode::NOT_FOUND,
                format!("{id} is not being moved by file here."),
            )
                .into_response();
        };
        if !matches!(on.stage, "stop" | "pack" | "seal") {
            return (
                StatusCode::CONFLICT,
                format!("The move of {id} has already ended ({}).", on.stage),
            )
                .into_response();
        }
        on.cancel = true;
        on.pid
    };
    // SAFETY: kill(2) on the child this server spawned and has not yet reaped (`follow_move`
    // waits for it), so the pid is still that child's.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    Json(serde_json::json!({ "ok": true })).into_response()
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
    Ok(skein::config::skein_home()
        .join(".skein-import-files")
        .join(format!("{ticket}.sealed")))
}

/// Imports a day old or more, which a dialog closed without saying so left behind.
fn sweep_imports() {
    let dir = skein::config::skein_home().join(".skein-import-files");
    let day = Duration::from_secs(24 * 3600);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > day);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// **Receive a sealed file to import**, its bytes the body: `POST /api/repo-imports`. Streamed to
/// disk and answered with `{"ticket"}`, which `POST /api/repo-imports/:ticket` opens with the
/// passphrase. Nothing is read from it here.
pub(super) async fn api_receive_import(body: axum::body::Body) -> Response {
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
    sweep_imports();
    let partial = path.with_extension("partial");
    let wrote: Result<u64, String> = async {
        std::fs::create_dir_all(path.parent().unwrap_or(&path))
            .map_err(|e| format!("creating the import folder: {e}"))?;
        let mut out = std::fs::File::create(&partial)
            .map_err(|e| format!("creating {}: {e}", partial.display()))?;
        let mut total = 0u64;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("the file stopped arriving: {e}"))?;
            out.write_all(&chunk)
                .map_err(|e| format!("writing {}: {e}", partial.display()))?;
            total += chunk.len() as u64;
        }
        out.sync_all()
            .map_err(|e| format!("writing {}: {e}", partial.display()))?;
        std::fs::rename(&partial, &path).map_err(|e| format!("placing the file: {e}"))?;
        Ok(total)
    }
    .await;
    match wrote {
        Ok(bytes) => Json(serde_json::json!({ "ticket": ticket, "bytes": bytes })).into_response(),
        Err(why) => {
            let _ = std::fs::remove_file(&partial);
            (StatusCode::BAD_REQUEST, why).into_response()
        }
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

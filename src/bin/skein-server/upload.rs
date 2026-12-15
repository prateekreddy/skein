//! Uploads into a box: the route, the stall clock that ends a stalled one, and the sink that
//! writes the stream through a crossing and takes the whole write down when it is abandoned.

use super::*;

/// Receive one attachment — pasted, dropped, or picked — and stream it into the box, returning its
/// in-box path for the agent to reference. The agent lives in the microVM: it can't see the user's
/// clipboard or filesystem, so this is the only bridge from "a file on my laptop" to "a path the
/// agent can open". Any type: image, PDF, video, archive, source file.
///
/// Raw body (not multipart) so the bytes go straight from the socket to `sbx exec -i … cat >` with no
/// buffering — a 2 GB video costs the host no memory. `X-Skein-Name` carries the file's name
/// (percent-encoded; may include a relative dir when a folder is dropped) and `X-Skein-Drop` groups
/// every file of one drop into a single `/tmp/skein-drop-<batch>/` tree.
/// It answers with its **own clock** beside the path, and that is not telemetry — it is the one
/// thing that tells the two halves of a slow attach apart (SKEIN-269). The browser can measure only
/// click-to-answer, which counts the time a request spent queued in the browser's own connection
/// pool *before* it was ever sent; `ms.total` counts from this handler starting. A big wait with a
/// small `total` happened before the request reached skein; a `total` that fills the wait is the
/// box. Guessing between those two, from five drop directories and no numbers, is exactly what this
/// endpoint left the reader to do.
///
/// The phases are named rather than summed because they fail differently: `chose` is the round trip
/// that picks the channel, `body` is the transfer, `verdict` is waiting for the box to say the file
/// is written.
pub(super) async fn api_upload(
    Path(name): Path<String>,
    headers: axum::http::HeaderMap,
    body: axum::body::Body,
) -> Json<serde_json::Value> {
    let mut clock = UploadClock::start();
    // Minted where it enters, so the write's argv cannot be built for a name that is not a box's
    // (SKEIN-1844). Refused in the shape every other answer here has.
    let Some(name) = skein::util::Name::new(&name) else {
        let error = skein::util::box_name_refusal(&name);
        return serde_json::json!({ "ok": false, "error": error, "ms": clock.ms() }).into();
    };
    let streamed = stream_upload(&name, &headers, body, &mut clock).await;
    // Whatever `Act::Upload` declares, settled however the write ended — today nothing, and the
    // declaration says why (SKEIN-1887).
    skein::fleet::settle(skein::act::Act::Upload);
    match streamed {
        Ok(path) => serde_json::json!({ "ok": true, "path": path, "ms": clock.ms() }).into(),
        // The timings ride the failure too: a refusal after eight minutes and one after eight
        // milliseconds are different bugs, and an `error` alone reports them identically.
        Err(e) => serde_json::json!({ "ok": false, "error": e, "ms": clock.ms() }).into(),
    }
}

/// Receive one file of a folder a repo is to be started from (SKEIN-1660): `POST
/// /api/repo-folders/:ticket`, the file's path inside the folder percent-encoded in
/// `x-skein-name`, its bytes the body. The page sends the folder a file at a time under a ticket
/// of its own making, then adds the repo with `{"local": {"start": "folder", "upload": ticket}}`.
///
/// Kept under skein's own home, where no box reads (`skein::repos::begin_folder_upload`, which
/// also refuses a path that is not inside the folder), streamed to disk, and written outside
/// the folder and moved in when whole, so a file cut short is never taken for a whole one. A
/// ticket takes `FOLDER_MAX_FILES` files and `FOLDER_MAX_BYTES` bytes in all and refuses the
/// rest as the bytes go past, and a file that starts with `#!` is made executable, a browser
/// sending no modes (SKEIN-1673).
pub(super) async fn api_upload_repo_folder(
    Path(ticket): Path<String>,
    headers: axum::http::HeaderMap,
    body: axum::body::Body,
) -> Response {
    let rel = skein::util::pct_decode(
        headers
            .get("x-skein-name")
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
    );
    let mut upload = match skein::repos::begin_folder_upload(&ticket, &rel) {
        Ok(upload) => upload,
        Err(why) => return (StatusCode::BAD_REQUEST, why).into_response(),
    };
    // Written with `std::fs`, a chunk at a time between awaits: the server is built without
    // tokio's file half, and each write is a few kilobytes to a local disk. A request that ends
    // early drops `upload`, which removes what it had written.
    let wrote: Result<u64, String> = async move {
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("upload interrupted: {e}"))?;
            upload.write(&chunk)?;
        }
        upload.finish()
    }
    .await;
    match wrote {
        Ok(bytes) => Json(serde_json::json!({ "ok": true, "bytes": bytes })).into_response(),
        Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
    }
}

/// Forget a folder the add dialog gave up on, at once: `DELETE /api/repo-folders/:ticket`, sent
/// when the dialog is closed or another folder is chosen before a repo was made from it
/// (SKEIN-1690). 409 while an add reads the ticket or a file of it still arrives, which keeps it;
/// the 24-hour sweep (`repos::sweep_folder_uploads`) is still what removes a ticket nobody forgets.
pub(super) async fn api_forget_repo_folder(Path(ticket): Path<String>) -> Response {
    let ticket_ = ticket.clone();
    match tokio::task::spawn_blocking(move || skein::repos::forget_folder_upload(&ticket_)).await {
        Ok(Ok(())) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(Err(why)) if skein::repos::folder_upload_dir(&ticket).is_err() => {
            (StatusCode::BAD_REQUEST, why).into_response()
        }
        Ok(Err(why)) => (StatusCode::CONFLICT, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// What an upload spent, phase by phase, on the host's clock.
///
/// Kept by the caller and filled in as the phases end, so a failure still carries the phases that
/// completed — a struct built at the end would have nothing to say about the upload that did not
/// reach one.
struct UploadClock {
    began: std::time::Instant,
    at: std::time::Instant,
    chose: u128,
    body: u128,
    verdict: u128,
}

impl UploadClock {
    fn start() -> Self {
        let now = std::time::Instant::now();
        Self {
            began: now,
            at: now,
            chose: 0,
            body: 0,
            verdict: 0,
        }
    }
    /// End the phase that was running and start the next. Returns the millis it took.
    fn lap(&mut self) -> u128 {
        let now = std::time::Instant::now();
        let ms = now.duration_since(self.at).as_millis();
        self.at = now;
        ms
    }
    fn ms(&self) -> serde_json::Value {
        serde_json::json!({
            "chose": self.chose,
            "body": self.body,
            "verdict": self.verdict,
            "total": self.began.elapsed().as_millis(),
        })
    }
}

/// Per-attachment ceiling. Streaming means the *host* never buffers the upload, but the box's /tmp is
/// finite — this keeps a runaway (or fat-fingered) upload from filling the sandbox's disk.
const UPLOAD_CAP: u64 = 2 * 1024 * 1024 * 1024;

/// The stall budget as the reader would say it. Seconds read better and are what the deadline is
/// set in — but a test shortens it to milliseconds, and "nothing moved for 0s" is a sentence that
/// says the deadline is broken rather than that it fired.
fn stall_word() -> String {
    say_stall(upload_stall())
}

/// [`stall_word`] for a deadline that was handed in rather than read from the environment.
fn say_stall(d: Duration) -> String {
    match d.as_secs() {
        0 => format!("{}ms", d.as_millis()),
        n => format!("{n}s"),
    }
}

/// How long any one step of an upload may make **no progress** before it is a stall and says so.
///
/// It bounds **silence**, not the transfer: a `cat` that has stopped consuming, or a child that
/// will not exit. There used to be a whole-transfer budget beside it — an hour, because a 900 MB
/// video over a slow link legitimately takes most of one — and it went with the agent, which was
/// the only path that could be waiting on a socket rather than on a pipe. The two were one number
/// once, and under one number those are the same picture:
/// SKEIN-269's five uploads sat for minutes and the reader was told nothing, because nothing on
/// either side of the wire distinguished "still coming" from "never coming".
///
/// A minute rather than seconds, because the thing on the other end may be legitimately busy, and
/// waiting is only wrong when nothing is moving.
///
/// A function and not a `const` so `$SKEIN_UPLOAD_STALL_MS` can shorten it, which is what lets a
/// test drive a real stall against a real box in under a second instead of waiting a minute for the
/// deadline it is checking. Same shape as `knock::grace`; a value that does not parse, or is zero,
/// is the default rather than an error, because a mistyped knob must not disable a deadline.
fn upload_stall() -> Duration {
    let asked = std::env::var("SKEIN_UPLOAD_STALL_MS").ok();
    match asked.and_then(|v| v.trim().parse::<u64>().ok()) {
        Some(ms) if ms > 0 => Duration::from_millis(ms),
        _ => Duration::from_secs(60),
    }
}

/// Where an upload's bytes go: a streamed write into the box.
///
/// **One channel, where there used to be two.** The other was the in-sandbox agent's connection,
/// chosen for a declared length under a cap; it existed because the spawned path crossed a
/// host-to-guest hop that could stall, and the agent was the thing built to survive that. The hop
/// and the agent are gone (SKEIN-521), and this is the path that never had a ceiling: it streams
/// from a pipe, so neither this process nor the box holds the whole file.
struct Sink {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
}

impl Sink {
    /// Start the write, and hold the pipe into it.
    ///
    /// **A function rather than four lines inside [`stream_upload`]** so that a test can drive a
    /// real [`Self::abandon`] against the spawn production uses. The alternative is a test that
    /// builds its own `Command`, which would be asserting on its own stdio and its own process
    /// group — green whatever this function does.
    fn open(argv: &[String]) -> Result<Sink, String> {
        let mut child = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            // So that giving up on it is giving up on it. `Sink::finish` stops waiting after
            // `upload_stall()`, and without this the abandoned child would go on running — still
            // holding the box's end of a file nobody is going to be told about, and still costing a
            // process per attempt, which the reader's five retries would have made five
            // (SKEIN-269).
            .kill_on_drop(true)
            // Its own process group, which is what makes [`Sink::abandon`] end the WRITE rather
            // than the process this side holds a handle on. Nothing here is a leaf program: the
            // argv is a crossing into the box, and the shell it lands in is `dash`, which FORKS a
            // `-c` command rather than exec'ing it — so the `cat` taking the upload is already a
            // grandchild. `kill_on_drop` and `Child::kill` both reach the pid and only the pid, so
            // an abandoned upload used to leave that `cat` holding the box's end of a half-written
            // file, with `ppid` 1 and nothing that would reap it (SKEIN-912, SKEIN-916).
            //
            // **The trade-off `skein::util::run_bounded` states does not arrive here**, and that
            // is a property of this process rather than a claim about groups: a `skein-server` is
            // not attached to a terminal and `main` says why it installs no `SIGINT` handler, so
            // there is no Ctrl-C for this child to have stopped receiving. What ends it is the
            // deadline, and now the deadline ends all of it.
            .process_group(0)
            .spawn()
            .map_err(|e| format!("the write into the box could not be started: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin pipe")?;
        Ok(Sink { child, stdin })
    }

    async fn push(&mut self, chunk: &[u8]) -> Result<(), String> {
        use tokio::io::AsyncWriteExt as _;
        // Bounded, where it used to be unbounded: stdin is a pipe into a process that may have
        // stopped reading, and an `await` on that with no deadline parks this request for as long
        // as the process lives. The agent path had an hour; this one had nothing at all, which is
        // the worse half of SKEIN-269's host side.
        match tokio::time::timeout(upload_stall(), self.stdin.write_all(chunk)).await {
            Ok(r) => r.map_err(|e| format!("writing file to box: {e}")),
            Err(_) => Err(format!(
                "the box stopped taking the file — nothing moved for {}",
                stall_word()
            )),
        }
    }

    async fn finish(self) -> Result<(), String> {
        self.finish_within(upload_stall()).await
    }

    /// [`Self::finish`] with the deadline passed in, so a test can wait for one without writing
    /// `$SKEIN_UPLOAD_STALL_MS` into a process every other test shares.
    ///
    /// **It keeps the child until the deadline has been answered** (SKEIN-924). It used to hand the
    /// child to `wait_with_output`, which consumes it: when `timeout` then dropped that future the
    /// `Child` went with it and `kill_on_drop` reached the crossing alone, leaving the `cat` under
    /// it holding the box's end of a file the reader had just been told never arrived. Signalling
    /// the group from the `Err` arm was not possible either, because by then the child was already
    /// being reaped in tokio's orphan queue and its pid could be anybody's. So the wait borrows the
    /// child instead, and the elapsed arm ends the group through [`Self::end_group`] while the
    /// leader is still unreaped — the same order [`Self::abandon`] keeps.
    ///
    /// **No return can skip that** (SKEIN-1824). The child is held by a [`Writing`] for the whole
    /// wait, and dropping one ends the group of a write nobody saw exit. Only the deadline used to
    /// end it: a `wait` that itself failed returned through `?` with the leader still unreaped,
    /// `kill_on_drop` reached the crossing alone, and the `cat` under it outlived the upload while
    /// [`stream_upload`] removed the file it was writing.
    ///
    /// `stderr` is drained on a task of its own because that is what `wait_with_output` was buying:
    /// a crossing that writes more than a pipe holds (~64KB) and is never read would block, and a
    /// blocked child never exits. It is only the verdict's wording, so it is read under a deadline
    /// of its own and never decides the verdict: a descendant still holding the pipe after the
    /// crossing exited would otherwise hold the request open on a sentence.
    async fn finish_within(self, stall: Duration) -> Result<(), String> {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        // The verdict below is a moment away or is never coming: the body is already through and
        // `cat` exits on EOF. So it waits the stall budget rather than a whole-transfer one — a
        // write that will not exit used to hold the request with no deadline at all, and the reader
        // saw "uploading…" for as long as that lasted (SKEIN-269).
        let Sink { child, stdin } = self;
        let mut writing = Writing(child);
        let mut stdin = stdin;
        stdin.shutdown().await.ok();
        drop(stdin); // EOF for `cat`
        let stderr = writing.0.stderr.take();
        let drain = tokio::spawn(async move {
            let mut said = Vec::new();
            if let Some(mut stderr) = stderr {
                let _ = stderr.read_to_end(&mut said).await;
            }
            said
        });
        // The leader's exit is watched WITHOUT reaping it, so a write that failed can have its
        // group ended while the leader's pid still names it — see [`exited_unreaped`]. Only then
        // is the leader reaped, which is a moment's work because it has already exited.
        let waited = async {
            if exited_unreaped(&writing.0).await == Some(false) {
                signal_group(&writing.0);
            }
            writing.0.wait().await
        };
        let status = match tokio::time::timeout(stall, waited).await {
            Ok(Ok(status)) => status,
            // The leader is unreaped and its group may still be writing; `writing` ends it on the
            // way out, as it does on every return below.
            Ok(Err(e)) => {
                drain.abort();
                return Err(format!("the write into the box failed: {e}"));
            }
            Err(_) => {
                drain.abort();
                // Here rather than left to the drop, so the leader is reaped before the answer
                // goes back instead of whenever tokio next sweeps its orphans.
                Self::end_group(&mut writing.0).await;
                return Err(format!(
                    "the box never confirmed the file — the write did not finish within {}",
                    say_stall(stall)
                ));
            }
        };
        if status.success() {
            drain.abort();
            return Ok(());
        }
        let said = tokio::time::timeout(stall, drain)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        Err(format!(
            "the write into the box failed: {}",
            String::from_utf8_lossy(&said).trim()
        ))
    }

    /// Give up, leaving nothing running. The partial file is removed by the caller either way.
    ///
    /// **The group, not the pid.** `Child::kill` signals the process this side recorded, which is
    /// the crossing and not the `cat` under it — see the `process_group(0)` on the spawn. The
    /// negative `kill` here is the same move `skein::util::end_group` makes for the blocking
    /// sites, written out because that one takes a `std::process::Child` and this is a tokio one;
    /// the `kill().await` after it is what reaps the leader, so an abandoned upload leaves no
    /// zombie either.
    async fn abandon(self) {
        let Sink { mut child, stdin } = self;
        drop(stdin);
        Self::end_group(&mut child).await;
    }

    /// End the write's whole process group, then reap its leader. Shared by [`Self::abandon`] and
    /// [`Self::finish_within`]'s deadline, which are the two ways this side gives up on a write.
    async fn end_group(child: &mut tokio::process::Child) {
        signal_group(child);
        let _ = child.kill().await;
    }
}

/// `SIGKILL` to the whole process group `child` leads, if `child` is still unreaped. Nothing is
/// waited for: [`Sink::end_group`] reaps after it, and a [`Writing`] dropped without an `await`
/// leaves the leader to `kill_on_drop` and tokio's orphan reaping.
fn signal_group(child: &tokio::process::Child) {
    // `id()` is `Some` only while the child is unreaped, and an unreaped pid cannot have been
    // handed to anybody else — so the group named here is this child's own and can be no
    // stranger's. That is the same invariant `skein::util::end_group`'s SAFETY note states.
    if let Some(pid) = child.id() {
        // SAFETY: `kill` has no memory effects, and `-pid` names the group led by a child this
        // process spawned with `process_group(0)` and has not reaped. A failure means the group is
        // already empty, which is the outcome being asked for.
        unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
    }
}

/// Wait for the write's leader to exit, **without reaping it**, and say whether it exited 0.
///
/// `None` means the exit could not be watched this way — no pidfd (a kernel before 5.3, or no fd
/// to spare), or a runtime without an IO driver — and the caller falls back to tokio's own wait,
/// which reaps. That fallback is the behaviour before SKEIN-1829: a failed write's group is then
/// left alone rather than signalled after its leader's pid is given back.
///
/// **Why this exists** (SKEIN-1829). A write that exits non-zero can leave descendants in its
/// group, still holding the box's end of a file [`stream_upload`] is about to remove. Ending them
/// takes a `kill(-pid)`, and that is only safe while the leader is unreaped: a reaped pid can be
/// handed to a new process, which can make itself a group leader, and the kill would then reach a
/// stranger. tokio's `Child::wait` reaps in the same step that reports the status, so there is no
/// moment between "it failed" and "its pid is free" to signal in. This makes that moment.
///
/// **Why nothing reaps the leader underneath it.** A zombie leaves only when somebody waits on it,
/// and in this process the only waiters on this pid are tokio's — every other wait in `src/` names
/// its own child, and nothing sets `SIGCHLD` to ignored, which would have the kernel reap on exit.
/// tokio reaps a `Child` in two places only: polling that `Child`'s own `wait`/`try_wait`, which
/// is a `waitpid` on its pid, and its orphan queue, which holds only children that were DROPPED
/// unreaped. While this future runs, the caller holds the `Child` and is not polling it, so
/// neither can happen; tokio's `SIGCHLD` handling wakes waiters and sweeps orphans, and reaps
/// nothing else. The pidfd and the `waitid` below both carry `WNOWAIT` semantics — a pidfd turns
/// readable when the process exits and reaps nothing, and `WNOWAIT` leaves the zombie waitable —
/// so the pid is still this child's when the caller signals its group and then calls `wait`.
///
/// The pidfd itself is opened while `id()` is `Some`, so the pid it names is this child's and no
/// other process's, for the same reason.
#[cfg(target_os = "linux")]
async fn exited_unreaped(child: &tokio::process::Child) -> Option<bool> {
    use std::os::fd::{FromRawFd as _, OwnedFd};
    let pid = child.id()? as libc::pid_t;
    // SAFETY: `pidfd_open` has no memory effects; it returns a new fd this process owns, or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, libc::PIDFD_NONBLOCK) };
    if fd < 0 {
        return None;
    }
    // SAFETY: `fd` was just returned by `pidfd_open`, is open, and nothing else owns it.
    let pidfd = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
    let pidfd =
        tokio::io::unix::AsyncFd::with_interest(pidfd, tokio::io::Interest::READABLE).ok()?;
    loop {
        let mut ready = pidfd.readable().await.ok()?;
        // SAFETY: a zeroed `siginfo_t` is a valid value of it (plain integers and padding).
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: `waitid` writes only `info`, a live local. `WNOWAIT` leaves the child waitable,
        // so this reaps nothing; `WNOHANG` makes a readiness that was spurious answer at once.
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if r != 0 {
            return None;
        }
        // SAFETY: `waitid` filled `info` for a `SIGCHLD`-kind state change, so `si_pid` and
        // `si_status` are the fields it wrote; a zero `si_pid` means no change was reported.
        if unsafe { info.si_pid() } == 0 {
            ready.clear_ready();
            continue;
        }
        return Some(info.si_code == libc::CLD_EXITED && unsafe { info.si_status() } == 0);
    }
}

/// No pidfd off Linux, so the caller always takes tokio's reaping wait there.
#[cfg(not(target_os = "linux"))]
async fn exited_unreaped(_child: &tokio::process::Child) -> Option<bool> {
    None
}

/// The write [`Sink::finish_within`] is waiting on, whose group is ended when this is dropped.
///
/// A guard rather than a call in each error arm, because the arm that lacked one was the bug
/// (SKEIN-1824): a return added later cannot leave the group running either. A write seen to exit
/// has been reaped, so `id()` is `None` and the drop signals nothing — the group is not named
/// after its leader's pid has been given back. A write that exited non-zero is not this guard's to
/// cover: [`Sink::finish_within`] ends its group before reaping it (SKEIN-1829).
struct Writing(tokio::process::Child);

impl Drop for Writing {
    fn drop(&mut self) {
        signal_group(&self.0);
    }
}

async fn stream_upload(
    name: &skein::util::Name,
    headers: &axum::http::HeaderMap,
    body: axum::body::Body,
    clock: &mut UploadClock,
) -> Result<String, String> {
    let hdr = |k: &'static str| {
        headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let batch = hdr("x-skein-drop");
    let mut rel = skein::util::pct_decode(&hdr("x-skein-name"));
    if rel.trim().is_empty() {
        // A clipboard paste often has no filename. Name it from the content type so the suffix still
        // says what it is (an agent keys off `.png` to treat it as an image).
        let ext = hdr("content-type")
            .split(';')
            .next()
            .unwrap_or("")
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string();
        let ext = if ext.is_empty() { "bin".into() } else { ext };
        rel = format!("paste.{ext}");
    }
    let (dir, path) = skein::sandbox::drop_dest(&batch, &rel)?;

    // There is no channel to choose any more: one write, streamed. The choice used to be made here
    // — before a single byte was read, on the DECLARED length rather than the real one, because an
    // upload is read off a network socket exactly once and by the time the truth is known there is
    // no second copy to fall back with. With one channel that ordering has nothing left to decide.
    //
    // The argv carries its own program: where the box lives decides that too.
    let argv = skein::sandbox::box_write_argv(name, &dir, &path)?;
    let mut sink = Sink::open(&argv)?;
    // The channel is chosen; everything above is `chose`. It is its own phase because it is the one
    // that happens before a byte of the body is read, and therefore the one a reader watching an
    // upload bar would see as nothing happening at all.
    clock.chose = clock.lap();
    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;
    // Collect the failure instead of returning from inside the loop: the partial file has to be
    // cleaned up on the way out. An over-cap upload is exactly the case that would otherwise leave
    // gigabytes of junk in the box's /tmp — the thing the cap exists to prevent.
    let mut failed: Option<String> = None;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                failed = Some(format!("upload interrupted: {e}"));
                break;
            }
        };
        total += chunk.len() as u64;
        if total > UPLOAD_CAP {
            failed = Some(format!("too large (cap {} MB)", UPLOAD_CAP / (1024 * 1024)));
            break;
        }
        if let Err(e) = sink.push(&chunk).await {
            failed = Some(e);
            break;
        }
    }
    clock.body = clock.lap();
    if let Some(e) = failed {
        sink.abandon().await;
        discard_partial(name, &path).await;
        return Err(e);
    }
    let said = sink.finish().await;
    clock.verdict = clock.lap();
    // Every byte went in and the box never said the file is written — a write that would not exit,
    // or one that failed (a full disk). What is at `path` is then whatever got there, and it is
    // removed exactly as the body loop's failure removes it (SKEIN-319). No `abandon` first:
    // `finish` has consumed the sink, and its deadline has already ended the write's group.
    if let Err(e) = said {
        discard_partial(name, &path).await;
        return Err(e);
    }
    Ok(path)
}

/// Best-effort removal of a half-written attachment, so a failed upload leaves nothing for the agent
/// to mistake for the real file. Bounded: a wedged box must not hold the response open.
async fn discard_partial(name: &skein::util::Name, path: &str) {
    let inner = format!("rm -f {}", skein::util::sh_quote(path));
    // Through the placement, like the write it is undoing — `sbx exec <box>` names no sandbox in the
    // fleet, so the cleanup would fail exactly when the upload it is cleaning up did. And through
    // the agent when there is one, for the same reason: the moment a half-written file most needs
    // removing is the moment a fresh `sbx exec` is least likely to come back.
    let name = name.clone();
    let _ = tokio::task::spawn_blocking(move || {
        skein::place::place_of(&name).map(|place| place.exec(&inner, Duration::from_secs(10)))
    })
    .await;
}

/// **An abandoned upload ends the write, not only the process the server holds a handle on.**
///
/// The fourth of the four sites SKEIN-916 names. `Sink::abandon` ran `child.kill().await`, which
/// reaches the crossing and not the `cat` under it — and `kill_on_drop(true)`, which looks like the
/// belt to that braces, reaches exactly the same pid. So a reader whose upload failed over (five
/// retries is the shape SKEIN-269 measured) left five writes holding five half-written files inside
/// the box, each with `ppid` 1 and nothing that would reap it.
#[cfg(test)]
mod upload_deadline {
    use super::*;

    /// **This process's own copy of `place::grouptest`**, and the duplication is a process boundary
    /// rather than an oversight: that module is `#[cfg(test)]` inside the LIBRARY, so it exists in
    /// the library's test binary and in no other — a binary target linking `skein` cannot see it.
    /// The rule it encodes is written out there; what is repeated here is the mechanism.
    struct Escapee {
        token: String,
        pidfile: std::path::PathBuf,
    }

    impl Escapee {
        fn new(dir: &std::path::Path) -> Escapee {
            Escapee {
                // A `sleep` duration, and therefore a name in the grandchild's own argv. This
                // process's pid is in it, so the scan below can match nothing a neighbouring suite
                // started — and a per-fixture serial after it, fixed-width so no token is a prefix
                // of another, because the tests here are threads of ONE process: with the pid
                // alone, one test's `Drop` killed the other's grandchildren and turned a failing
                // assertion green (seen when a second test joined this module, SKEIN-924).
                token: {
                    static SERIAL: std::sync::atomic::AtomicU32 =
                        std::sync::atomic::AtomicU32::new(0);
                    let n = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    format!("600.{}{n:04}", std::process::id())
                },
                pidfile: dir.join("abandoned.grandchild"),
            }
        }

        /// The argv for a write that starts a grandchild and then does not finish. The background
        /// `sleep` is a child of the shell, which is the child the server spawned — so it is
        /// exactly the process a kill on the recorded pid does not reach.
        fn argv(&self) -> Vec<String> {
            vec![
                "/bin/sh".into(),
                "-c".into(),
                format!(
                    "sleep {} & echo $! > {}; sleep {}",
                    self.token,
                    self.pidfile.display(),
                    self.token
                ),
            ]
        }

        /// **It is THERE.** Without this half, a stand-in that started nothing would pass the
        /// "gone" assertion below and report the fix working (SKEIN-833).
        fn there(&self) -> u32 {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(2500);
            while std::time::Instant::now() < until {
                if let Some(pid) = std::fs::read_to_string(&self.pidfile)
                    .ok()
                    .and_then(|raw| raw.trim().parse::<u32>().ok())
                {
                    if self.naming().contains(&(pid as libc::pid_t)) {
                        return pid;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!(
                "no grandchild naming {} was running before the sink was abandoned, so its absence \
                 afterwards would prove nothing about the kill",
                self.token
            );
        }

        /// **It is GONE** — the whole set, because the defect leaves more than one process behind
        /// and a test that watched one of them would report the other as fixed.
        fn gone(&self, pid: u32) {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(3000);
            let mut left = Vec::new();
            while std::time::Instant::now() < until {
                left = self.naming();
                if left.is_empty() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!(
                "the sink was abandoned and {left:?} were still running — pid {pid} is the \
                 GRANDCHILD the script recorded, and every one of these names `sleep {}`, so the \
                 kill reached the handle this side recorded and not the work it started",
                self.token
            );
        }

        /// Every process whose argv carries this fixture's token, read from `/proc/<pid>/cmdline`
        /// — never a pattern over a program name (SKEIN-647).
        fn naming(&self) -> Vec<libc::pid_t> {
            let Ok(entries) = std::fs::read_dir("/proc") else {
                return Vec::new();
            };
            let mut found = Vec::new();
            for entry in entries.flatten() {
                let Ok(pid) = entry.file_name().to_string_lossy().parse::<libc::pid_t>() else {
                    continue;
                };
                if let Ok(raw) = std::fs::read(entry.path().join("cmdline")) {
                    if String::from_utf8_lossy(&raw).contains(&self.token) {
                        found.push(pid);
                    }
                }
            }
            found
        }
    }

    impl Drop for Escapee {
        /// Nothing this fixture started outlives it, on the panicking path as much as the returning
        /// one — which is the path that matters, because a failing test here is the one with
        /// something still running.
        fn drop(&mut self) {
            for pid in self.naming() {
                // SAFETY: `kill` has no memory effects, and `pid` names a process whose argv
                // carries a token minted by this process — one this fixture's own script started.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }

    /// The grandchild is running while the sink is open, and gone once it is abandoned.
    ///
    /// Through [`Sink::open`], which is production's spawn: a test that built its own `Command`
    /// would be asserting on its own process group and would stay green however
    /// [`stream_upload`] spawns.
    ///
    /// **What makes it fail:** removing `.process_group(0)` from [`Sink::open`] and dropping the
    /// negative `kill` from [`Sink::abandon`] — the two lines this test exists for. `kill_on_drop`
    /// and `Child::kill` then reach the shell alone, the backgrounded `sleep` is reparented to init
    /// and goes on running, and `gone` fires naming the pids it can still see.
    #[test]
    fn an_abandoned_upload_takes_its_grandchildren_with_it() {
        let dir = scratch_dir("dl916-sink");
        let escapee = Escapee::new(&dir);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a tokio runtime for this test's body");
        let sink = runtime.block_on(async { Sink::open(&escapee.argv()) });
        let sink = sink.expect("the write did not start");

        let pid = escapee.there();
        runtime.block_on(sink.abandon());
        escapee.gone(pid);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A write that never confirms is ended whole when the deadline gives up on it** (SKEIN-924).
    ///
    /// The same fixture as the abandon test above, driven through [`Sink::finish_within`] instead:
    /// the script ignores EOF and sleeps on, so the wait for its exit runs out, and what is asserted
    /// is that the grandchild the script started is THERE before that deadline and GONE after it.
    ///
    /// **What makes it fail:** going back to `timeout(stall, child.wait_with_output())`, which
    /// consumes the child — the elapsed arm then has nothing to signal the group through,
    /// `kill_on_drop` reaches the shell alone, and `gone` names the backgrounded `sleep`.
    #[test]
    fn an_upload_whose_write_never_confirms_takes_its_grandchildren_with_it() {
        let dir = scratch_dir("dl924-finish");
        let escapee = Escapee::new(&dir);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a tokio runtime for this test's body");
        let sink = runtime.block_on(async { Sink::open(&escapee.argv()) });
        let sink = sink.expect("the write did not start");

        let pid = escapee.there();
        let said = runtime.block_on(sink.finish_within(Duration::from_millis(300)));
        let why = said.expect_err("a write that never exits was reported as confirmed");
        assert!(
            why.contains("never confirmed"),
            "the deadline did not say what it gave up on: {why}"
        );
        escapee.gone(pid);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A wait that fails ends the write whole, as the deadline does** (SKEIN-1824).
    ///
    /// The wait is made to fail the way a real one can: the leader is reaped out from under tokio,
    /// so its `waitpid` answers `ECHILD`. The script exits at once and leaves its backgrounded
    /// `sleep` in the group, and that grandchild is asserted THERE before the wait and GONE after
    /// it. The group outlives its leader, so its id cannot have been handed to anybody else.
    ///
    /// **What makes it fail:** emptying [`Writing`]'s `drop`, which puts back what the `?` on that
    /// arm used to do — return with the child dropped, `kill_on_drop` signalling a pid already
    /// reaped, and the `sleep` left running for `gone` to name.
    #[test]
    fn an_upload_whose_wait_fails_takes_its_grandchildren_with_it() {
        let dir = scratch_dir("dl1824-wait");
        let escapee = Escapee::new(&dir);
        let argv: Vec<String> = vec![
            "/bin/sh".into(),
            "-c".into(),
            format!(
                "sleep {} & echo $! > {}",
                escapee.token,
                escapee.pidfile.display()
            ),
        ];

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a tokio runtime for this test's body");
        let sink = runtime.block_on(async { Sink::open(&argv) });
        let sink = sink.expect("the write did not start");

        let pid = escapee.there();
        let leader = sink
            .child
            .id()
            .expect("the leader was reaped before the test could") as i32;
        let mut status = 0;
        // SAFETY: `waitpid` writes only `status`, a live local, and `leader` is a child this
        // process spawned and nothing has reaped yet.
        let reaped = unsafe { libc::waitpid(leader, &mut status, 0) };
        assert_eq!(
            reaped, leader,
            "the leader could not be reaped out from under tokio"
        );

        let said = runtime.block_on(sink.finish_within(Duration::from_secs(5)));
        let why = said.expect_err("a write whose wait failed was reported as confirmed");
        assert!(
            why.contains("os error 10"),
            "the refusal was not the failed wait (ECHILD) this test sets up: {why}"
        );
        escapee.gone(pid);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A write that exits non-zero ends its group before its leader is reaped** (SKEIN-1829).
    ///
    /// The script backgrounds its `sleep` and exits 1 at once, so the wait sees a failed exit — the
    /// path where tokio's reaping wait used to leave the group alone, because once the leader is
    /// reaped its pid no longer safely names the group. The grandchild is asserted THERE before the
    /// wait and GONE after it.
    ///
    /// **What makes it fail:** removing the `signal_group` call in [`Sink::finish_within`]'s
    /// `waited`, which is SKEIN-1824's behaviour: the leader is reaped, [`Writing`] has no pid to
    /// signal, and `gone` names the backgrounded `sleep`.
    #[test]
    fn an_upload_whose_write_fails_takes_its_grandchildren_with_it() {
        let dir = scratch_dir("dl1829-exit");
        let escapee = Escapee::new(&dir);
        let argv: Vec<String> = vec![
            "/bin/sh".into(),
            "-c".into(),
            format!(
                "sleep {} & echo $! > {}; exit 1",
                escapee.token,
                escapee.pidfile.display()
            ),
        ];

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a tokio runtime for this test's body");
        let sink = runtime.block_on(async { Sink::open(&argv) });
        let sink = sink.expect("the write did not start");

        let pid = escapee.there();
        let said = runtime.block_on(sink.finish_within(Duration::from_secs(5)));
        said.expect_err("a write that exited 1 was reported as confirmed");
        escapee.gone(pid);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

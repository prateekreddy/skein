//! The cockpit server in the sandbox: starting and stopping it, its doorway and door, detached
//! runs under tmux, and publishing the cockpit's port.

use super::*;

/// How large the server's log grows before it is moved aside to `server.log.1`, in bytes.
pub(super) const SERVER_LOG_MAX: u64 = 10 << 20;

/// The server's own log: everything the doorway and the server print, on the volume, so it can be
/// read after the fact (SKEIN-1286). Until this, that output went only to a detached tmux pane,
/// whose scrollback is all there was.
pub fn server_log_path() -> String {
    crate::state::home::server_log(&skein_home())
        .to_string_lossy()
        .into_owned()
}

/// Make the server's log, and the full one moved aside before it, their owner's alone, and take out
/// of both any cockpit link's key. Run at each start by a server that owns the volume. A file that
/// is not there is nothing to do; one that could not be done is said, and the start goes on.
pub fn tidy_server_log() {
    // The log before the one moved aside: its reader is running, and may move it between the two.
    let log = server_log_path();
    for path in [log.clone(), format!("{log}.1")] {
        if let Err(e) = tidy_log(std::path::Path::new(&path)) {
            eprintln!("skein-server: {path} could not be made private and cleared of links ({e})");
        }
    }
}

/// [`tidy_server_log`] for one file.
///
/// In place, each key written over with as many `x`s: the file is never shorter, renamed or half
/// written, so its reader appends to it meanwhile and a start cut short leaves the rest of it as it
/// was, for the next start to finish.
fn tidy_log(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{FileExt as _, PermissionsExt as _};
    // Opened once, since the log can be moved aside between two opens.
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path);
    let file = match opened {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        opened => opened?,
    };
    if !file.metadata()?.is_file() {
        return Ok(());
    }
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    let mut text = Vec::new();
    std::io::Read::read_to_end(&mut &file, &mut text)?;
    let keys = link_keys(&text);
    if keys.is_empty() {
        return Ok(());
    }
    for key in keys {
        file.write_all_at(&vec![b'x'; key.len()], key.start as u64)?;
    }
    file.sync_all()
}

/// Where in `text` the keys of cockpit links are: what follows each `?t=` up to the end of the
/// word. Not one already written over, nor a `$(cat …)` that names the key's file.
fn link_keys(text: &[u8]) -> Vec<std::ops::Range<usize>> {
    const BEFORE: &[u8] = b"?t=";
    let mut keys = Vec::new();
    let mut at = 0;
    while let Some(i) = text[at..].windows(BEFORE.len()).position(|w| w == BEFORE) {
        let start = at + i + BEFORE.len();
        let len = text[start..]
            .iter()
            .position(|b| b.is_ascii_whitespace() || b"\"'`<>".contains(b))
            .unwrap_or(text.len() - start);
        at = start + len;
        let key = &text[start..at];
        if key.first() != Some(&b'$') && key.iter().any(|b| *b != b'x') {
            keys.push(start..at);
        }
    }
    keys
}

// --- The move: skein-server runs inside the fleet it operates -------------------
//
// Everything below is the mover rather than the moved: it installs the door and the binary, and
// the server it starts is the process that then runs inside the fleet. It used to also tell that
// server so, with `SKEIN_IN_FLEET=1` in its environment, because a second host-driven deployment
// existed to be told apart from this one. SKEIN-521 deleted that alternative — there is one
// deployment now, nothing declares it and nothing detects it, and the variable went with the
// module that read it (SKEIN-643).

/// The socket-holder installed beside the server. `src/server-doorway.py` says why the socket is
/// opened by a process that is not the server: the port must never be free (docs/decisions/the-cockpit-port-is-never-free.md), including across
/// server crashes and upgrades, and a supervisor that re-ran a self-binding server would reopen
/// the squat window on every restart.
const SERVER_DOORWAY_PY: &str = include_str!("../server-doorway.py");

/// How the doorway is found and reloaded, the one copy `start-door.sh` also carries — see its header.
const DOOR_SH: &str = include_str!("../door.sh");

/// The tmux session the doorway (and through it the server) runs in. Its own socket file rather
/// than the sandbox's default server, so a test, where the "sandbox" is the machine itself, cannot
/// collide with a real session, and so the pane is findable by path.
const SERVER_SESSION: &str = "skein-server";

/// Run `script` in a detached tmux session, refusing rather than starting a second one.
///
/// The shape the server's doorway already uses, named once because a second copy is where the two
/// start to disagree. **`has-session` first and `exit 0` on a hit** is deliberately not what this
/// does: the deleted agent's supervisor wanted "leave a running one alone", and an update
/// wants "say so", because a person who pressed the button twice needs to be told the first press
/// is still going rather than shown a session that ignores them.
pub fn detach_named(sandbox: &str, session: &Name, script: &str) -> Result<(), String> {
    let place = sandbox_itself(sandbox);
    let path = detached_script_path(session);
    // **The script goes to a file, never into tmux's argv** — see [`detached_script_path`]. Through
    // `Place::write`, which is the trick an in-sandbox install already uses and whose size problem is
    // already solved there: under the cap it is the agent's chunked `/write`, over it `sbx exec -i`,
    // whose stdin has no ceiling at all.
    place.write(
        &format!(
            "mkdir -p {dir} && cat > {path} && chmod 700 {path}",
            dir = sh_quote(path.rsplit_once('/').map(|(d, _)| d).unwrap_or("/tmp")),
            path = sh_quote(&path),
        ),
        script.as_bytes(),
        Duration::from_secs(60),
    )?;
    place
        .exec(&detach_command(session), Duration::from_secs(30))
        .map(|_| ())
}

/// Whether the session [`detach_named`] started is still there.
///
/// **`None` is "could not ask", and a caller must never round it down to "gone".** No fleet agent,
/// a sandbox in the middle of a restart, a tmux that did not answer — every one of those arrives
/// here, and every one of them happens most often during the last minute of a *successful* update,
/// because the thing being installed is the process doing the asking. Reading silence as death is
/// how a build that is going fine gets declared dead in the pane watching it.
///
/// `; echo $?` rather than the exec's own status, because [`crate::place::Place::exec`] reports "it
/// ran and said no" as `Ok` — so "the session is gone" and "the sandbox never answered" would come
/// back indistinguishable, which is exactly the distinction this function exists to make.
pub fn detached_alive(sandbox: &str, session: &Name) -> Option<bool> {
    let said = sandbox_itself(sandbox)
        .exec(
            &alive_command_at(&detached_tmux_sock(), session),
            Duration::from_secs(15),
        )
        .ok()?;
    // tmux exits 1 both for a session that ended and for a server that is not running at all, and
    // both of those are the same fact to a caller: there is no run in there.
    match said.split_whitespace().last() {
        Some("0") => Some(true),
        Some("1") => Some(false),
        _ => None,
    }
}

/// What [`detached_alive`] asks, on `sock`. Its own function so the test that holds every detached
/// call to [`detached_tmux_sock`] can read the bytes without a sandbox to run them in.
fn alive_command_at(sock: &str, session: &Name) -> String {
    format!(
        "tmux -S {} has-session -t {} >/dev/null 2>&1; echo $?",
        sh_quote(sock),
        sh_quote(session.as_str())
    )
}

/// **The tmux socket every detached run lives on** — the update's, and anything else
/// [`detach_named`] starts (SKEIN-952).
///
/// A plain `tmux` picks its server from `$TMUX` before anything else, and a process started from
/// a tmux pane carries one: so a detached run started, asked about or cancelled by a skein that
/// inherited `$TMUX` went to *that* server instead — a session planted on someone else's socket,
/// a question answered by the wrong server, a `kill-session` aimed at a stranger. Naming the
/// socket with `-S` at every call is the only form `$TMUX` cannot steer. Under
/// [`fleet_private_dir`] for the reason [`server_tmux_sock`] is: a socket every box could reach is
/// a `run-shell` at fleet scope. [`detach_command_at`] makes the directory before binding there.
pub fn detached_tmux_sock() -> String {
    format!("{}/detached.tmux", fleet_private_dir())
}

/// What [`detach_named`] tells tmux — **and it takes no script, which is the fix.**
///
/// The old version interpolated the whole script here. It cannot now: there is no parameter to put
/// one in, so the command's length depends on the session name alone and `util::valid_name` bounds
/// that. See [`detached_script_path`] for what the length used to be and what tmux said about it.
fn detach_command(session: &Name) -> String {
    detach_command_at(
        &detached_script_path(session),
        &detached_tmux_sock(),
        session,
    )
}

/// [`detach_command`] against a script path the caller names, rather than one read from the
/// environment as this runs.
///
/// Split because `fleet_root()` reads `$SKEIN_FLEET_ROOT`, unit
/// tests run as threads of one process, and 711 of them call `set_var`. A test that built the
/// command here and the expected path there read the variable TWICE, and a neighbour setting it in
/// between made the two disagree — which is an order-dependent failure that says nothing about the
/// code under test. Production still has exactly one reader of the variable, one line above.
fn detach_command_at(path: &str, sock: &str, session: &Name) -> String {
    let dir = sock.rsplit_once('/').map(|(d, _)| d).unwrap_or("/tmp");
    format!(
        "mkdir -p {dir} && chmod 700 {dir} || exit 1; \
         tmux -S {sock} has-session -t {name} 2>/dev/null && {{ printf 'a %s session is already \
         running; its socket is %s\\n' {name} {sock} >&2; exit 1; }}; \
         tmux -S {sock} new-session -d -s {name} {run}",
        dir = sh_quote(dir),
        sock = sh_quote(sock),
        name = sh_quote(session.as_str()),
        run = sh_quote(&format!("sh {}", sh_quote(path))),
    )
}

/// tmux's ceiling on one command, measured rather than looked up.
///
/// The client packs a command into a single imsg and refuses anything that will not fit. tmux 3.6,
/// in this sandbox on 2026-08-31: a 35,254-byte argument answered `command too long` and created no
/// session; the same call with a short one created it. `MAX_IMSGSIZE` is 16384 and the header eats
/// some of that, so this is the round number below it rather than a boundary anybody should sit
/// against.
#[cfg(test)]
const TMUX_COMMAND_CEILING: usize = 16_384;

/// Where [`detach_named`] leaves the script it is about to run.
///
/// **Because tmux has a ceiling on a command and skein went through it.** `tmux new-session -d -s
/// <name> <script>` packs the whole script into one argument, and the client sends it to the server
/// in a single imsg — capped at 16 KB. The update's script embeds the whole of `bootstrap.sh`,
/// which passed that mark and reached 35 KB, so tmux answered `command too long`
/// and started nothing. Reproduced on tmux 3.6, 2026-08-31: the same call with a short argument
/// creates the session and the 35 KB one creates none.
///
/// **What made it worse than a failed button.** `update::start` writes an empty log and removes the
/// done marker *before* this call, and `update::running` is "the log is there and the marker is
/// not" — so a launch that never happened left the cockpit reporting an update in progress for
/// ever, with an empty log and the button disabled. That half is fixed where it lives.
///
/// Beside the fleet's other installed pieces rather than in `/tmp`: this is a thing skein put in
/// the sandbox, it is worth being able to read after a run that went wrong, and a sandbox's `/tmp`
/// is shared by everything skein runs in it.
pub(super) fn detached_script_path(session: &Name) -> String {
    format!("{}/.skein/detached/{session}.sh", fleet_root())
}

/// What `bootstrap.sh` needs told, and nothing more.
///
/// Only the values that differ from its own defaults are worth sending; the script's job is to work
/// on a sandbox where skein does not exist yet, so every one of these has a default there too.
pub(super) fn bootstrap_env() -> Vec<(&'static str, String)> {
    vec![
        ("SKEIN_FLEET_ROOT", fleet_root()),
        ("SKEIN_SOURCE_URL", skein_source_url()),
        ("SKEIN_SOURCE_REF", skein_source_ref()),
        ("SKEIN_SERVER_PORT", server_sandbox_port().to_string()),
        ("SKEIN_HOME", skein_home().to_string_lossy().to_string()),
    ]
}

/// Install the socket-holder alone, with no binary to put behind it.
///
/// Separate from the server itself because the two arrive at different moments and that is the
/// whole point of the door: it is opened at fleet **create**, when the only thing that exists is a
/// sandbox, and the binary turns up later, when `bootstrap.sh` builds it. A create that had to wait for a
/// binary would leave the port free for exactly the interval in which the first box is launched.
fn install_doorway(sandbox: &str) -> Result<(), String> {
    let doorway = server_doorway_path();
    let dir = doorway.rsplit_once('/').map(|(d, _)| d).unwrap_or("/boxes");
    sandbox_itself(sandbox)
        .write(
            // Renamed into place for the half-written half of the reason above: ETXTBSY does
            // not apply to a `#!` script (the kernel opens the interpreter, not this file), but the
            // supervisor's two-second retry can still catch one mid-write.
            &format!(
                "mkdir -p {dir} && cat > {new} && chmod 755 {new} && mv {new} {doorway}",
                dir = sh_quote(dir),
                new = sh_quote(&format!("{doorway}.new")),
                doorway = sh_quote(&doorway),
            ),
            SERVER_DOORWAY_PY.as_bytes(),
            Duration::from_secs(30),
        )
        .map(|_| ())
        .map_err(|e| format!("installing the server doorway in {sandbox}: {e}"))
}

/// Hold the cockpit's port in `sandbox`, whether or not there is a server to put behind it.
///
/// **This is the moment that closes docs/decisions/the-cockpit-port-is-never-free.md's squat**, and it is fleet create rather than
/// `fleet-serve`: the mapping a serve publishes outlives skein, so a box that took the port before
/// the doorway did becomes the cockpit, and the browser hands it the fleet token on the first
/// request. `ensure_fleet` runs this before it installs the launcher — that is, before the sandbox
/// has ever been able to start a box — so there is no interval in which a box and a free port
/// coexist.
///
/// The already-open case costs one `exec` and nothing else: a doorway that holds the port is left
/// alone rather than reinstalled, because the launch path is not where an upgrade belongs (that is
/// [`reload_server`], which swaps it deliberately).
///
/// A test's skein that names no `$SKEIN_SERVER_PORT` opens none: the default is the live cockpit's
/// port, and a doorway holding it would be the cockpit.
pub fn ensure_fleet_door(sandbox: &str) -> Result<(), String> {
    let named = std::env::var("SKEIN_SERVER_PORT").is_ok_and(|p| !p.trim().is_empty());
    if !named && !crate::place::may_change_this_machine() {
        return Ok(());
    }
    if door_holds_port(sandbox, server_sandbox_port()) {
        return Ok(());
    }
    // A doorway that is ALIVE but unstamped — the stamp deleted by hand, or a pid in it that no
    // longer names this doorway. `start_server` cannot repair that: it finds the tmux session
    // already there and returns, so nothing re-stamps and every later publish refuses
    // to publish, correctly but permanently, until somebody serves twice. A re-exec re-stamps
    // across the same descriptor without ever closing the socket, which is exactly the repair.
    //
    // Only reachable when the stamp already says no, so a box start does not restart the server
    // behind a healthy door — that guard is the early return above, not this branch. A doorway
    // that takes the signal and then fails to stamp within the window falls through to the
    // install-and-start below, which is where an unrecoverable one belongs.
    if reload_server(sandbox) && door_settles(sandbox, server_sandbox_port()) {
        return Ok(());
    }
    install_doorway(sandbox)?;
    start_server(sandbox)
}

/// Is the process holding the cockpit's port **the doorway**, rather than merely something?
///
/// A TCP connect cannot answer this and the difference is the whole attack: a squatter accepts
/// too, so a connect-only judgement publishes the host's mapping — and with it the browser and its
/// token — to whatever got there first. The stamp is read the way `places/` anchors are read: a
/// pid is a number that gets reused, so it counts only when the process is alive **and** is this
/// doorway, which `/proc/<pid>/cmdline` says exactly. A stamp left by a doorway that was killed
/// names a dead pid and reads as closed, which is the honest answer.
pub fn door_holds_port(sandbox: &str, port: u16) -> bool {
    door_pid(sandbox, port).is_some()
}

/// [`door_holds_port`], saying WHICH doorway: its pid, read and judged exactly as that describes.
///
/// Public for the cockpit's "Restart on new build" (SKEIN-1029), which has to name what holds the
/// port when a reload does not take — and a pid it re-derived some other way would be a second
/// answer to the question this function already answers.
pub fn door_pid(sandbox: &str, port: u16) -> Option<u32> {
    let said = sandbox_itself(sandbox)
        .exec(&door_pid_script(port), Duration::from_secs(20))
        .ok()?;
    said.trim().strip_prefix("up ")?.parse().ok()
}

/// [`door_pid`]'s question as a script: `src/door.sh`'s `skein_stamped_door`, answering `up <pid>`.
fn door_pid_script(port: u16) -> String {
    format!(
        "{DOOR_SH}\npid=$(skein_stamped_door {stamp} {port} {doorway}) || exit 1; echo \"up $pid\"",
        stamp = sh_quote(&server_door_stamp_path()),
        doorway = sh_quote(&server_doorway_path()),
    )
}

/// Wait, briefly, for the doorway to take the port and say so.
///
/// A start returns before the python behind it has bound, so an immediate read of the stamp is a
/// question asked too early — and the answer it gets ("no doorway") is the wrong one. The window
/// is generous because a wrong "no" sends the person to look for a doorway that is there.
fn door_settles(sandbox: &str, port: u16) -> bool {
    let attempts = 20;
    for attempt in 0..attempts {
        if door_holds_port(sandbox, port) {
            return true;
        }
        if attempt + 1 < attempts {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    false
}

/// Ask a running doorway to restart the server behind it, without closing the socket.
///
/// `SIGUSR1` and not `SIGHUP`: tmux sends `SIGHUP` to a pane's processes when its session is
/// killed, so a doorway that reloaded on `SIGHUP` would re-exec itself out of every stop.
///
/// **Which process is signalled is `src/door.sh`'s `skein_door_reload`** — the doorway the stamp
/// names, else the one a cockpit supervisor runs — and `start-door.sh` carries the same bytes.
/// It was `pkill -USR1 -f` on a command-line pattern here while `start-door.sh` used the stamp:
/// two answers to "which process is the doorway", and the pattern one is a `pkill -f`.
///
/// Returns whether a doorway was there to signal — false means there is nothing to reload and the
/// caller must start one.
pub fn reload_server(sandbox: &str) -> bool {
    let script = format!("{} >/dev/null 2>&1 && echo reloaded", reload_command());
    sandbox_itself(sandbox)
        .exec(&script, Duration::from_secs(30))
        .map(|out| out.trim() == "reloaded")
        .unwrap_or(false)
}

/// The reload [`reload_server`] sends, as a person would type it — so the cockpit can hand over the
/// exact command when a reload it sent did not take (SKEIN-1029), rather than a paraphrase of it.
pub fn reload_command() -> String {
    format!(
        "{DOOR_SH}\nskein_door_reload {stamp} {port} {doorway} {sock}",
        stamp = sh_quote(&server_door_stamp_path()),
        port = server_sandbox_port(),
        doorway = sh_quote(&server_doorway_path()),
        sock = sh_quote(&server_tmux_sock()),
    )
}

/// What the doorway's pane last said — where a server that will not start says why.
pub fn doorway_pane_command() -> String {
    format!(
        "tmux -S {} capture-pane -p -t {}",
        server_tmux_sock(),
        SERVER_SESSION
    )
}

/// Start the doorway, which opens the socket and only then runs the server behind it.
///
/// The ordering the item exists for is not enforced here — it is *structural*: there is no
/// spelling of this start that runs skein-server before the socket is open, because the only thing
/// started is the doorway, and the doorway binds before it forks. `SKEIN_HOME` rides in the inner
/// command because the volume is mounted into the sandbox at its host path and the sandbox's own
/// environment has never heard of it.
///
/// **The supervisor is `src/door.sh`'s `skein_door_start`** (SKEIN-1202), the one start-door.sh
/// calls too, and door.sh says why its loop stops when the doorway is gone and why its back-off is
/// conditional. It was typed twice — here in Rust, and again in start-door.sh's shell — and held
/// together by a test comparing the two, which is a guard on a copy rather than one source.
pub fn start_server(sandbox: &str) -> Result<(), String> {
    sandbox_itself(sandbox)
        .exec(&start_server_script(), Duration::from_secs(30))
        .map(|_| ())
        .map_err(|e| format!("starting skein-server in {sandbox}: {e}"))
}

/// What [`start_server`] runs in the sandbox, so a test can run it without one.
fn start_server_script() -> String {
    // The socket lives under `private/`, which — unlike the `.skein` it used to sit in — is not
    // already there on a fleet that has never started a box: `box-session.sh` makes it at box start
    // and `bootstrap.sh` does not make it at all. tmux does not create a socket's parent, so without
    // this the first `new-session` on a fresh fleet dies with "error creating … (No such file or
    // directory)" and the cockpit's port is never held. `start-door.sh` carries the same two lines
    // for the same reason. `700` because the cover is the mount and the mode is the belt beside it.
    format!(
        "{DOOR_SH}\nmkdir -p {private} && chmod 700 {private}; \
         tmux -S {sock} has-session -t {session} 2>/dev/null && exit 0; \
         skein_door_start {sock} {doorway} {port} {server} {stamp} {home} {hold} {log} \
         {SERVER_LOG_MAX}",
        private = sh_quote(&fleet_private_dir()),
        sock = sh_quote(&server_tmux_sock()),
        session = sh_quote(SERVER_SESSION),
        doorway = sh_quote(&server_doorway_path()),
        port = server_sandbox_port(),
        server = sh_quote(&server_path()),
        stamp = sh_quote(&server_door_stamp_path()),
        home = sh_quote(&skein_home().to_string_lossy()),
        hold = sh_quote(&format!("{}/fenced", fleet_private_dir())),
        log = sh_quote(&server_log_path()),
    )
}

/// Stop the doorway and the server it holds: `src/door.sh`'s `skein_door_stop`. Ending the session
/// ends the supervisor loop, the doorway and — it dies with its parent — the server it forked. What
/// outlived its session is then ended **by pid**: the doorway the stamp or a supervisor names, and
/// its children, each written down with its start time before anything is signalled.
///
/// It was `pkill -f` on the doorway's path and on the server's (SKEIN-1202). A pattern matches a
/// command line, so any process that mentioned either path — a box's shell, an editor, a `grep` —
/// was ended with them, and nothing about the stop needed a guess: door.sh already names the
/// doorway by pid for the reload.
pub fn stop_server(sandbox: &str) {
    let _ = sandbox_itself(sandbox).exec(&stop_server_script(), Duration::from_secs(30));
}

/// What [`stop_server`] runs in the sandbox, so a test can run it without one.
fn stop_server_script() -> String {
    format!(
        "{DOOR_SH}\nskein_door_stop {stamp} {port} {doorway} {sock}",
        stamp = sh_quote(&server_door_stamp_path()),
        port = server_sandbox_port(),
        doorway = sh_quote(&server_doorway_path()),
        sock = sh_quote(&server_tmux_sock()),
    )
}

/// Stop the cockpit **without closing its door** — `skein cockpit-stop`.
///
/// Deliberately not [`stop_server`], which is a teardown: ending the session ends the doorway, and
/// a doorway that lets go of the port reopens exactly the hole the doorway exists to close. The
/// `sbx` mapping outlives the process holding it and skein does not withdraw it — a box that
/// binds the freed port becomes the cockpit, and the browser
/// hands it the fleet token on the first request (architecture §3). Note the hole is the SANDBOX
/// end of the mapping, which no host-side withdrawal reaches: `--unpublish` would not close this
/// one even if skein called it. A stop that costs you that is not a stop anybody wants.
///
/// So the server is taken away and the door is left standing, using a state the doorway already
/// has rather than a mechanism added beside it: with nothing executable at [`server_path`] it holds
/// the socket and waits, saying so once. That is the **create-time** state — `ensure_fleet` opens
/// the door before any binary exists — so this returns the fleet to a shape it has already been in,
/// and the supervisor starts one again as soon as a binary is back on disk. What is removed is the
/// link to it, not the build: `start-door.sh` ([`start_door_path`]) puts the link back, run by hand
/// or by the sandbox's next start.
///
/// **Removed before stopped**, and the order is the whole correctness of it: the doorway restarts
/// its child two seconds after it exits, so stopping first leaves a window in which the binary is
/// still there to be restarted from.
///
/// The child is ended by [`reload_server`] — the doorway's own `SIGUSR1` — rather than by a `pkill`
/// at the server's path, and that is not a stylistic choice. `pkill -f` matches a command line, and
/// the server's command line is only its own path when the server is a *binary*; anything with a
/// `#!` line runs as `python3 <path>` and the pattern silently matches nothing. The doorway knows
/// its child by pid, so it cannot be wrong about this, and its handler already does exactly the
/// two things wanted: `SIGTERM` the child, then re-exec itself across the same descriptor. Same
/// process, same socket, and the fresh loop finds no binary and settles into holding the port.
///
/// Reports rather than refuses when there was nothing running: a stop that errors on an already
/// stopped cockpit is a stop people stop trusting, and the state afterwards is the same either way.
pub fn stop_serving(sandbox: &str) -> Result<String, String> {
    let script = format!(
        "was=stopped; [ -x {server} ] && was=running; rm -f {server}; echo \"$was\"",
        server = sh_quote(&server_path()),
    );
    let was = sandbox_itself(sandbox)
        .exec(&script, Duration::from_secs(30))
        .map(|out| out.trim().to_string())
        .map_err(|e| format!("stopping the server in {sandbox}: {e}"))?;
    reload_server(sandbox);
    Ok(was)
}

/// The mount set for a fleet whose sandbox will host the server: [`fleet_mounts`] plus the volume
/// root itself, which the server needs and no box may read.
///
/// This used to refuse unless the caller said `--uncovered-volume`, because the 4a cover skipped
/// any mount that was an *ancestor* of its own covers — and the volume root is an ancestor of the
/// box-state parent, so mounting it handed every box `credentials/`, `api-token`, `github-pats/`
/// and `tokens/`. The launcher covers ancestors now, ahead of the binds that would otherwise be
/// thrown away (SKEIN-219, `src/box-session.sh`), and `tests/isolation_bwrap/` proves it by
/// running bwrap on a volume-shaped fleet and reading those paths back. So the grant is gone and
/// the mount is ordinary: nothing here is taken knowingly any more, because nothing is given away.
///
/// **And it is the set a box's cover is derived from** (SKEIN-2012), not only the set the sandbox
/// is created with: `mount_manifest` hands the launcher this, so the volume root is covered first
/// and only what a box is entitled to is bound back. Until then the manifest was [`fleet_mounts`],
/// the directories under the volume a box is given, while the sandbox mounted the volume whole; the
/// cover SKEIN-219 built for the volume root fired only in its own test, whose manifest named the
/// volume, and every covered box read and wrote the top of skein's home.
pub fn fleet_serve_mounts() -> Result<Vec<String>, String> {
    fleet_serve_mounts_telling(&mut |said| eprintln!("skein: {said}"))
}

/// [`fleet_serve_mounts`], handing what [`fleet_mounts_telling`] has to say to `tell`.
pub fn fleet_serve_mounts_telling(tell: &mut dyn FnMut(&str)) -> Result<Vec<String>, String> {
    let home = skein_home().to_string_lossy().into_owned();
    let mut mounts = vec![home.clone()];
    for mount in fleet_mounts_telling(tell)? {
        if under(&mount, &home) || mounts.iter().any(|m| under(&mount, m)) {
            continue; // already visible through the volume root
        }
        mounts.push(mount);
    }
    Ok(mounts)
}

#[cfg(test)]
mod tests {
    /// **In an Incus container the door is on loopback; in an sbx sandbox it is on the wildcard.**
    /// The real doorway, run by `python3` with no server behind it (it holds the port and waits),
    /// and the address read back from the kernel's `/proc/net/tcp`. What would make it fail: the
    /// LXC facts not read, so the cockpit is on `incusbr0` for the host and every container on the
    /// bridge to reach; or loopback chosen in an sbx sandbox, where `sbx ports --publish` reaches
    /// the sandbox's address and a loopback bind refuses it.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_incus_fleets_door_listens_on_loopback_and_an_sbx_fleets_on_every_address() {
        let dir = crate::testutil::tempdir();
        let script = dir.join("server-doorway.py");
        std::fs::write(&script, super::SERVER_DOORWAY_PY).unwrap();
        let lxc = dir.join("lxc");
        std::fs::create_dir_all(lxc.join("dev/.lxc")).unwrap();
        let vm = dir.join("vm");
        std::fs::create_dir_all(&vm).unwrap();

        // The address the listener on `port` is bound to, as `/proc/net/tcp` writes it.
        let listening_on = |port: u16| -> Option<String> {
            let table = std::fs::read_to_string("/proc/net/tcp").ok()?;
            table.lines().skip(1).find_map(|line| {
                let mut field = line.split_whitespace().skip(1);
                let (local, state) = (field.next()?, field.nth(1)?);
                let (addr, at) = local.split_once(':')?;
                (state == "0A" && u16::from_str_radix(at, 16).ok()? == port)
                    .then(|| addr.to_string())
            })
        };
        let door_on = |root: &std::path::Path| -> Option<String> {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let mut door = std::process::Command::new("python3")
                .arg(&script)
                .arg(port.to_string())
                .arg(dir.join("no-server-yet"))
                .arg(dir.join(format!("stamp-{port}")))
                .env("SKEIN_LXC_PROBE_ROOT", root)
                .env_remove("LISTEN_FDS")
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("python3 runs the doorway");
            let began = std::time::Instant::now();
            let mut seen = listening_on(port);
            while seen.is_none() && began.elapsed() < std::time::Duration::from_secs(10) {
                std::thread::sleep(std::time::Duration::from_millis(50));
                seen = listening_on(port);
            }
            let _ = door.kill();
            let _ = door.wait();
            seen
        };
        // `/proc/net/tcp` prints the address as the host's native-endian hex of a __be32, so
        // 127.0.0.1 is `0100007F` on the little-endian machines this runs on.
        assert_eq!(
            door_on(&lxc).as_deref(),
            Some("0100007F"),
            "an Incus fleet's door"
        );
        assert_eq!(
            door_on(&vm).as_deref(),
            Some("00000000"),
            "an sbx fleet's door"
        );
    }

    /// **The page for a stopped cockpit gives the command of the way this fleet runs**
    /// (SKEIN-2079): the doorway's own `retry_command`, called by `python3`. What would make it
    /// fail: an Incus or VM fleet told to run `sbx exec`, or the VM told to run something inside
    /// itself, which its host cannot; or the VM's given without what it ends in the boxes, or another's
    /// with it.
    #[test]
    fn a_stopped_cockpits_page_gives_the_command_of_the_way_the_fleet_runs() {
        let dir = crate::testutil::tempdir();
        let script = dir.join("server_doorway.py");
        std::fs::write(&script, super::SERVER_DOORWAY_PY).unwrap();
        for way in crate::place::WAYS {
            let marks = dir.join(way.key);
            std::fs::create_dir_all(&marks).unwrap();
            crate::testutil::mark_way(&marks, way.key);
            let out = std::process::Command::new("python3")
                .args([
                    "-c",
                    "import server_doorway as d; print(*d.retry_command('/f/start-door.sh'), sep='\\n')",
                ])
                .env("PYTHONPATH", &*dir)
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .env("SKEIN_LXC_PROBE_ROOT", &marks)
                .env("SKEIN_HOME", dir.join("no-home"))
                .output()
                .expect("python3 runs the doorway");
            let said = String::from_utf8_lossy(&out.stdout).to_string();
            let (said, ends) = said
                .trim_end_matches('\n')
                .split_once('\n')
                .unwrap_or((&said, ""));
            let (want, want_ends) = way.start_server("", "/f/start-door.sh");
            assert_eq!(ends, want_ends, "{}", way.key);
            assert_eq!(ends.is_empty(), way.key != "vm", "{}", way.key);
            // The doorway names the sandbox from its own settings; the rest is the record's.
            let words = |line: &str| -> Vec<String> {
                line.split_whitespace()
                    .filter(|w| way.key != "sbx" || !w.contains("fleet"))
                    .filter(|w| way.key != "sbx" || !w.contains("sandbox"))
                    .map(|w| w.trim_matches('\'').to_string())
                    .collect()
            };
            assert_eq!(words(said.trim()), words(&want), "{}: {said}", way.key);
        }
    }

    /// **What the server prints reaches its log and still reaches the pane, and the log is moved
    /// aside rather than growing** (SKEIN-1286). Run by `sh` for real, with a small cap.
    ///
    /// What would make it fail: the log not written (the first assertion), the pane losing its
    /// copy (the second), a last line with no newline dropped — the line a crash prints — or no
    /// rotation, so `<log>.1` never appears and the log passes its cap.
    #[test]
    fn the_servers_output_is_kept_in_a_log_that_is_moved_aside_when_full() {
        let dir = crate::testutil::tempdir();
        let log = crate::state::home::server_log(&dir);
        let run = |command: &str| {
            let out = std::process::Command::new("sh")
                .args([
                    "-c",
                    &format!(
                        "{DOOR_SH}\nSKEIN_LOG_HOLD={} skein_logged {} 64 sh -c {};",
                        sh_quote(&dir.join("held").to_string_lossy()),
                        sh_quote(&log.to_string_lossy()),
                        sh_quote(command)
                    ),
                ])
                .output()
                .expect("sh runs");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let pane = run("printf 'listening\\n'; printf 'giving up' >&2;");
        let kept = std::fs::read_to_string(&log).unwrap();
        assert_eq!(kept, "listening\ngiving up\n");
        // SKEIN-2166: fails without the reader's `umask`.
        assert_eq!(mode_of(&log), 0o600, "the log is its owner's alone");
        assert_eq!(pane, "listening\ngiving up\n");

        run("i=0; while [ $i -lt 20 ]; do echo line-$i; i=$((i+1)); done;");
        let old = std::fs::read_to_string(dir.join("server.log.1")).expect("moved aside once full");
        assert!(
            old.len() as u64 > 64 && !old.contains("line-19"),
            "what was moved aside is a full log of older lines: {old}"
        );
        let now = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            now.len() <= 64 + 8,
            "the log stays near its cap: {} bytes",
            now.len()
        );
        assert!(
            format!("{old}{now}").contains("line-19"),
            "the newest line is kept: {now}"
        );
    }

    fn mode_of(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// **A start leaves each log its owner's alone, with no link's key in it and every other byte as
    /// it was, and finishes what a start cut short left** (SKEIN-2166). The keys are made up.
    ///
    /// What fails it: the mode left as it was; the file written anew, so that a line its reader
    /// appends meanwhile is lost (the line written through `reader`, opened before); a key half
    /// written over taken for one that is done; the `$(cat …)` that names no key written over.
    #[test]
    fn a_log_is_private_and_holds_no_links_key_after_a_start() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::testutil::tempdir();
        let log = crate::state::home::server_log(&dir);
        let made_up = "0123456789abcdef".repeat(4);
        let half = format!("{}{}", "x".repeat(20), &made_up[20..]);
        let text = |a: &str, b: &str| {
            format!(
                "first \u{fffd} line\nskein-server → http://127.0.0.1:7878/?t={a}\nopen \
                 \"http://127.0.0.1:7878/?t=$(cat ~/.skein/private/api-token)\"\nat \
                 \"http://127.0.0.1:1/?t={b}\" too\nhttp://127.0.0.1:7878/?t={a}"
            )
        };
        std::fs::write(&log, text(&made_up, &half)).unwrap();
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut reader = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        tidy_log(&log).unwrap();
        reader.write_all(b"\nappended\n").unwrap();
        let gone = "x".repeat(64);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            format!("{}\nappended\n", text(&gone, &gone))
        );
        assert_eq!(mode_of(&log), 0o600);
        tidy_log(&dir.join("not-there")).unwrap();
    }

    use super::*;
    use crate::testutil::*;

    /// The cockpit's port is published by the create, and the README's create line says so too.
    ///
    /// It used to be a fourth line somebody ran by hand, on the stated reason that "a sandbox
    /// cannot publish its own port" — which is true, and was never the question. `sbx create` takes
    /// `-p/--publish` (its own `--help`, read rather than assumed), so the host command that makes
    /// the sandbox can publish for it. A step a person runs separately is a step a person can skip,
    /// and skipping this one leaves a fleet that looks installed, serves nothing the browser can
    /// reach, and says so nowhere.
    ///
    /// Position matters and is asserted: sbx's usage is `sbx create [flags] AGENT PATH [PATH...]`,
    /// so a `-p` after `shell` is an argument to the `shell` subcommand rather than a flag to
    /// `create`. That is a mistake this argv has already made once (SKEIN-456, a second verb and a
    /// second name prepended to every create), which is why the shape is checked and not only the
    /// presence.
    #[test]
    fn the_create_publishes_the_cockpits_port_and_the_readme_agrees() {
        let _env = env_lock();
        // Pinned, because what this exercises resolves `config::skein_home`, which refuses an
        // unpinned test rather than answering with the real `~/.skein` (SKEIN-626).
        let skein_home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &skein_home);
        std::env::remove_var("SKEIN_SERVER_PORT");
        let port = server_sandbox_port();
        let mapping = format!("{port}:{port}");

        let argv = create_argv("skein-fleet", &["/h/.skein".to_string()]);
        let at = argv.iter().position(|a| a == "-p").unwrap_or_else(|| {
            panic!(
                "the create publishes nothing, so the cockpit is unreachable from the browser \
                 however healthy it is: {argv:?}"
            )
        });
        assert_eq!(
            argv.get(at + 1).map(String::as_str),
            Some(mapping.as_str()),
            "the create's -p does not carry the cockpit's port {mapping}: {argv:?}"
        );
        let agent = argv
            .iter()
            .position(|a| a == "shell")
            .expect("the create names no agent");
        assert!(
            at < agent,
            "-p comes after `shell`, where sbx reads it as an argument to the shell subcommand \
             rather than as a flag to create: {argv:?}"
        );

        // And the README's own line, read as text because the text is what a person copies and runs:
        // `tools/install-check.py` checks the flags a line has, and a missing `-p` passes it. Every
        // `sbx create` the README shows, not just the first — the second is the one for people with
        // repos outside the volume, and it is the one that gets forgotten.
        let readme = include_str!("../../README.md");
        let creates: Vec<&str> = readme
            .lines()
            .filter(|l| l.contains("sbx create --name skein-fleet"))
            .collect();
        assert!(
            !creates.is_empty(),
            "the README no longer shows a create line to check"
        );
        for line in &creates {
            assert!(
                line.contains(&format!("-p {mapping}")),
                "a README create line does not publish the cockpit's port, so following it \
                 produces a fleet the browser cannot reach: {line}"
            );
        }

        // The install block itself must no longer carry a separate publish. Asserted against the
        // fenced block rather than the whole file, because the prose still names `sbx ports` — as
        // the repair for a sandbox created without `-p`, which is a different thing from a step in
        // the install.
        let install = readme
            .split("\n### An sbx sandbox\n")
            .nth(1)
            .expect("the README no longer has the sbx install under its own heading")
            .split("```sh")
            .nth(1)
            .and_then(|b| b.split("```").next())
            .expect("the sbx install no longer opens with a shell block");
        assert!(
            install.contains("sbx exec -i skein-fleet"),
            "the block read is not the install block: {install}"
        );
        assert!(
            !install.contains("sbx ports"),
            "the install still ends with a publish somebody has to remember to run:\n{install}"
        );
        std::env::remove_var("SKEIN_HOME");
    }

    /// A supervisor runs its doorway again and again, and stops when the doorway is gone.
    ///
    /// Run rather than asserted as a string, because the claim is about what the loop *does* — and
    /// the failure it guards against does not look like a wrong string, it looks like a process
    /// nobody ever notices. Both of skein's supervisors said `while true`; a fleet deleted out from
    /// under either left a bash restarting a python script that no longer existed, twice a second,
    /// for ever. 105 doorway loops and one agent loop were alive on one box.
    ///
    /// The loop is `src/door.sh`'s `skein_door_pane`, the one both supervisors start, run by `sh`
    /// as tmux runs a pane; the "doorway" is a python script that counts its runs and, in the first
    /// case, deletes itself. Under `timeout`, because the bug's symptom *is* not-terminating:
    /// without it, reintroducing `while true` would hang this test rather than fail it. Exit 124 is
    /// what `timeout` reports when it had to kill, and it is asserted by name.
    ///
    /// The doorway's half of this is also proved end to end, against real tmux and a real fleet
    /// root, by `fleet_move::a_supervisor_whose_fleet_is_gone_stops_rather_than_restarting_for_ever`.
    #[test]
    fn a_supervisor_stops_when_the_script_it_restarts_is_gone() {
        let dir = std::path::PathBuf::from("/var/tmp")
            .join(format!("skein-supervisor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("supervised.py");
        let ticks = dir.join("ticks");

        let run = || -> std::process::Output {
            let pane = format!(
                "{DOOR_SH}\npane=$(skein_door_pane {d} 7878 {srv} {st} {h} {hold} {log} 4096) \
                 || exit 3; exec sh -c \"$pane\"",
                d = sh_quote(&script.to_string_lossy()),
                srv = sh_quote(&dir.join("server").to_string_lossy()),
                st = sh_quote(&dir.join("stamp").to_string_lossy()),
                h = sh_quote(&dir.to_string_lossy()),
                hold = sh_quote(&dir.join("held").to_string_lossy()),
                log = sh_quote(&crate::state::home::server_log(&dir).to_string_lossy()),
            );
            std::process::Command::new("timeout")
                .args(["5", "bash", "-c", &pane])
                .output()
                .expect("bash")
        };
        let doorway = |and_then: &str| {
            std::fs::write(
                &script,
                format!(
                    "import os, sys\nopen({t:?}, 'a').write('tick\\n')\n{and_then}\n",
                    t = ticks.to_string_lossy()
                ),
            )
            .unwrap()
        };

        // Runs while the script is there, and the script removes itself — so this must tick
        // exactly once and then end. Ticking for ever is the bug; ticking never would mean the loop
        // was already broken for the ordinary case, which is what the second half rules out.
        doorway("os.remove(sys.argv[0])");
        let out = run();
        assert_ne!(
            out.status.code(),
            Some(124),
            "the supervisor never ended after the script it restarts was deleted — this is the \
             loop that left 105 orphaned bash processes on one box, each spinning at 0.5 Hz with \
             nothing left to run and nothing that will ever reap it"
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "the pane did not run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&ticks)
                .unwrap_or_default()
                .lines()
                .count(),
            1,
            "a supervisor whose script is present must run it — this one did not, so it would \
             never restart a doorway that merely crashed either"
        );

        // And with nothing there to begin with, it does not run at all.
        let _ = std::fs::remove_file(&ticks);
        let out = run();
        assert_ne!(
            out.status.code(),
            Some(124),
            "it never ended with no script at all"
        );
        assert!(!ticks.exists(), "it ran a script that was not there");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **The supervisor [`start_server`] starts runs on the fixed PATH, whatever PATH started it**
    /// (SKEIN-840), **and keeps what the doorway prints in `server.log`, moved aside past
    /// [`SERVER_LOG_MAX`]** (SKEIN-1317).
    ///
    /// A tmux pane takes its PATH from the client that made it, and the doorway hands its whole
    /// environment to skein-server, so the caller of `skein_door_start` used to choose every
    /// program the cockpit's server ran by name. Started here as `start_server` does, under real tmux,
    /// with a directory planted at the head of the caller's PATH that holds a `python3` of its own,
    /// and `BASH_ENV` naming a file that marks it was read inside the supervisor's tmux. The
    /// stand-in doorway writes down the PATH and `BASH_ENV` it was handed, then removes itself so
    /// the loop ends.
    ///
    /// What makes it fail: `skein_door_start` without its `PATH=` pin. The pane then runs the
    /// planted `python3`, which is the first assertion; a pin that kept `BASH_ENV` fails the third.
    /// `start_server` typing a supervisor of its own, or naming another log or another cap, fails
    /// the last: the log starts ten bytes short of the cap, so the doorway's first line fits and its
    /// second moves the log aside. `start-door.sh`'s log and cap are `fleet::install`'s
    /// `the_door_is_a_file_the_install_runs_rather_than_a_passage_of_the_install`.
    #[test]
    fn the_supervisor_runs_on_the_fixed_path_whatever_path_started_it() {
        let have = |p: &str| {
            std::process::Command::new("sh")
                .args(["-c", &format!("command -v {p}")])
                .env("PATH", crate::place::FLEET_PATH)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !have("tmux") || !have("python3") {
            crate::testutil::skip(
                "no tmux or python3 on the fixed PATH, so no supervisor to start",
            );
            return;
        }
        // Under /var/tmp, short, because a tmux socket's path has a length limit.
        let dir = std::path::PathBuf::from("/var/tmp")
            .join(format!("skein-doorpath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let planted = dir.join("planted");
        std::fs::create_dir_all(&planted).unwrap();
        let ran_planted = dir.join("planted-ran");
        let read_env = dir.join("bash-env-read");
        let write_exec = |at: &std::path::Path, body: String| {
            crate::testutil::write_executable(at, body);
        };
        write_exec(
            &planted.join("python3"),
            format!(
                "#!/bin/sh\ntouch {}\n",
                sh_quote(&ran_planted.to_string_lossy())
            ),
        );
        let _g = env_lock();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &dir).set("SKEIN_HOME", &dir);
        let sock = std::path::PathBuf::from(server_tmux_sock());
        let bash_env = dir.join("bash-env");
        write_exec(
            &bash_env,
            // Only inside this test's tmux server, whose socket `$TMUX` names first: the `bash -c`
            // below that calls skein_door_start reads it too, and that one is the caller's own
            // shell, which no pin in door.sh can reach. Not merely "inside tmux", because the
            // test itself may run in a pane of some other server.
            format!(
                "case \"${{TMUX:-}}\" in {},*) touch {} ;; esac\n",
                sh_quote(&sock.to_string_lossy()),
                sh_quote(&read_env.to_string_lossy())
            ),
        );
        let seen = dir.join("seen");
        let doorway = std::path::PathBuf::from(server_doorway_path());
        std::fs::create_dir_all(doorway.parent().unwrap()).unwrap();
        let log = std::path::PathBuf::from(server_log_path());
        std::fs::File::create(&log)
            .unwrap()
            .set_len(SERVER_LOG_MAX - 10)
            .unwrap();
        std::fs::write(
            &doorway,
            format!(
                "import os, sys\nprint('fits', flush=True)\nprint('past the cap', flush=True)\n\
                 open({seen:?} + '.new', 'w').write(os.environ.get('PATH', '') + \
                 '\\n' + os.environ.get('BASH_ENV', '-'))\nos.rename({seen:?} + '.new', {seen:?})\n\
                 os.remove(sys.argv[0])\n",
                seen = seen.to_string_lossy()
            ),
        )
        .unwrap();
        let started = std::process::Command::new("bash")
            .args(["-c", &start_server_script()])
            .env(
                "PATH",
                format!("{}:{}", planted.display(), crate::place::FLEET_PATH),
            )
            .env("BASH_ENV", &bash_env)
            .output()
            .expect("bash runs");
        let mut said = None;
        for _ in 0..100 {
            if let Ok(s) = std::fs::read_to_string(&seen) {
                said = Some(s);
                break;
            }
            if ran_planted.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // The log's reader is a process of its own, so the move can come after the doorway is gone.
        let aside = dir.join("server.log.1");
        let mut kept = 0;
        for _ in 0..100 {
            kept = std::fs::metadata(&aside).map_or(0, |m| m.len());
            if kept > 0 || said.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = std::process::Command::new("tmux")
            .args(["-S", &sock.to_string_lossy(), "kill-server"])
            .env("PATH", crate::place::FLEET_PATH)
            .output();
        let planted_ran = ran_planted.exists();
        let env_read = read_env.exists();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            started.status.success(),
            "skein_door_start failed: {}",
            String::from_utf8_lossy(&started.stderr)
        );
        assert!(
            !planted_ran,
            "the supervisor ran the python3 planted at the head of its caller's PATH: the caller's \
             PATH reached the doorway, and through it every program skein-server runs by name"
        );
        let said =
            said.expect("the stand-in doorway never ran, and the planted python3 did not either");
        let (path, bash_env_seen) = said.split_once('\n').unwrap();
        assert_eq!(
            path,
            crate::place::FLEET_PATH,
            "the doorway, and so skein-server, did not run on the fixed PATH"
        );
        assert!(
            bash_env_seen == "-" && !env_read,
            "BASH_ENV reached the supervisor ({bash_env_seen}; read: {env_read}), and it names a \
             file a box can write"
        );
        assert_eq!(
            kept,
            SERVER_LOG_MAX - 10 + "fits\npast the cap\n".len() as u64,
            "the doorway's lines did not go to server.log, moved aside only once past the cap"
        );
    }

    /// **A detached run tells tmux to open a file, and never hands it the script.**
    ///
    /// tmux caps one command at an imsg, and skein went through it: the update's script embeds the
    /// whole of `bootstrap.sh`, which reached 35 KB, so `tmux new-session -d -s skein-update
    /// '<35KB>'` answered `command too long` and started nothing — while the cockpit reported an
    /// update in progress, because `update::start` had already written its log. Reproduced on tmux
    /// 3.6 in this sandbox on 2026-08-31.
    ///
    /// **What would make this fail:** putting the script back in the command. It cannot be done
    /// without giving `detach_command` a parameter to hold one, and the length assertion below is
    /// what catches it growing for any other reason.
    #[test]
    fn a_detached_run_hands_tmux_a_filename_rather_than_a_script() {
        // One read of the fleet root, passed to both halves, so a neighbour thread setting
        // `$SKEIN_FLEET_ROOT` between them cannot make this test disagree with itself — and now
        // the lock and a fixture root as well, because a neighbour that has REMOVED the variable
        // is a refusal rather than a `/boxes` answer (SKEIN-690).
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let session = Name::new("skein-update").unwrap();
        let path = detached_script_path(&session);
        let sock = detached_tmux_sock();
        let command = detach_command_at(&path, &sock, &session);
        assert!(
            command.len() < TMUX_COMMAND_CEILING,
            "the command tmux is sent is {} bytes, and tmux refuses one over {TMUX_COMMAND_CEILING}",
            command.len()
        );
        // It runs the file, and it is the same file `detach_named` wrote. Quoted TWICE, which is
        // not a mistake and is worth pinning: the inner quoting is for the `/bin/sh -c` tmux runs
        // the command under, and the outer is for the `bash -c` that `Place::exec` wraps the whole
        // thing in. One layer short and a fleet root containing a space runs `sh /boxes/my` and
        // reports an update that opened nothing.
        assert!(
            command.ends_with(&sh_quote(&format!("sh {}", sh_quote(&path)))),
            "the detached run does not open the script that was written for it: {command}"
        );
        // Independently of how the line above builds it: the file is where the writer puts it.
        assert!(
            command.contains(".skein/detached/skein-update.sh"),
            "the two halves name different files, so tmux would run nothing: {command}"
        );
        // And it still refuses a second run rather than starting one beside the first — the
        // property this function had before the fix and must not lose to it.
        assert!(command.contains("has-session"));
        // And the refusal names the socket the running session is on, so the person told "already
        // running" can find it (SKEIN-952).
        assert!(
            command.contains(&format!(
                "running; its socket is %s\\n' 'skein-update' {}",
                sh_quote(&sock)
            )),
            "the already-running refusal does not name the socket: {command}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **Every tmux call a detached run makes names the run's own socket** (SKEIN-952).
    ///
    /// A bare `tmux` takes its server from `$TMUX` first, and a skein started from a tmux pane
    /// carries one: the update was then started on, asked about and cancelled on whoever's tmux
    /// that was. `-S` is the only form `$TMUX` cannot steer, so the start, the liveness question
    /// and the cancel are read here call by call, and the calls are counted, so a sixth added
    /// without `-S` — or one of the five losing it — fails.
    ///
    /// **What would make this fail:** dropping `-S {sock}` from any one of the five calls in
    /// `detach_command_at`, `alive_command_at` or `install::stop_command_at`, or pointing
    /// [`detached_tmux_sock`] outside the private directory.
    #[test]
    fn every_detached_tmux_call_names_the_runs_own_socket() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let sock = detached_tmux_sock();
        assert!(
            sock.starts_with(&format!("{}/", fleet_private_dir())),
            "the detached runs' socket is outside the private directory, where every box can reach it: {sock}"
        );
        let session = Name::new("skein-update").unwrap();
        let commands = [
            detach_command_at(&detached_script_path(&session), &sock, &session),
            alive_command_at(&sock, &session),
            stop_command_at(&sock, &session),
        ];
        let named = format!("tmux -S {} ", sh_quote(&sock));
        let mut calls = 0;
        for command in &commands {
            for (at, _) in command.match_indices("tmux ") {
                calls += 1;
                assert!(
                    command[at..].starts_with(&named),
                    "a detached tmux call does not name the run's socket, so `$TMUX` decides which \
                     server it reaches: {:.80}",
                    &command[at..]
                );
            }
        }
        assert_eq!(
            calls, 5,
            "the detached run's tmux calls are the start's two, the liveness question's one and \
             Cancel's two: {commands:#?}"
        );
    }

    /// **A stop ends the doorway and its children by pid, and nothing else that looks like it**
    /// (SKEIN-1202). Runs the script [`stop_server`] sends, with no supervisor's socket, so
    /// the stamp is the only way to the doorway: the case a stop exists for, a doorway that
    /// outlived its session.
    ///
    /// The doorway stand-in starts a child that ignores its parent's death, as a server whose
    /// `die_with_parent` failed would; the stranger's command line is the doorway's own, exactly,
    /// which is the most any pattern could know about it. **What would make this fail:**
    /// `skein_door_stop` not signalling the stamped pid (the doorway survives), not recording its
    /// children before the doorway dies (the child survives, reparented and unfindable), or
    /// ending processes by their command line, as the `pkill -f` it replaced did (the stranger is
    /// ended too).
    #[test]
    fn a_stop_ends_the_doorway_and_its_children_by_pid_and_spares_a_lookalike() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let _g = env_lock();
        let tmp = crate::testutil::tempdir();
        let port = 47919;
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &*tmp)
            .set("SKEIN_HOME", tmp.join("home"))
            .set("SKEIN_SERVER_PORT", port.to_string());
        let doorway = std::path::PathBuf::from(server_doorway_path());
        let stamp = std::path::PathBuf::from(server_door_stamp_path());
        std::fs::create_dir_all(doorway.parent().unwrap()).unwrap();
        let child_pid = tmp.join("child.pid");
        let spawn = |script: String| {
            Command::new("sh")
                .arg("-c")
                .arg(script)
                .arg(&doorway)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn a stand-in")
        };
        let mut door = spawn(format!(
            "sleep 300 & echo $! > {}; while :; do sleep 0.05; done",
            sh_quote(&child_pid.to_string_lossy())
        ));
        let mut lookalike = spawn("while :; do sleep 0.05; done".into());
        std::fs::write(&stamp, format!("{} {port}\n", door.id())).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let child = loop {
            if let Some(pid) = std::fs::read_to_string(&child_pid)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                break pid;
            }
            assert!(
                Instant::now() < until,
                "the stand-in never started its child"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let alive = |pid: i32| {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map(|s| {
                    s.rsplit_once(") ")
                        .is_some_and(|(_, rest)| !rest.starts_with('Z'))
                })
                .unwrap_or(false)
        };
        assert!(alive(child), "the child was not running before the stop");

        let out = Command::new("sh")
            .arg("-c")
            .arg(stop_server_script())
            .output()
            .expect("run the stop");

        let until = Instant::now() + Duration::from_secs(5);
        let door_ended = loop {
            if door.try_wait().unwrap().is_some() {
                break true;
            }
            if Instant::now() > until {
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let child_ended = !alive(child);
        let lookalike_ended = lookalike.try_wait().unwrap().is_some();
        for c in [&mut door, &mut lookalike] {
            let _ = c.kill();
            let _ = c.wait();
        }
        if !child_ended {
            let _ = Command::new("kill").arg(child.to_string()).status();
        }
        assert!(door_ended, "the doorway its stamp names outlived the stop");
        assert!(
            child_ended,
            "the doorway's child outlived the stop, so a server whose doorway was ended goes on \
             holding the inherited listener"
        );
        assert!(
            !lookalike_ended,
            "a process the stamp does not name was ended because its command line is the \
             doorway's — a stop by pattern"
        );
        // Last, because a stop by pattern also ends the shell running it, whose command line
        // carries the doorway's path too — that failure is the one above, said more plainly.
        assert!(
            out.status.success(),
            "skein_door_stop failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A stamp is believed only about the doorway it names: the pid must be alive, the port its
    /// own, AND its command line the doorway's. Runs the scripts [`reload_server`] and
    /// [`door_pid`] send, with no supervisor's socket, so the stamp is the only way to a pid.
    ///
    /// A pid is a number the kernel hands out again. A doorway killed without clearing its stamp
    /// leaves one naming whatever process is given that pid next, and SIGUSR1's default action ends
    /// most processes — so a reload trusting the pid alone kills a stranger.
    ///
    /// **What would make this fail:** deleting the command-line check from `skein_stamped_door`
    /// — the stranger gets the signal. Or deleting the port check — the doorway stamped for
    /// another port gets it. Or either script finding the doorway some other way than door.sh does.
    /// The last case is the control: the same process, stamped for its own port, IS named and
    /// signalled, so the refusals are not a script that does nothing.
    #[test]
    fn a_stale_stamp_does_not_signal_whatever_now_has_its_pid() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let _g = env_lock();
        let tmp = crate::testutil::tempdir();
        let port = 47917;
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &*tmp)
            .set("SKEIN_HOME", tmp.join("home"))
            .set("SKEIN_SERVER_PORT", port.to_string());
        let doorway = std::path::PathBuf::from(server_doorway_path());
        let stamp = std::path::PathBuf::from(server_door_stamp_path());
        std::fs::create_dir_all(doorway.parent().unwrap()).unwrap();

        // A process that records SIGUSR1 instead of dying of it. `$0` is `name`, so its command
        // line holds `name` as one argument: the doorway's path for a doorway, anything else for a
        // stranger.
        let spawn = |name: &std::path::Path, marker: &std::path::Path| {
            Command::new("sh")
                .arg("-c")
                .arg(format!(
                    "trap 'touch {m}' USR1; while :; do sleep 0.05; done",
                    m = crate::util::sh_quote(&marker.to_string_lossy())
                ))
                .arg(name)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn a stand-in")
        };
        let run = |script: String| {
            Command::new("sh")
                .arg("-c")
                .arg(script)
                .output()
                .expect("run src/door.sh")
        };
        let reload = || run(reload_command());
        let named = || {
            String::from_utf8_lossy(&run(door_pid_script(port)).stdout)
                .trim()
                .to_string()
        };
        let signalled = |marker: &std::path::Path| {
            let until = Instant::now() + Duration::from_millis(600);
            while Instant::now() < until {
                if marker.exists() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };

        let stranger_marker = tmp.join("stranger.usr1");
        let mut stranger = spawn(&tmp.join("not-the-doorway"), &stranger_marker);
        let door_marker = tmp.join("doorway.usr1");
        let mut door = spawn(&doorway, &door_marker);
        let cases = || -> Result<(), String> {
            // The stranger: alive, right port, not the doorway.
            std::fs::write(&stamp, format!("{} {port}\n", stranger.id())).unwrap();
            let out = reload();
            if signalled(&stranger_marker) {
                return Err(
                    "a stamp naming a live pid whose command line is not the doorway was \
                            believed, and that process was sent SIGUSR1"
                        .into(),
                );
            }
            if out.status.success() || !named().is_empty() {
                return Err(format!(
                    "a reload was reported, or a doorway named ({:?}), with no doorway there: {}",
                    named(),
                    String::from_utf8_lossy(&out.stdout)
                ));
            }
            // The doorway, stamped for a port it does not hold.
            std::fs::write(&stamp, format!("{} {}\n", door.id(), port + 1)).unwrap();
            let out = reload();
            if signalled(&door_marker) || out.status.success() || !named().is_empty() {
                return Err("a stamp for another port was believed".into());
            }
            // The control: the same doorway, stamped for this port.
            std::fs::write(&stamp, format!("{} {port}\n", door.id())).unwrap();
            let out = reload();
            if !signalled(&door_marker)
                || !out.status.success()
                || named() != format!("up {}", door.id())
            {
                return Err(format!(
                    "the doorway holding this port by its stamp was not signalled and named, so \
                     the refusals above prove nothing: {}",
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            Ok(())
        };
        let verdict = cases();
        let _ = stranger.kill();
        let _ = stranger.wait();
        let _ = door.kill();
        let _ = door.wait();
        if let Err(why) = verdict {
            panic!("{why}");
        }
    }
}

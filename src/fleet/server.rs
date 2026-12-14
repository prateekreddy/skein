//! The cockpit server in the sandbox: starting and stopping it, its doorway and door, detached
//! runs under tmux, and publishing the cockpit's port.

use super::*;

/// How large the server's log grows before it is moved aside to `server.log.1`, in bytes.
const SERVER_LOG_MAX: u64 = 10 << 20;

/// The server's own log: everything the doorway and the server print, on the volume, so it can be
/// read after the fact (SKEIN-1286). Until this, that output went only to a detached tmux pane,
/// whose scrollback is all there was.
pub fn server_log_path() -> String {
    skein_home()
        .join("server.log")
        .to_string_lossy()
        .into_owned()
}

// --- The move (delivery §3 4c): skein-server runs inside the fleet it operates -------------------
//
// Everything below is the mover rather than the moved: it installs the door and the binary, and
// the server it starts is the process that then runs inside the fleet. It used to also tell that
// server so, with `SKEIN_IN_FLEET=1` in its environment, because a second host-driven deployment
// existed to be told apart from this one. SKEIN-521 deleted that alternative — there is one
// deployment now, nothing declares it and nothing detects it, and the variable went with the
// module that read it (SKEIN-643).

/// The socket-holder installed beside the server. `src/server-doorway.py` says why the socket is
/// opened by a process that is not the server: the port must never be free (§9.4), including across
/// server crashes and upgrades, and a supervisor that re-ran a self-binding server would reopen
/// the squat window on every restart.
const SERVER_DOORWAY_PY: &str = include_str!("../server-doorway.py");

/// How the doorway is found and reloaded, the one copy `start-door.sh` also carries — see its header.
const DOOR_SH: &str = include_str!("../door.sh");

/// The tmux session the doorway (and through it the server) runs in. Its own socket file rather
/// than the sandbox's default server, so `fleet-serve` in a test — where the "sandbox" is the
/// machine itself — cannot collide with a real session, and so the pane is findable by path.
const SERVER_SESSION: &str = "skein-server";

/// Run `script` in a detached tmux session, refusing rather than starting a second one.
///
/// The shape the server's doorway already uses, named once because a second copy is where the two
/// start to disagree. **`has-session` first and `exit 0` on a hit** is deliberately not what this
/// does: the deleted agent's supervisor wanted "leave a running one alone", and an update
/// wants "say so", because a person who pressed the button twice needs to be told the first press
/// is still going rather than shown a session that ignores them.
pub fn detach_named(sandbox: &str, session: &str, script: &str) -> Result<(), String> {
    if !crate::util::valid_name(session) {
        return Err(format!("invalid session name {session:?}"));
    }
    let place = own_sandbox(sandbox);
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
pub fn detached_alive(sandbox: &str, session: &str) -> Option<bool> {
    if !crate::util::valid_name(session) {
        return None;
    }
    let said = own_sandbox(sandbox)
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
fn alive_command_at(sock: &str, session: &str) -> String {
    format!(
        "tmux -S {} has-session -t {} >/dev/null 2>&1; echo $?",
        sh_quote(sock),
        sh_quote(session)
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
fn detach_command(session: &str) -> String {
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
fn detach_command_at(path: &str, sock: &str, session: &str) -> String {
    let dir = sock.rsplit_once('/').map(|(d, _)| d).unwrap_or("/tmp");
    format!(
        "mkdir -p {dir} && chmod 700 {dir} || exit 1; \
         tmux -S {sock} has-session -t {name} 2>/dev/null && {{ printf 'a %s session is already \
         running; its socket is %s\\n' {name} {sock} >&2; exit 1; }}; \
         tmux -S {sock} new-session -d -s {name} {run}",
        dir = sh_quote(dir),
        sock = sh_quote(sock),
        name = sh_quote(session),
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
pub(super) fn detached_script_path(session: &str) -> String {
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
    own_sandbox(sandbox)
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
/// **This is the moment that closes §9.4's squat**, and it is fleet create rather than
/// `fleet-serve`: the mapping a serve publishes outlives skein, so a box that took the port before
/// the doorway did becomes the cockpit, and the browser hands it the fleet token on the first
/// request. `ensure_fleet` runs this before it installs the launcher — that is, before the sandbox
/// has ever been able to start a box — so there is no interval in which a box and a free port
/// coexist.
///
/// The already-open case costs one `exec` and nothing else: a doorway that holds the port is left
/// alone rather than reinstalled, because the launch path is not where an upgrade belongs (that is
/// [`reload_server`], which swaps it deliberately).
pub fn ensure_fleet_door(sandbox: &str) -> Result<(), String> {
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
fn door_holds_port(sandbox: &str, port: u16) -> bool {
    door_pid(sandbox, port).is_some()
}

/// [`door_holds_port`], saying WHICH doorway: its pid, read and judged exactly as that describes.
///
/// Public for the cockpit's "Restart on new build" (SKEIN-1029), which has to name what holds the
/// port when a reload does not take — and a pid it re-derived some other way would be a second
/// answer to the question this function already answers.
pub fn door_pid(sandbox: &str, port: u16) -> Option<u32> {
    let said = own_sandbox(sandbox)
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
/// question asked too early — and the answer it gets ("no doorway") is the one that refuses to
/// publish. The window is generous because what it guards is a mapping skein will not take back —
/// see [`publish_cockpit_port`], which is where that rule and its reason live.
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
    own_sandbox(sandbox)
        .exec(&script, Duration::from_secs(30))
        .map(|out| out.trim() == "reloaded")
        .unwrap_or(false)
}

/// The reload [`reload_server`] sends, as a person would type it — so the cockpit can hand over the
/// exact command when a reload it sent did not take (SKEIN-1029), rather than a paraphrase of it.
pub fn reload_command() -> String {
    format!(
        "{DOOR_SH}\nskein_door_reload {stamp} {port} {doorway} {sock} {old}",
        stamp = sh_quote(&server_door_stamp_path()),
        port = server_sandbox_port(),
        doorway = sh_quote(&server_doorway_path()),
        sock = sh_quote(&server_tmux_sock()),
        old = sh_quote(&pre_move_server_tmux_sock()),
    )
}

/// What the doorway's pane last said — where a server that will not start says why. The same
/// command [`cockpit_port_advice`] gives for a door that is not held.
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
    own_sandbox(sandbox)
        .exec(&start_server_script(), Duration::from_secs(30))
        .map(|_| ())
        .map_err(|e| format!("starting skein-server in {sandbox}: {e}"))
}

/// What [`start_server`] runs in the sandbox. Its own function so the test that holds the
/// supervisor to one source can read the bytes without a sandbox to run them in.
fn start_server_script() -> String {
    // The socket lives under `private/`, which — unlike the `.skein` it used to sit in — is not
    // already there on a fleet that has never started a box: `box-session.sh` makes it at box start
    // and `bootstrap.sh` does not make it at all. tmux does not create a socket's parent, so without
    // this the first `new-session` on a fresh fleet dies with "error creating … (No such file or
    // directory)" and the cockpit's port is never held. `start-door.sh` carries the same two lines
    // for the same reason. `700` because the cover is the mount and the mode is the belt beside it.
    //
    // A session on the PRE-move socket is a running cockpit too (SKEIN-1025): a fleet that has not
    // re-run `bootstrap.sh` since SKEIN-529 still supervises its doorway there, and starting one on
    // the new socket beside it gives two supervisors contending for one port — SKEIN-1020's state,
    // reached from Rust. So it is asked, and left alone; moving it is `start-door.sh`'s job.
    format!(
        "{DOOR_SH}\nmkdir -p {private} && chmod 700 {private}; \
         tmux -S {sock} has-session -t {session} 2>/dev/null && exit 0; \
         tmux -S {old} has-session -t {session} 2>/dev/null && exit 0; \
         skein_door_start {sock} {doorway} {port} {server} {stamp} {home} {hold} {log} \
         {SERVER_LOG_MAX}",
        private = sh_quote(&fleet_private_dir()),
        sock = sh_quote(&server_tmux_sock()),
        old = sh_quote(&pre_move_server_tmux_sock()),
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
///
/// **Both sockets** (SKEIN-1025). On a fleet whose supervisor is still on the pre-move socket
/// ([`pre_move_server_tmux_sock`]), a kill-session on the new one found nothing, the doorway was
/// ended, and the surviving supervisor loop started it again two seconds later — a stop that did
/// not stop.
pub fn stop_server(sandbox: &str) {
    let _ = own_sandbox(sandbox).exec(&stop_server_script(), Duration::from_secs(30));
}

/// What [`stop_server`] runs in the sandbox, readable without one.
fn stop_server_script() -> String {
    format!(
        "{DOOR_SH}\nskein_door_stop {stamp} {port} {doorway} {sock} {old}",
        stamp = sh_quote(&server_door_stamp_path()),
        port = server_sandbox_port(),
        doorway = sh_quote(&server_doorway_path()),
        sock = sh_quote(&server_tmux_sock()),
        old = sh_quote(&pre_move_server_tmux_sock()),
    )
}

/// Stop the cockpit **without closing its door** — `skein cockpit-stop`.
///
/// Deliberately not [`stop_server`], which is a teardown: ending the session ends the doorway, and
/// a doorway that lets go of the port reopens exactly the hole the doorway exists to close. The
/// `sbx` mapping outlives the process holding it and skein does not withdraw it
/// ([`cockpit_port_advice`]) — a box that binds the freed port becomes the cockpit, and the browser
/// hands it the fleet token on the first request (architecture §9.4). Note the hole is the SANDBOX
/// end of the mapping, which no host-side withdrawal reaches: `--unpublish` would not close this
/// one even if skein called it. A stop that costs you that is not a stop anybody wants.
///
/// So the server is taken away and the door is left standing, using a state the doorway already
/// has rather than a mechanism added beside it: with nothing executable at [`server_path`] it holds
/// the socket and waits, saying so once. That is the **create-time** state — `ensure_fleet` opens
/// the door before any binary exists — so this returns the fleet to a shape it has already been in,
/// and the supervisor starts one again as soon as a binary is back on disk.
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
    let was = own_sandbox(sandbox)
        .exec(&script, Duration::from_secs(30))
        .map(|out| out.trim().to_string())
        .map_err(|e| format!("stopping the server in {sandbox}: {e}"))?;
    reload_server(sandbox);
    Ok(was)
}

/// **Is it safe to tell somebody to publish the cockpit's port?** — §9.4's guard, moved to the
/// actor that now performs the act.
///
/// `ensure_fleet_server` used to hold this: it refused to publish onto a port the doorway did not
/// hold, because a mapping published to a squatter has handed the browser and the fleet token over
/// by the time anyone could take it back — and skein withdraws nothing. Deleting it (SKEIN-576)
/// deleted that refusal, and the person who now runs `sbx ports --publish` is acting on what skein
/// told them. **So the guard did not go with the publisher; it went with the advice.** A guard that
/// is fooled no longer publishes to a squatter itself. It advises somebody else to, and that holds
/// for the warden's `publish` doer too (SKEIN-1130): nothing is put to it for a port this refuses.
///
/// The judgement is the stamp and never a TCP connect ([`door_holds_port`]): a squatter accepts
/// exactly as the doorway does, which is the whole of §9.4.
pub fn cockpit_port_advice(sandbox: &str) -> Result<crate::operation::Operation, String> {
    let port = server_sandbox_port();
    if !door_holds_port(sandbox, port) {
        return Err(door_refusal(sandbox, port));
    }
    Ok(publish_cockpit_port(sandbox))
}

/// Why the cockpit's port is not to be published while the doorway does not hold it — the one
/// refusal both [`cockpit_port_advice`] and [`ask_warden_to_publish_cockpit_port_at_start`] give.
fn door_refusal(sandbox: &str, port: u16) -> String {
    format!(
        "the cockpit's port :{port} in {sandbox} is not held by the doorway, so do not publish \
         it. Either the doorway could not start (check `{look}` in the sandbox, or that \
         python3 is present), or something else in the fleet is already on :{port} — which \
         is architecture §9.4's squat, and a mapping published to it hands the browser and its \
         token to whatever holds it. Nothing takes that back afterwards.",
        look = doorway_pane_command(),
    )
}

/// **Publishing the cockpit's port, as an Operation a person performs** (§2.4, SKEIN-576).
///
/// Skein does not publish this mapping and no longer tries. That is not a gap left by deleting
/// host-driven skein — it is the shape `docs/delivery.md` records for every privileged act: *"an
/// unreachable warden does not fall back to running `sbx` here, because that fallback would be
/// taken on exactly the day something was wrong. The failure names the fix and gives the line to
/// run by hand."* What used to be here was that fallback: two candidate ports, a publish attempt
/// per candidate, and a prompt only once both had failed.
///
/// **The warden has a doer for this act now, and this operation still names none.**
/// [`crate::warden_client::Act::Publish`] is asked of the warden's `publish` doer (SKEIN-1130).
/// Publishing opens a host port into the network namespace every box shares, which is why it stays
/// a prompted act: the warden performs it only after the person types the operation id at its
/// terminal, so the person stays in the decision. `doer` is still `None` here because nothing
/// drives this operation. The owner's decision (SKEIN-1140, "keep Publish for repair") makes a
/// publish a repair: `sbx create` publishes this port itself (`-p` in `create_argv`), and the
/// warden looks at `sbx ports` before it asks. Skein has nothing that observes a missing mapping
/// (`sbx ports` is the only reader, and it is on the host), so this operation is not driven: the repair is asked of the warden once per server start instead, by
/// [`ask_warden_to_publish_cockpit_port_at_start`]. [`crate::operation::Operation::may_drive`] is
/// false here, and the recipe is what skein prints.
///
/// **The check is always `unknown`, because from in here it is** (SKEIN-1811). Which host ports
/// forward to this one is a fact about the host, and `sbx ports` is how it is learnt — a command
/// that is not in the sandbox, so skein asking it answered `None` on every call. The three-valued
/// judgement that read a listing (`satisfied` when a mapping answered, `unsatisfied` when none did)
/// had no listing to read anywhere skein runs, and went with the spawn. Not "no mapping", which
/// would be a lie that reads as an instruction to make one; the warden looks at `sbx ports` itself
/// before it publishes anything ([`ask_warden_to_publish_cockpit_port_at_start`]).
pub fn publish_cockpit_port(sandbox: &str) -> crate::operation::Operation {
    use crate::operation::{Check, Class, Operation};
    let sandbox_port = server_sandbox_port();
    let act = crate::warden_client::Act::Publish {
        sandbox: sandbox.to_string(),
        host_port: sandbox_port,
        sandbox_port,
    };
    let recipe = vec![act.command()];
    let check = Check::Unknown(format!(
        "cannot ask this machine which ports {sandbox} forwards — `sbx` runs on the host and \
         skein runs inside the fleet, so the mapping is only visible from out there"
    ));
    Operation {
        // Derived from the recipe, not minted, so a person who runs it twice is running one
        // operation twice rather than two — the property `warden_client::operation_id` implements
        // and asserts.
        id: crate::warden_client::operation_id("publish-cockpit-port", sandbox, &recipe),
        desired: format!(
            "a browser on this machine reaches the cockpit inside {sandbox} on :{sandbox_port}"
        ),
        check,
        recipe,
        class: Class::Idempotent,
        // Nothing drives this operation, though the warden has a `publish` doer (SKEIN-1130). See
        // `publish_cockpit_port`'s doc: a publish is a repair, asked of the warden once per server
        // start rather than through this operation (SKEIN-1140).
        doer: None,
        // The act's own words, so the operation and the warden's prompt for the same mapping
        // cannot give a person two reasons (SKEIN-452).
        why: act.why(),
        if_declined: act.if_declined(),
    }
}

/// Whether this process has asked the warden to publish the cockpit's port yet.
static ASKED_AT_START: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How long an ask may take before the server log says it is waiting on a person.
///
/// A warden that finds the mapping in place answers within a `sbx ports`, so an ask still open
/// after this is almost always one sitting at the warden's terminal.
const ASK_QUIETLY_FOR: Duration = Duration::from_secs(5);

/// **Ask the warden, once per server start, to publish the cockpit's port** (SKEIN-1130).
///
/// The owner's trigger (2026-09-24). `sbx create` publishes this port itself (`-p` in
/// `create_argv`), so a publish is a repair, and skein cannot see a missing mapping from in-fleet
/// ([`publish_cockpit_port`]'s check is `unknown` here). A server start is the moment that repair is asked for:
/// the warden looks at `sbx ports` first, so the usual answer is `already` and nobody is asked.
///
/// **Spawned, and never waited on.** The warden's approval blocks on its terminal until a person
/// types, so the ask runs on its own thread and holds nothing the server needs; the call returns
/// as soon as that thread exists. The client's own reply budget (half an hour) is the timeout, and
/// a timed-out ask is logged as the prompt it becomes and not retried until the next start.
///
/// What the log gets:
/// - no warden answering: nothing, as before this existed;
/// - the doorway does not hold the port: [`door_refusal`], and nothing is asked (§9.4);
/// - `already`: nothing, unless the waiting line was already written, when the warden's own line
///   closes it — so the log never ends on a wait that ended;
/// - an ask still open after [`ASK_QUIETLY_FOR`]: the waiting line, then the published line once
///   the person approves;
/// - declined, refused or timed out: the prompt a person would be shown, [`Prompt::render`].
///
/// [`Prompt::render`]: crate::warden_client::Prompt::render
pub fn ask_warden_to_publish_cockpit_port_at_start() {
    let sandbox = fleet_sandbox();
    let port = server_sandbox_port();
    let door = sandbox.clone();
    let _ = ask_at_start(
        &ASKED_AT_START,
        crate::warden_client::Warden::configured(),
        sandbox,
        port,
        ASK_QUIETLY_FOR,
        move || match door_holds_port(&door, port) {
            true => Ok(()),
            false => Err(door_refusal(&door, port)),
        },
        |line: &str| eprintln!("skein: {line}"),
    );
}

/// [`ask_warden_to_publish_cockpit_port_at_start`], with everything it reads handed to it, so a
/// test can put a fake warden, a door and a log behind it. Returns the thread asking, if this call
/// started one.
fn ask_at_start(
    asked: &'static std::sync::atomic::AtomicBool,
    warden: crate::warden_client::Warden,
    sandbox: String,
    port: u16,
    quietly_for: Duration,
    door: impl FnOnce() -> Result<(), String> + Send + 'static,
    say: impl Fn(&str) + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    use crate::warden_client::{perform_through, Act, Answered, Performed};
    if asked.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    std::thread::Builder::new()
        .name("warden-publish".into())
        .spawn(move || {
            // No warden answering is today's behaviour at a server start: nothing to say, and no
            // terminal to say it to. Only a warden that answers is asked to do anything.
            if warden.glance().is_err() {
                return;
            }
            if let Err(refused) = door() {
                say(&refused);
                return;
            }
            let act = Act::Publish {
                sandbox,
                host_port: port,
                sandbox_port: port,
            };
            // The ask on a thread of its own, so this one can tell a quick answer from a person
            // being asked. A thread that cannot be had, or one that dies, leaves nothing to report.
            let (sent, answer) = std::sync::mpsc::channel();
            let asking = std::thread::Builder::new()
                .name("warden-publish-ask".into())
                .spawn(move || {
                    let _ = sent.send(perform_through(&warden, &act));
                });
            if asking.is_err() {
                return;
            }
            let mut waited = false;
            let performed = match answer.recv_timeout(quietly_for) {
                Ok(performed) => performed,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    say("waiting on the warden to approve the port…");
                    waited = true;
                    match answer.recv() {
                        Ok(performed) => performed,
                        Err(_) => return,
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            };
            match performed {
                Performed::Warden(already @ Answered::Already(_)) => {
                    if waited {
                        say(already.detail());
                    }
                }
                Performed::Warden(_) => say(&format!(
                    "the cockpit's port is published — 127.0.0.1:{port} reaches it now."
                )),
                Performed::Prompt(prompt) => say(&prompt.render()),
                Performed::Uncertain(answered) => say(answered.detail()),
            }
        })
        .ok()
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
pub fn fleet_serve_mounts() -> Vec<String> {
    let home = skein_home().to_string_lossy().into_owned();
    let mut mounts = vec![home.clone()];
    for mount in fleet_mounts() {
        if under(&mount, &home) || mounts.iter().any(|m| under(&mount, m)) {
            continue; // already visible through the volume root
        }
        mounts.push(mount);
    }
    mounts
}

#[cfg(test)]
mod tests {
    /// **What the server prints reaches its log and still reaches the pane, and the log is moved
    /// aside rather than growing** (SKEIN-1286). Run by `sh` for real, with a small cap.
    ///
    /// What would make it fail: the log not written (the first assertion), the pane losing its
    /// copy (the second), a last line with no newline dropped — the line a crash prints — or no
    /// rotation, so `<log>.1` never appears and the log passes its cap.
    #[test]
    fn the_servers_output_is_kept_in_a_log_that_is_moved_aside_when_full() {
        let dir = crate::testutil::tempdir();
        let log = dir.join("server.log");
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

        // And the README's own line, so the text a person copies and the argv skein builds cannot
        // drift. Every `sbx create` the README shows, not just the first — the second is the one
        // for people with repos outside the volume, and it is the one that gets forgotten.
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
            .split("```sh")
            .nth(1)
            .and_then(|b| b.split("```").next())
            .expect("the README no longer opens with a shell block");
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
                log = sh_quote(&dir.join("server.log").to_string_lossy()),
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

    /// **The supervisor runs on the fixed PATH, whatever PATH started it** (SKEIN-840).
    ///
    /// A tmux pane takes its PATH from the client that made it, and the doorway hands its whole
    /// environment to skein-server, so the caller of `skein_door_start` used to choose every
    /// program the cockpit's server ran by name. Started here through door.sh, under real tmux,
    /// with a directory planted at the head of the caller's PATH that holds a `python3` of its own,
    /// and `BASH_ENV` naming a file that marks it was read inside the supervisor's tmux. The
    /// stand-in doorway writes down the PATH and `BASH_ENV` it was handed, then removes itself so
    /// the loop ends.
    ///
    /// What makes it fail: `skein_door_start` without its `PATH=` pin. The pane then runs the
    /// planted `python3`, which is the first assertion; a pin that kept `BASH_ENV` fails the third.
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
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(at, body).unwrap();
            std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write_exec(
            &planted.join("python3"),
            format!(
                "#!/bin/sh\ntouch {}\n",
                sh_quote(&ran_planted.to_string_lossy())
            ),
        );
        let sock = dir.join("s");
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
        let doorway = dir.join("doorway.py");
        std::fs::write(
            &doorway,
            format!(
                "import os, sys\nopen({seen:?} + '.new', 'w').write(os.environ.get('PATH', '') + \
                 '\\n' + os.environ.get('BASH_ENV', '-'))\nos.rename({seen:?} + '.new', {seen:?})\n\
                 os.remove(sys.argv[0])\n",
                seen = seen.to_string_lossy()
            ),
        )
        .unwrap();
        let started = std::process::Command::new("bash")
            .args([
                "-c",
                &format!(
                    "{DOOR_SH}\nskein_door_start {sock} {d} 7878 {srv} {st} {h} {hold} {log} 4096",
                    sock = sh_quote(&sock.to_string_lossy()),
                    d = sh_quote(&doorway.to_string_lossy()),
                    srv = sh_quote(&dir.join("server").to_string_lossy()),
                    st = sh_quote(&dir.join("stamp").to_string_lossy()),
                    h = sh_quote(&dir.to_string_lossy()),
                    hold = sh_quote(&dir.join("held").to_string_lossy()),
                    log = sh_quote(&dir.join("server.log").to_string_lossy()),
                ),
            ])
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
    }

    /// door.sh spells the fixed PATH out, being shell; this holds it to the constant it copies.
    #[test]
    fn door_sh_pins_the_same_path_a_place_does() {
        assert!(
            DOOR_SH.contains(&format!(
                "unset BASH_ENV ENV\n    PATH={}\n    export PATH\n",
                crate::place::FLEET_PATH
            )),
            "src/door.sh's skein_door_start no longer pins FLEET_PATH"
        );
    }

    /// **Skein does not publish the cockpit's port, and says so with the line to run** (SKEIN-576).
    ///
    /// This used to drive `ensure_server_port`, which tried two candidate ports through `sbx` and
    /// prompted only once both had failed. That is the fallback `docs/delivery.md:143` rules out —
    /// *"an unreachable warden does not fall back to running `sbx` here, because that fallback
    /// would be taken on exactly the day something was wrong"* — so the publishing went and what
    /// remains is [`publish_cockpit_port`], an Operation nothing drives. The warden has a
    /// `publish` doer since SKEIN-1130, but it is asked only with the person typing the operation
    /// id at its terminal, and never by `sbx` here.
    ///
    /// **The check is `unknown`, and nothing else** (SKEIN-1811). It used to read `sbx ports` from
    /// here and judge the listing three ways, and in the fleet that read failed on every call — `sbx`
    /// is on the host — so `unknown` was the only answer a person ever got. The read and the two
    /// judgements that needed a listing are gone, and with them the fake `sbx` this test put on the
    /// `PATH` to watch a spawn that no longer exists.
    ///
    /// *The wire format is sbx's spelling and not a guess* — `HOST:SANDBOX/PROTOCOL`. It used to be
    /// `publish_forward`'s; it is the recipe's now, and a person pastes it, so a typo is worth more
    /// than it was.
    ///
    /// **What makes this fail**: giving the operation a doer (`may_drive` turns true only with one
    /// and an `unsatisfied` check, so the check is asserted too); answering anything but `unknown`,
    /// which reads as a fact about the host that nothing here can know; a recipe in any spelling
    /// but sbx's; or a rendering that leaves out the line or whose it is to run.
    #[test]
    fn the_cockpits_port_is_a_recipe_a_person_runs_and_never_a_command_skein_runs() {
        use crate::operation::Check;
        // `server_sandbox_port` reads `$SKEIN_SERVER_PORT`, which other tests set.
        let _g = env_lock();
        let op = publish_cockpit_port("skein-fleet");
        assert!(
            matches!(&op.check, Check::Unknown(d) if d.contains("only visible from out there")),
            "the check claims to know which host ports forward here, and nothing in the fleet can \
             see that: {:?}",
            op.check
        );
        assert!(
            op.doer.is_none() && !op.may_drive(),
            "an operation nothing drives was cleared to run, and the only way to obey is to run `sbx`"
        );
        // Every argument quoted, which is `warden_client::by_hand`'s rule and not an accident: a
        // line a person pastes has to be right for the argument that needs quoting, and quoting
        // uniformly is how that stays true when somebody adds one.
        let line = format!(
            "sbx 'ports' 'skein-fleet' '--publish' '{p}:{p}/tcp'",
            p = server_sandbox_port()
        );
        assert_eq!(
            op.recipe,
            vec![line.clone()],
            "the recipe is not the command sbx takes"
        );
        // The recipe is the whole of what skein offers here, so a rendering that hid it would leave
        // a person with nothing.
        let said = op.render();
        assert!(
            said.contains(&line),
            "the recipe was not in what a person reads:\n{said}"
        );
        assert!(
            said.contains("yours to run"),
            "nothing told the person it was theirs to run:\n{said}"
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
        let path = detached_script_path("skein-update");
        let sock = detached_tmux_sock();
        let command = detach_command_at(&path, &sock, "skein-update");
        assert!(
            command.len() < TMUX_COMMAND_CEILING,
            "the command tmux is sent is {} bytes, and tmux refuses one over {TMUX_COMMAND_CEILING}",
            command.len()
        );
        // It runs the file, and it is the same file `detach_named` wrote. Quoted TWICE, which is
        // not a mistake and is worth pinning: the inner quoting is for the `/bin/sh -c` tmux runs
        // the command under, and the outer is for the `bash -lc` that `Place::exec` wraps the whole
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
        let commands = [
            detach_command_at(&detached_script_path("skein-update"), &sock, "skein-update"),
            alive_command_at(&sock, "skein-update"),
            stop_command_at(&sock, "skein-update"),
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

    /// A warden on a port of its own: `/v1/fleet` answers, `/v1/publish` answers with whatever
    /// `publish` returns (`None` holds the request open for good), and every publish is counted.
    fn warden_at_start(
        publish: impl Fn() -> Option<(u16, String)> + Send + Sync + 'static,
    ) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let publishes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = publishes.clone();
        let publish = std::sync::Arc::new(publish);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let (counted, publish) = (counted.clone(), publish.clone());
                std::thread::spawn(move || {
                    let mut raw = [0u8; 8192];
                    let read = stream.read(&mut raw).unwrap_or(0);
                    let asked = String::from_utf8_lossy(&raw[..read]).to_string();
                    let (code, body) = match asked.split_whitespace().nth(1).unwrap_or("") {
                        "/v1/fleet" => {
                            (200, r#"{"sandboxes":[],"capabilities":["publish"]}"#.into())
                        }
                        "/v1/publish" => {
                            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            match publish() {
                                Some(answer) => answer,
                                None => loop {
                                    std::thread::sleep(Duration::from_secs(3600));
                                },
                            }
                        }
                        _ => (404, r#"{"error":"no such endpoint"}"#.into()),
                    };
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {code} Status\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                });
            }
        });
        (port, publishes)
    }

    /// A once-per-start flag of the test's own, since the real one is the process's.
    fn fresh_start() -> &'static std::sync::atomic::AtomicBool {
        Box::leak(Box::new(std::sync::atomic::AtomicBool::new(false)))
    }

    /// Asks the warden at `port` as a server start would, collecting what the log is given.
    fn start_asking(
        asked: &'static std::sync::atomic::AtomicBool,
        port: u16,
        quietly_for: Duration,
    ) -> (
        Option<std::thread::JoinHandle<()>>,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = said.clone();
        let asking = ask_at_start(
            asked,
            crate::warden_client::Warden::at("127.0.0.1", port),
            "skein-test-fleet".into(),
            7878,
            quietly_for,
            || Ok(()),
            move |line: &str| log.lock().unwrap().push(line.to_string()),
        );
        (asking, said)
    }

    const RAN: &str = r#"{"state":"ran","ok":true,"said":"published"}"#;

    /// A warden nobody answers at does not hold the server's start, and the log says why it waits.
    ///
    /// **What makes this fail**: the ask run on the caller's thread, or its thread joined before
    /// returning — the start then waits as long as the warden's terminal does.
    #[test]
    fn a_warden_that_never_answers_does_not_hold_the_server_start() {
        let (port, publishes) = warden_at_start(|| None);
        let (returned, came_back) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = returned.send(start_asking(fresh_start(), port, Duration::from_millis(200)).1);
        });
        let said = came_back
            .recv_timeout(Duration::from_secs(2))
            .expect("the server start waited on a warden that never answers");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while said.lock().unwrap().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "the log never said it was waiting"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(publishes.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            *said.lock().unwrap(),
            vec!["waiting on the warden to approve the port…".to_string()]
        );
    }

    /// The published line follows the waiting line only after the person approves.
    #[test]
    fn an_ask_a_person_approves_is_waited_on_and_then_announced() {
        let (port, _) = warden_at_start(|| {
            std::thread::sleep(Duration::from_millis(800));
            Some((200, RAN.into()))
        });
        let (asking, said) = start_asking(fresh_start(), port, Duration::from_millis(100));
        asking
            .expect("the first ask of a start was not made")
            .join()
            .unwrap();
        assert_eq!(
            *said.lock().unwrap(),
            vec![
                "waiting on the warden to approve the port…".to_string(),
                "the cockpit's port is published — 127.0.0.1:7878 reaches it now.".to_string(),
            ]
        );
    }

    /// One start asks once, however many times it is told to.
    ///
    /// **What makes this fail**: the once-per-start flag not consulted, so a second call asks the
    /// warden again — and a person at its terminal is asked twice about one port.
    #[test]
    fn a_server_start_asks_the_warden_exactly_once() {
        let (port, publishes) = warden_at_start(|| Some((200, RAN.into())));
        let asked = fresh_start();
        let (first, _) = start_asking(asked, port, Duration::from_secs(30));
        let (second, _) = start_asking(asked, port, Duration::from_secs(30));
        for asking in [first, second].into_iter().flatten() {
            asking.join().unwrap();
        }
        assert_eq!(publishes.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A mapping the warden found in place is the usual start, and it leaves the log alone.
    ///
    /// **What makes this fail**: `already` read as a publish that ran, which announces a mapping
    /// nobody made at every start.
    #[test]
    fn a_mapping_already_in_place_is_asked_about_and_announces_nothing() {
        let (port, publishes) = warden_at_start(|| {
            Some((
                200,
                r#"{"state":"already","ok":true,"said":"7878:7878/tcp is already published for skein-test-fleet, so nothing was asked and nothing ran"}"#.into(),
            ))
        });
        let (asking, said) = start_asking(fresh_start(), port, Duration::from_secs(30));
        asking
            .expect("the first ask of a start was not made")
            .join()
            .unwrap();
        assert_eq!(publishes.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(*said.lock().unwrap(), Vec::<String>::new());
    }

    /// A refusal is logged as the prompt a person would be shown, naming what the warden said.
    #[test]
    fn a_refused_ask_logs_the_prompt_and_is_not_repeated() {
        let (port, publishes) = warden_at_start(|| {
            Some((
                409,
                r#"{"state":"refused","error":"the person declined"}"#.into(),
            ))
        });
        let asked = fresh_start();
        let (asking, said) = start_asking(asked, port, Duration::from_secs(30));
        asking
            .expect("the first ask of a start was not made")
            .join()
            .unwrap();
        assert!(start_asking(asked, port, Duration::from_secs(30))
            .0
            .is_none());
        let said = said.lock().unwrap();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("The warden was asked first: the person declined"),
            "{said:?}"
        );
        assert_eq!(publishes.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// With no warden answering, a start asks nothing and says nothing — today's behaviour.
    ///
    /// **What makes this fail**: asking without first seeing a warden there, which turns the
    /// transport error into a prompt block in the log of every start on a machine with no warden.
    #[test]
    fn with_no_warden_a_server_start_asks_nothing_and_says_nothing() {
        // A port that was just bound and let go, so nothing is listening on it.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (asking, said) = start_asking(fresh_start(), port, Duration::from_secs(30));
        asking
            .expect("the first ask of a start was not made")
            .join()
            .unwrap();
        assert_eq!(*said.lock().unwrap(), Vec::<String>::new());
    }

    /// A doorway that does not hold the port refuses the ask before the warden is asked (§9.4).
    #[test]
    fn a_port_the_doorway_does_not_hold_is_not_asked_for() {
        let (port, publishes) = warden_at_start(|| Some((200, RAN.into())));
        let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = said.clone();
        ask_at_start(
            fresh_start(),
            crate::warden_client::Warden::at("127.0.0.1", port),
            "skein-test-fleet".into(),
            7878,
            Duration::from_secs(30),
            || Err("not held".to_string()),
            move |line: &str| log.lock().unwrap().push(line.to_string()),
        )
        .expect("the first ask of a start was not made")
        .join()
        .unwrap();
        assert_eq!(*said.lock().unwrap(), vec!["not held".to_string()]);
        assert_eq!(publishes.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// **The cockpit's supervisor is started one way, and stopped one way** (SKEIN-1202, and
    /// SKEIN-1317 for its log).
    ///
    /// `start_server` built the supervisor loop in Rust while start-door.sh typed it again in
    /// shell, and a test compared the two; both call `src/door.sh`'s `skein_door_start` now, and
    /// `stop_server` calls its `skein_door_stop`. What each assertion catches:
    /// - `start_server` or `stop_server` not running door.sh — a start or a stop typed beside it;
    /// - either supervisor started with another log file or another cap, so one path is unlogged;
    /// - a second copy of the loop anywhere under `src/`, `warden/src/`, `tools/` or in
    ///   `bootstrap.sh` outside its copy of door.sh: a line that runs the doorway with `python3`, or
    ///   that carries the loop's back-off.
    ///
    /// That the loop it starts does run, log and stop is
    /// `a_supervisor_stops_when_the_script_it_restarts_is_gone` and `tests/fleet_move.rs`, for real.
    #[test]
    fn the_supervisor_is_started_and_stopped_one_way() {
        let _g = crate::testutil::env_lock();
        let tmp = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", tmp.join("fleet"))
            .set("SKEIN_HOME", tmp.join("home"));
        let start = start_server_script();
        assert!(
            start.starts_with(DOOR_SH),
            "start_server does not run src/door.sh, so its supervisor is not start-door.sh's"
        );
        assert!(
            start.contains(&format!(
                "skein_door_start {} {} {} ",
                sh_quote(&server_tmux_sock()),
                sh_quote(&server_doorway_path()),
                server_sandbox_port()
            )) && start.ends_with(&format!(
                "{} {SERVER_LOG_MAX}",
                sh_quote(&server_log_path())
            )),
            "start_server does not start door.sh's supervisor logging into server.log:\n{start}"
        );
        let stop = stop_server_script();
        assert!(
            stop.starts_with(DOOR_SH) && stop.contains("\nskein_door_stop "),
            "stop_server does not end the cockpit through src/door.sh:\n{stop}"
        );

        let bootstrap = include_str!("../../bootstrap.sh");
        assert!(
            bootstrap.contains(&format!("\nlog_max={SERVER_LOG_MAX}\n")),
            "start-door.sh's cap is not fleet::SERVER_LOG_MAX"
        );
        assert!(
            bootstrap.contains(
                "skein_door_start \"$sock\" \"$doorway\" \"$port\" \"$server\" \"$stamp\" \
                 \"$skein_home\" \"$private/fenced\" \\\n    \"$skein_home/server.log\" \"$log_max\""
            ),
            "start-door.sh does not start door.sh's supervisor logging into the volume's server.log"
        );

        // Spelled in pieces so these lines are not themselves ones the scan finds.
        let backoff = format!("-lt 5 ] && {} 2", "sleep");
        let mut copies = Vec::new();
        for (rel, line) in script_lines_outside_door_sh() {
            if line.contains(&backoff) || runs_a_doorway(&line) {
                copies.push(format!("{rel}: {}", line.trim()));
            }
        }
        assert!(
            copies.is_empty(),
            "the cockpit's supervisor loop is written outside src/door.sh — call skein_door_start \
             instead:\n{}",
            copies.join("\n")
        );
    }

    /// Whether `line` runs a doorway with python: `python3`, then a word naming a doorway.
    fn runs_a_doorway(line: &str) -> bool {
        let mut words = line.split_whitespace();
        while let Some(w) = words.next() {
            if w.ends_with("python3") {
                if let Some(next) = words.clone().next() {
                    if next.to_ascii_lowercase().contains("doorway") {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Every line of every script skein ships or runs — `bootstrap.sh`, and the `.rs`, `.sh` and
    /// `.py` files under `src/`, `warden/src/` and `tools/` — except `src/door.sh`, bootstrap.sh's
    /// copy of it, and comment lines, as `(path, line)`.
    fn script_lines_outside_door_sh() -> Vec<(String, String)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![root.join("bootstrap.sh")];
        let mut dirs = vec![
            root.join("src"),
            root.join("warden/src"),
            root.join("tools"),
        ];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p
                    .extension()
                    .is_some_and(|x| x == "rs" || x == "sh" || x == "py")
                {
                    files.push(p);
                }
            }
        }
        assert!(files.len() > 100, "the walk found {} files", files.len());
        let mut lines = Vec::new();
        for f in &files {
            let rel = f.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if rel == "src/door.sh" {
                continue;
            }
            let text = std::fs::read_to_string(f).unwrap();
            let outside = match (text.find(DOOR_COPY_BEGIN), text.find(DOOR_COPY_END)) {
                (Some(b), Some(e)) => format!("{}{}", &text[..b], &text[e..]),
                _ => text,
            };
            for line in outside.lines() {
                let l = line.trim_start();
                if l.starts_with('#') || l.starts_with("//") {
                    continue;
                }
                lines.push((rel.clone(), line.to_string()));
            }
        }
        lines
    }

    const DOOR_COPY_BEGIN: &str = "# >>> door.sh";
    const DOOR_COPY_END: &str = "# <<< door.sh\n";

    /// **No process skein ends is found by its command line** (SKEIN-1202).
    ///
    /// `pkill` matches a pattern against a process's name or, with `-f`, its whole command line, so
    /// it ends whatever else matches: `stop_server` ended any process that mentioned the doorway's
    /// or the server's path, and a box's shell or editor can. skein ends a process by the pid it
    /// recorded or the group it made (`util::end_group`, `src/door.sh`'s `skein_door_stop`).
    ///
    /// The one `pkill` left is a line skein hands a person rather than runs:
    /// `warden_client::Act::Untunnel`'s, which ends an `ssh` the person started themselves, so
    /// there is no pid skein could know. It is anchored at the command's first word, `ssh`, so a
    /// process that merely mentions the forward does not match it
    /// (`machine::tunnel`'s `the_line_that_ends_a_forgotten_tunnel_ends_its_ssh_and_no_other`).
    ///
    /// **What would make this fail:** a `pkill` on any non-comment line in a scanned file other
    /// than those two, `pgrep` included, since its pids are a pattern's answer too.
    #[test]
    fn no_process_is_ended_by_a_pattern_over_its_command_line() {
        // The Untunnel line, and the test that runs it.
        const PERMITTED: &[&str] = &["src/warden_client.rs", "src/machine/tunnel.rs"];
        let mut found = Vec::new();
        for (rel, line) in script_lines_outside_door_sh() {
            if PERMITTED.contains(&rel.as_str()) {
                continue;
            }
            if line
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|w| w == concat!("pk", "ill") || w == concat!("pg", "rep"))
            {
                found.push(format!("{rel}: {}", line.trim()));
            }
        }
        assert!(
            found.is_empty(),
            "a process is ended by a pattern over its command line — record its pid instead:\n{}",
            found.join("\n")
        );
    }

    /// **The doorway is found, and reloaded, one way** (SKEIN-1199).
    ///
    /// Rust reloaded it with `pkill -USR1 -f` on a command-line pattern while `start-door.sh` sent
    /// `kill -USR1` to the stamp's pid: two answers to "which process is the doorway". Both now run
    /// `src/door.sh`. What each assertion catches:
    /// - a Rust script that stops starting with `door.sh` — a reload re-typed beside it;
    /// - `start-door.sh`'s copy edited, or `door.sh` edited and not pasted into it;
    /// - a `SIGUSR1` sent from anywhere else under `src/` or in `bootstrap.sh`, `pkill` included.
    ///
    /// That the reload reaches the doorway at all, with and without its stamp, is
    /// `tests/fleet_move.rs`, against a real doorway.
    #[test]
    fn the_doorway_is_found_one_way() {
        // The scripts name fleet paths, which refuse to resolve in an unpinned test; nothing is
        // run and nothing is written, so any directory that is not a live fleet will do.
        let _g = crate::testutil::env_lock();
        let tmp = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", tmp.join("fleet"))
            .set("SKEIN_HOME", tmp.join("home"));
        for (who, script) in [
            ("door_pid", door_pid_script(server_sandbox_port())),
            ("reload_server", reload_command()),
        ] {
            assert!(
                script.starts_with(DOOR_SH),
                "{who} does not run src/door.sh, so it can pick a different process from start-door.sh"
            );
        }

        const BEGIN: &str = DOOR_COPY_BEGIN;
        const END: &str = DOOR_COPY_END;
        let bootstrap = include_str!("../../bootstrap.sh");
        assert_eq!(
            bootstrap.matches(BEGIN).count(),
            1,
            "bootstrap.sh must carry exactly one copy of src/door.sh, inside start-door.sh"
        );
        let begin = bootstrap.find(BEGIN).unwrap();
        let body = begin + bootstrap[begin..].find('\n').unwrap() + 1;
        let end = body
            + bootstrap[body..]
                .find(END)
                .expect("start-door.sh opens its copy of src/door.sh and never closes it");
        assert!(
            bootstrap[body..end] == *DOOR_SH,
            "start-door.sh's copy of src/door.sh differs from the file. Edit src/door.sh and paste \
             it between the markers, whole."
        );

        // Spelled in two pieces so this line is not itself one the scan finds.
        let signal = format!("kill -{}", "USR1");
        let senders: Vec<String> = script_lines_outside_door_sh()
            .into_iter()
            .filter(|(_, line)| line.contains(&signal))
            .map(|(rel, line)| format!("{rel}: {}", line.trim()))
            .collect();
        assert!(
            senders.is_empty(),
            "the doorway is signalled outside src/door.sh — call skein_door_reload instead:\n{}",
            senders.join("\n")
        );
    }

    /// **A stop ends the doorway and its children by pid, and nothing else that looks like it**
    /// (SKEIN-1202). Run against the real `src/door.sh`, with the supervisor's sockets absent, so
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
        let tmp = crate::testutil::tempdir();
        let doorway = tmp.join("server-doorway.py");
        let stamp = tmp.join("server.door");
        let child_pid = tmp.join("child.pid");
        let port = 47919;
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
            .arg(format!(
                "{DOOR_SH}\nskein_door_stop {} {port} {} {} {}",
                sh_quote(&stamp.to_string_lossy()),
                sh_quote(&doorway.to_string_lossy()),
                sh_quote(&tmp.join("absent.tmux").to_string_lossy()),
                sh_quote(&tmp.join("absent-too.tmux").to_string_lossy()),
            ))
            .output()
            .expect("run src/door.sh");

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
    /// own, AND its command line the doorway's. Run against the real src/door.sh, with the
    /// supervisor's sockets absent, so the stamp is the only way to a pid.
    ///
    /// A pid is a number the kernel hands out again. A doorway killed without clearing its stamp
    /// leaves one naming whatever process is given that pid next, and SIGUSR1's default action ends
    /// most processes — so a reload trusting the pid alone kills a stranger.
    ///
    /// **What would make this fail:** deleting the command-line check from `skein_stamped_door`
    /// (in both copies, so the copy test above stays green) — the stranger gets the signal. Or
    /// deleting the port check — the doorway stamped for another port gets it. The last case is
    /// the control: the same process, stamped for its own port, IS signalled, so the two refusals
    /// are not a script that signals nothing.
    #[test]
    fn a_stale_stamp_does_not_signal_whatever_now_has_its_pid() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let tmp = crate::testutil::tempdir();
        let doorway = tmp.join("server-doorway.py");
        let stamp = tmp.join("server.door");
        let absent = tmp.join("no-supervisor.tmux");
        let port = 47917;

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
        let reload = || {
            Command::new("sh")
                .arg("-c")
                .arg(format!(
                    "{DOOR_SH}\nskein_door_reload {} {port} {} {}",
                    crate::util::sh_quote(&stamp.to_string_lossy()),
                    crate::util::sh_quote(&doorway.to_string_lossy()),
                    crate::util::sh_quote(&absent.to_string_lossy()),
                ))
                .output()
                .expect("run src/door.sh")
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
            if out.status.success() {
                return Err(format!(
                    "skein_door_reload reported a reload with no doorway to reload: {}",
                    String::from_utf8_lossy(&out.stdout)
                ));
            }
            // The doorway, stamped for a port it does not hold.
            std::fs::write(&stamp, format!("{} {}\n", door.id(), port + 1)).unwrap();
            let out = reload();
            if signalled(&door_marker) || out.status.success() {
                return Err(
                    "a stamp for another port was believed, and its doorway was sent \
                            SIGUSR1"
                        .into(),
                );
            }
            // The control: the same doorway, stamped for this port.
            std::fs::write(&stamp, format!("{} {port}\n", door.id())).unwrap();
            let out = reload();
            if !signalled(&door_marker) || !out.status.success() {
                return Err(format!(
                    "the doorway holding this port by its stamp was not signalled, so the refusals \
                     above prove nothing: {}",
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

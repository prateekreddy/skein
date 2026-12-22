//! Starting a visiting box (SKEIN-1742): the box another machine's heavy job runs in, and nothing a
//! box of a person's repo is given beyond its namespace, its cgroup and its own tools area.
//!
//! [`crate::repos::visiting`] says what one is and whose. This is the start, and it is
//! [`start_box`]'s with every step that hands a box something left out: no clone (its files arrive
//! from the sending machine, `crate::jobs::remote`), no store probe (it has none), no token
//! (`gitgate::refresh_tokens` is not called, and its repo has no identity besides), no standing
//! rules, no launch spec, no provisioning (the kit installs the agent's hooks and links the store),
//! and no git identity. What is left is the launcher, which reads `SKEIN_BOX_VISITING` from
//! [`session_script`], and the placement record, with [`crate::place::Purpose::Visiting`].
//!
//! **No agent.** The launcher starts the one session every box has, `skein-shell`, running a login
//! shell, and nothing here asks for an agent's. A job runs in a window of that session
//! ([`open_window`]).

use super::*;

/// Bring the visiting box `v` up, or leave it as it is when its session is already alive: it is
/// kept between jobs so its build output stays warm.
pub fn start_visiting_box(v: &crate::repos::visiting::Visiting) -> Result<(), String> {
    let raw = v.box_name.as_str();
    let Some(name) =
        Name::new(raw).filter(|n| crate::repos::visiting::for_box(n).as_ref() == Some(v))
    else {
        return Err(format!("{raw} is not a visiting box skein made"));
    };
    let name = &name;
    crate::fence::ensure_may_start(&skein_home())?;
    refuse_a_repurpose(name, crate::place::Purpose::Visiting)?;
    // Settled as `start_box` settles it (SKEIN-1893): the box's liveness and its disk are older than
    // this start however it ends. Without it the board kept the sweep from before the start, so a
    // visiting box that had just come up read as not running until the next sweep (SKEIN-1901's
    // test found it, reading the new box's row straight after the start).
    performing(crate::operation::BoxLifecycle::Start, || {
        start_visiting_box_inner(name)
    })?;
    // As `start_box` does on success (SKEIN-1916): a launch that never ran may have left a reason
    // for this name, and the box is up now.
    super::start::forget_start_failure(name);
    Ok(())
}

/// [`start_visiting_box`] once the box is known to be a visiting one and this fleet's to start.
fn start_visiting_box_inner(name: &Name) -> Result<(), String> {
    let sandbox = fleet_sandbox();
    ensure_fleet(&sandbox)?;
    let fleet = sandbox_itself(&sandbox);
    let (_, has_session) = box_progress(&fleet, name)?;
    if has_session && place_of(name).is_some() {
        return Ok(());
    }
    let (launched, born, (ns_pid, generation, ns_start)) = if has_session {
        (None, None, adopt_anchor(&sandbox, name)?)
    } else {
        let spec = BoxSpec::for_box(name, &mut say_on_stderr);
        let out = fleet.exec(
            &spec.render(name, "skein-shell", "exec bash -l"),
            Duration::from_secs(120),
        )?;
        spec.tell_notice(name, &mut say_on_stderr);
        let pid = anchor_from_launch(&out)?;
        let (generation, start) = stamp_anchor(&sandbox, name, pid)?;
        (Some(out), Some(spec.born(name)), (pid, generation, start))
    };
    record_place(
        name,
        &PlaceRecord {
            sandbox: sandbox.clone(),
            ns_pid,
            home: sandbox_home(&fleet)?,
            tree: format!("{}/tree", box_root(name)),
            sock: box_sock(name),
            generation,
            ns_start,
            launcher: launched
                .as_deref()
                .map(launcher_from_launch)
                .unwrap_or_default(),
            ceiling: launched
                .as_ref()
                .map(|_| ceiling_said(name))
                .unwrap_or_default(),
            scoped: born.as_ref().map(|b| b.scoped),
            exposure: born.as_ref().map(|b| b.exposure.spelled().to_string()),
            telemetry: born.as_ref().map(|b| b.telemetry),
            signals: launched.as_ref().and_then(|_| signals_said(name)),
            versions: born.as_ref().map(|b| b.versions.clone()),
            walls: born.as_ref().map(|b| b.walls.clone()),
            // A visiting box is never provisioned, so no kit ran for it (SKEIN-1327).
            kit: None,
            purpose: crate::place::Purpose::Visiting,
        },
    )
}

/// The argv that opens a new window in box `name`'s own session, running `command` in `cwd`.
///
/// **Through the box's tmux server, never a crossing.** The window's process is forked by that
/// server, which is in the box's namespaces *and* its cgroup, and a process cannot leave its
/// parent's cgroup by forking; a crossing (`place::argv`'s `nsenter`) enters the namespaces and not
/// the cgroup (`src/jobs.rs`). The queue's whole accounting rests on the wrapper being in the box's
/// cgroup, so this is the one way a job may be started in a box from outside it.
/// `tests/fleet_launch/visiting.rs` reads the window's cgroup to prove it.
///
/// `-d` so nobody's view moves; `-P -F '#{window_id}'` so the caller learns which window it was;
/// the name is the sending job's id, so a person attached to the box sees whose job it is.
pub fn open_window_argv(sock: &str, window: &str, cwd: &str, command: &[String]) -> Vec<String> {
    let mut argv: Vec<String> = [
        "tmux",
        "-S",
        sock,
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{window_id}",
        "-t",
        "skein-shell:",
        "-n",
        window,
        "-c",
        cwd,
        "--",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    argv.extend(command.iter().cloned());
    argv
}

/// Open a window in box `name`'s session running `command` ([`open_window_argv`]), and answer the
/// window's id.
pub fn open_window(
    name: &Name,
    window: &str,
    cwd: &str,
    command: &[String],
) -> Result<String, String> {
    let place = place_of(name).ok_or_else(|| format!("box {name} is not placed"))?;
    if place.tmux_sock().is_empty() {
        return Err(format!("box {name} has no session socket of its own"));
    }
    let argv = open_window_argv(place.tmux_sock(), window, cwd, command);
    let out = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("running tmux for {name}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{name}'s session would not open a window: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

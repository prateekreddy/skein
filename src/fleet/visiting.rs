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
    let not_one = || format!("{raw} is not a visiting box skein made");
    let name = &Name::new(raw).ok_or_else(not_one)?;
    // Before its record is read: a delete of the box may be under way, and its machine forgotten
    // with it. A box deleted by itself is made again, since the job needs one.
    let _one = super::start::hold_start(name, &mut say_on_stderr);
    if crate::repos::visiting::for_box(name).as_ref() != Some(v) {
        return Err(not_one());
    }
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
    let (_, mut has_session) = box_progress(&fleet, name)?;
    if has_session && place_of(name).is_some() {
        return Ok(());
    }
    if has_session && crate::place::place_recorded_at(name).is_none() {
        end_unrecorded_session(&fleet, name)?;
        has_session = false;
    }
    let (launched, born, (ns_pid, generation, ns_start)) = if has_session {
        (None, None, adopt_anchor(&sandbox, name)?)
    } else {
        super::start::forget_turn_state(name);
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
            scoped: born.as_ref().map(|_| true),
            exposure: born
                .as_ref()
                .map(|b| b.spec.exposure().spelled().to_string()),
            signals: launched.as_ref().and_then(|_| signals_said(name)),
            versions: born.as_ref().map(|b| b.spec.versions.clone()),
            born,
            // A visiting box is never provisioned, so no kit ran for it (SKEIN-1327).
            kit: None,
            purpose: crate::place::Purpose::Visiting,
            telemetry: None,
            walls: None,
        },
    )
}

/// The argv that opens a new window in box `name`'s own session, running `command` in `cwd`.
///
/// **Through the box's tmux server, so the window is in the box's cgroup.** The window's process is
/// forked by that server, which is in the box's namespaces *and* its cgroup, and a process cannot
/// leave its parent's cgroup by forking. A command run by a crossing (`place::argv`'s `nsenter`)
/// is in the namespaces and not the cgroup (`src/jobs.rs`), so a crossing carries only this tmux
/// client in and never the job itself. The queue's whole accounting rests on the wrapper being in
/// the box's cgroup. `tests/fleet_launch/visiting.rs` reads the window's cgroup to prove it.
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

/// How long the box has to open a window. Its server only forks, so this is for a loaded machine.
const OPEN_WINDOW: Duration = Duration::from_secs(60);

/// Open a window in box `name`'s session running `command` ([`open_window_argv`]), and answer the
/// window's id.
///
/// **The tmux client runs inside the box** (ISO-6): the socket is in the box's own writable root,
/// and a tmux client does what the server on it asks, so it is given no more than the box has.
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
    let script = argv
        .iter()
        .map(|word| sh_quote(word))
        .collect::<Vec<_>>()
        .join(" ");
    place
        .exec(&script, OPEN_WINDOW)
        .map(|said| said.trim().to_string())
        .map_err(|why| format!("{name}'s session would not open a window: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Opening a window in a box runs nothing on the box's socket from outside it** (ISO-6).
    ///
    /// What would make it fail: `open_window` starting tmux itself, which never reaches the
    /// crossing below, or running it at fleet scope, whose argv enters no box.
    #[test]
    fn a_window_is_opened_from_inside_the_box() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", dir.join("home"));
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let name = Name::new("visiting-a-b").unwrap();
        crate::place::record_place(
            &name,
            &PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 4242,
                home: "/home/agent".into(),
                tree: format!("{}/tree", box_root(&name)),
                sock: box_sock(&name),
                generation: "boot-a".into(),
                ns_start: 900,
                ..Default::default()
            },
        )
        .unwrap();
        let ran = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let seen = ran.clone();
        let _crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
            seen.lock().unwrap().push(argv.to_vec());
            if !crate::place::seam::asks(argv, &[&["new-window"]]) {
                return None;
            }
            Some(vec!["echo".into(), "@7".into()])
        }));
        let command = ["sh".to_string(), "-c".to_string(), "echo 'a b'".to_string()];
        let window = open_window(&name, "job-j", "/tree", &command);
        assert_eq!(window, Ok("@7".to_string()));
        let ran = ran.lock().unwrap();
        let [argv] = ran.as_slice() else {
            panic!("one crossing, not {ran:?}");
        };
        let enters = argv.iter().position(|w| w.contains("nsenter "));
        let client = argv.iter().position(|w| w.contains(&box_sock(&name)));
        assert!(
            enters.is_some() && enters < client,
            "tmux is run on the box's socket before the box is entered: {argv:?}"
        );
    }
}

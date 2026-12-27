//! Starting a visiting box (SKEIN-1742): the box another machine's heavy job runs in, and nothing a
//! box of a person's repo is given beyond its namespace, its cgroup and its own tools area.
//!
//! [`crate::repos::visiting`] says what one is and whose. Its start walks the steps every start does,
//! and `start/steps.rs` says which it leaves out, and why: each that hands a box something. What is
//! left is bringing the fleet into line, and the launcher, which reads `SKEIN_BOX_VISITING` from
//! [`session_script`].
//!
//! **No agent.** The launcher starts the one session every box has, `skein-shell`, running a login
//! shell, and nothing here asks for an agent's. A job runs in a window of that session
//! ([`open_window`]).

use super::start::steps::{Kind, Start};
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
    if crate::repos::visiting::for_box(name)?.as_ref() != Some(v) {
        return Err(not_one());
    }
    Start {
        purpose: crate::place::Purpose::Visiting,
        ..Start::of(Kind::Visiting, name, None, &mut say_on_stderr)
    }
    .run()
    .map(drop)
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

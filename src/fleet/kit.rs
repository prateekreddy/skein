//! The fleet kit: the scripts embedded in this binary so they can be installed into a sandbox
//! that has never seen this repo.

use super::*;

/// The launcher, embedded so it can be installed into a sandbox that has never seen this repo.
/// The fleet sandbox hosts boxes from *many* repos, so it cannot be served out of any one repo's
/// store — and shipping it through a store would put runtime tooling in shared data besides.
pub(super) const BOX_SESSION_SH: &str = include_str!("../box-session.sh");

/// The launcher's file-writing helpers (`open_new`, `land_new`, `drop_new`), lifted out of it for a
/// test that runs one of its blocks on its own: since SKEIN-1287 every file the launcher writes
/// under a box's root goes through them.
#[cfg(test)]
pub(super) fn launcher_write_helpers() -> String {
    let lines: Vec<&str> = BOX_SESSION_SH.lines().collect();
    ["open_new", "land_new", "drop_new"]
        .iter()
        .map(|name| {
            let from = lines
                .iter()
                .position(|l| l.starts_with(&format!("{name}() {{")))
                .unwrap_or_else(|| panic!("the launcher has no `{name}` any more"));
            let to = from + lines[from..].iter().position(|l| *l == "}").unwrap();
            lines[from..=to].join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n")
}
pub(super) const GIT_CREDENTIAL_SH: &str = include_str!("../git-credential-skein.sh");
/// The docker shim's body (SKEIN-1518, slice 7), which the launcher writes after each box's own
/// three values to make that box's `docker`. Installed beside the launcher, where it reads it.
pub(super) const DOCKER_SHIM_SH: &str = include_str!("../docker-shim.sh");
/// The `gh` shim's body, which the launcher writes after each box's own three values (SKEIN-1518,
/// slice 7). Installed beside the launcher, where it reads it.
pub(super) const GH_SHIM_SH: &str = include_str!("../gh-shim.sh");
/// The `git` shim's body, which the launcher writes after each box's own four values (SKEIN-1518,
/// slice 7). Installed beside the launcher, where it reads it.
pub(super) const GIT_SHIM_SH: &str = include_str!("../git-shim.sh");
/// The `sudo` shim's body, which the launcher writes after each box's own two values (SKEIN-1518,
/// slice 7). Installed beside the launcher, where it reads it.
pub(super) const SUDO_SHIM_SH: &str = include_str!("../sudo-shim.sh");
/// The `rustup` shim's body, which the launcher writes after each box's own values (SKEIN-1518,
/// slice 7). Installed beside the launcher, where it reads it.
pub(super) const RUSTUP_SHIM_SH: &str = include_str!("../rustup-shim.sh");
/// The fleet sandbox's own sbx kit — one startup command, and the only thing in that sandbox that
/// survives its own restart.
///
/// **Here rather than in `kit`, and the module gate is what said so.** `fleet` already depends on
/// `kit`, so a `kit` that reached back for [`fleet_root`] would close a cycle between them. The
/// dependency runs one way and this is the side that owns the fleet.
const FLEET_KIT_SPEC_YAML: &str = include_str!("../fleet-kit-spec.yaml");

/// The marker the spec carries in place of the fleet root, which is not a compile-time fact:
/// `$SKEIN_FLEET_ROOT` overrides `/boxes`, and the test suite depends on that seam.
const FLEET_KIT_ROOT_MARKER: &str = "@SKEIN_FLEET_ROOT@";

/// The fleet kit spec, with the fleet root filled in.
///
/// `pub` because a test compares these bytes to the copy a run of `bootstrap.sh` writes. Two writers is a
/// necessity ([`ensure_fleet_kit`]) and drift between them is how one quietly starts installing a
/// kit that parses and does nothing.
pub fn fleet_kit_spec() -> String {
    FLEET_KIT_SPEC_YAML.replace(FLEET_KIT_ROOT_MARKER, &fleet_root())
}

/// Where the fleet kit lives, for the callers that only need to name it.
///
/// Separate from [`ensure_fleet_kit`] because [`create_argv`] must stay a pure function of the
/// config: it is called in tests, in [`create_line`] to render a command for a person to *read*,
/// and twice more to actually build a fleet. A path-builder that wrote to disk as a side effect of
/// being displayed would be a surprise in the one place whose whole job is showing somebody what
/// will run.
///
/// **On the volume, because the path has to be right on the HOST.** `sbx create --kit <path>` runs
/// wherever `sbx` is, which is never inside the fleet; `skein_home` resolves to the volume's own
/// absolute path in both deployments (`config::volume_marker`), so this one string is valid to the
/// host that runs the create and to the in-fleet skein that composes it.
pub fn fleet_kit_dir() -> std::path::PathBuf {
    crate::state::home::fleet_kit(&crate::config::skein_home())
}

/// Write the fleet kit, and answer with the path `--kit` is given.
pub fn ensure_fleet_kit() -> Result<std::path::PathBuf, String> {
    let kit = fleet_kit_dir();
    std::fs::create_dir_all(&kit).map_err(|e| format!("mkdir {}: {e}", kit.display()))?;
    let spec = kit.join("spec.yaml");
    std::fs::write(&spec, fleet_kit_spec())
        .map_err(|e| format!("write {}: {e}", spec.display()))?;
    Ok(kit)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::testutil::*;

    /// **The launcher asks whether a box is running by connecting, and runs no tmux client**
    /// (ISO-6). Its own lines are run here, up to the one that removes a dead box's socket.
    ///
    /// What would make it fail: a tmux client on the box's socket, or a check that takes a socket
    /// nothing listens on for a running box, or a running box for a stopped one.
    #[test]
    fn the_launcher_asks_whether_a_box_runs_without_a_tmux_client() {
        let dir = crate::testutil::tempdir();
        let (bin, sock) = (dir.join("bin"), dir.join("session.sock"));
        std::fs::create_dir_all(&bin).unwrap();
        let ran = dir.join("tmux-ran");
        let stub = format!("#!/bin/sh\ntouch {}\n", sh_quote(&ran.to_string_lossy()));
        std::fs::write(bin.join("tmux"), stub).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(bin.join("tmux"), mode).unwrap();
        let from = BOX_SESSION_SH
            .find("# Starting a box is not the same as adding a session to one.")
            .expect("the launcher's check");
        let to = BOX_SESSION_SH[from..]
            .find("\nrm -f \"$sock\"")
            .expect("where it removes a dead box's socket");
        let ask = || {
            std::process::Command::new("bash")
                .args(["-c", &BOX_SESSION_SH[from..from + to]])
                .env("box", "web-main")
                .env("sock", &sock)
                .env(
                    "PATH",
                    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
                )
                .output()
                .unwrap()
        };
        assert_eq!(ask().status.code(), Some(0), "no socket: {:?}", ask());
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let said = ask();
        assert_eq!(said.status.code(), Some(4), "{said:?}");
        assert!(String::from_utf8_lossy(&said.stderr).contains("web-main is already running"));
        drop(listener);
        assert!(sock.exists());
        assert_eq!(ask().status.code(), Some(0), "nothing listens: {:?}", ask());
        assert!(!ran.exists(), "it ran a tmux client on the box's socket");
    }

    /// The create attaches the fleet kit, and attaches it where sbx will read it.
    ///
    /// Two halves, and the second is the one this file has already got wrong once. sbx's usage is
    /// `sbx create [flags] AGENT PATH...`, so a flag placed after `shell` is not a flag — it is an
    /// argument to the shell, and the sandbox is created without it while the command still
    /// succeeds. `the_create_publishes_the_cockpits_port_and_the_readme_agrees` exists because `-p`
    /// landed there; a kit landing there would be a fleet that silently never serves after a
    /// restart, which is precisely the fault it is meant to cure.
    #[test]
    fn the_create_attaches_the_fleet_kit_before_the_agent() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);
        let argv = create_argv("skein-fleet", &["/h/.skein".to_string()]);
        // Read while `SKEIN_HOME` still points where the argv was built. Both sides of this
        // comparison resolve the volume at the moment they are called, so clearing it first would
        // compare two different fleets and fail on a correct argv.
        let expected = fleet_kit_dir().to_string_lossy().into_owned();
        std::env::remove_var("SKEIN_HOME");

        let at = argv.iter().position(|a| a == "--kit").unwrap_or_else(|| {
            panic!(
                "the create attaches no kit, so nothing runs at sandbox start and every restart \
                 leaves the fleet installed and not serving: {argv:?}"
            )
        });
        assert_eq!(
            argv.get(at + 1).map(String::as_str),
            Some(expected.as_str()),
            "the --kit path is not the directory `ensure_fleet_kit` writes: {argv:?}"
        );
        let agent = argv
            .iter()
            .position(|a| a == "shell")
            .expect("the create names no agent");
        assert!(
            at < agent,
            "--kit comes after `shell`, where sbx reads it as an argument to the shell rather than \
             as a flag — the sandbox is created with no kit and the command still succeeds: {argv:?}"
        );
    }

    /// **The kit's startup command actually opens the door, and is silent when there is nothing to
    /// open.**
    ///
    /// Asserted by RUNNING it rather than by reading it. The whole class of bug this closes is a
    /// command line that looks right and does not work, so a test that only inspected the YAML
    /// would be the same mistake one layer up.
    ///
    /// Two states, and the second is the one that would break a fresh install: between `sbx create`
    /// and `bootstrap.sh` there is no `.skein` at all, and a startup command that failed there would
    /// make a brand-new sandbox look broken at the one moment nobody can tell a missing feature from
    /// a missing install.
    // Deliberately NOT gated to Linux. Everything here is POSIX — `fs::write`, a mode bit, and a
    // `bash -c` with a `[ -x ]` test — so the assertion holds wherever skein is developed, and the
    // startup command sbx will run is checked on the machine of whoever is changing it.
    #[test]
    fn the_kits_startup_opens_the_door_and_says_nothing_when_there_is_no_install() {
        let _g = crate::testutil::env_lock();
        let root = crate::testutil::tempdir();
        let root = root.as_ref() as &std::path::Path;
        std::env::set_var("SKEIN_FLEET_ROOT", root);
        let spec = fleet_kit_spec();
        std::env::remove_var("SKEIN_FLEET_ROOT");

        // The command sbx would run, taken out of the spec rather than retyped.
        let line = spec
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("- '")
                    .and_then(|r| r.strip_suffix('\''))
            })
            .expect("the fleet kit carries no `bash -c` line for sbx to run");
        assert!(
            line.contains(&root.display().to_string()),
            "the kit's command does not name this fleet's root, so it would run somebody else's \
             door: {line}"
        );

        let run = || {
            std::process::Command::new("bash")
                .arg("-c")
                .arg(line)
                .output()
                .expect("bash ran the kit's startup command")
        };

        // 1. No install yet. It must succeed and do nothing — see the doc above.
        let out = run();
        assert!(
            out.status.success(),
            "the kit's startup failed on a sandbox that has not been bootstrapped yet, so a fresh \
             create looks broken: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        // 2. An install. A stand-in for start-door.sh, because what is under test is whether the
        //    kit REACHES it — start-door.sh's own behaviour is
        //    `the_door_is_a_file_the_install_runs_rather_than_a_passage_of_the_install`'s job.
        let door = root.join(".skein/start-door.sh");
        std::fs::create_dir_all(door.parent().unwrap()).unwrap();
        crate::testutil::write_executable(
            &door,
            format!(
                "#!/usr/bin/env bash\necho opened > {}\n",
                root.join("ran").display()
            ),
        );
        let out = run();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            std::fs::read_to_string(root.join("ran"))
                .unwrap_or_default()
                .trim(),
            "opened",
            "the kit's startup did not run the door script, so nothing puts the cockpit back after \
             a restart"
        );
    }

    /// `sudo` in a box explains itself instead of failing incomprehensibly — and only in a box.
    ///
    /// Two halves, and shipping either alone is worse than shipping neither:
    ///
    /// 1. **Written but never bound** is this repo's most-repeated bug — a thing installed on disk
    ///    that nothing ever reaches. The shim would sit in `$root/bin` while every agent kept
    ///    reading "owned by uid 65534, should be 0" and kept trying to chown it.
    /// 2. **Bound too widely** would be far worse than the problem it fixes. The sandbox's own
    ///    `sudo` is what `ensure_substrate` installs tmux and jq with — the very substrate this
    ///    message tells people to ask for. Shadowing it fleet-wide would stop new sandboxes being
    ///    provisioned at all, and the shim's own advice would become impossible to follow.
    #[test]
    fn sudo_in_a_box_says_why_rather_than_failing_in_hex() {
        let launcher = BOX_SESSION_SH;
        // The body the launcher writes after the box's own values (SKEIN-1518, slice 7).
        let shim = SUDO_SHIM_SH;
        assert!(
            shim.contains("does not work inside a box"),
            "the shim no longer says what happened"
        );
        assert!(
            shim.contains("--user") && shim.contains("substrate"),
            "a refusal with no way forward is the error message it replaced: {shim}"
        );
        // Written and bound, inside the namespace only, by `skein box-start --bwrap`
        // (`boxstart::sudo_binds`): `a_sudo_it_cannot_shim_is_left_alone_rather_than_breaking_the_box`
        // below runs it. The mount list is applied by the box's bwrap and by nothing else, so being
        // in it is exactly the scope this needs.
        assert!(
            !launcher.contains("chmod 755 /usr/bin/sudo")
                && !launcher.contains("rm -f /usr/bin/sudo"),
            "the sandbox's real sudo must be left alone — ensure_substrate provisions with it"
        );
        // The launcher is bash (it uses arrays); a shim that only parses under bash would still be
        // run by /bin/sh as `sudo`, so it is checked with the shell that will actually execute it.
        let checked = std::process::Command::new("sh")
            .arg("-n")
            .arg("/dev/stdin")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .and_then(|mut c| {
                use std::io::Write;
                c.stdin.take().unwrap().write_all(shim.as_bytes())?;
                c.wait()
            });
        assert!(
            checked.map(|s| s.success()).unwrap_or(false),
            "the shim is not a valid POSIX shell script, so `sudo` would fail on a syntax error \
             instead of explaining anything"
        );
    }

    /// The shim is skipped rather than allowed to fail, because failing here stops the box starting.
    ///
    /// bwrap cannot mount a file onto a symlink, and on Debian `sudo` is one
    /// (`/usr/bin/sudo` → `/etc/alternatives/sudo` → `/usr/bin/sudo.ws`). Binding the name instead
    /// of the resolved binary makes bwrap try to *create* the destination, which fails on a
    /// `/usr/bin` no unprivileged user can write — and takes the whole box down with it:
    ///
    /// ```text
    /// bwrap: Can't create file at /usr/bin/sudo: No such file or directory
    /// ```
    ///
    /// That is the trade this shim must never make. A worse error message is a nuisance; a box that
    /// will not start is an outage. So every uncertain step skips, and this proves it skips on the
    /// shape that actually broke it, then that the case it is for is written and bound: the shim
    /// in the box's `bin`, mode 755, with the box and the launcher a shell reads back and
    /// `sudo-shim.sh` after them, bound from its own descriptor over the RESOLVED `sudo`
    /// (`boxstart::sudo_binds`, SKEIN-1518 slice 9 step 4).
    ///
    /// What makes it fail: a dangling or absent `sudo` bound, the link bound rather than what it
    /// resolves to, the shim written but not bound, or a launcher a shell reads back differently.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_sudo_it_cannot_shim_is_left_alone_rather_than_breaking_the_box() {
        use super::super::boxstart::{sudo_binds, Held};
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir();
        let root = std::fs::canonicalize::<&std::path::Path>(dir.as_ref()).unwrap();
        let (path, bin) = (root.join("path"), root.join("bin"));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let launcher = root.join("a box's launcher.sh");
        std::fs::write(&launcher, "").unwrap();
        let launcher = launcher.to_string_lossy().into_owned();
        let held = Held::open_path(&bin).unwrap();
        let run = |sudo_is: &dyn Fn(&std::path::Path)| -> Vec<String> {
            let _ = std::fs::remove_file(path.join("sudo"));
            let _ = std::fs::remove_file(bin.join("sudo"));
            sudo_is(&path);
            sudo_binds(
                "web-main",
                &launcher,
                &held,
                "/boxes",
                &path.to_string_lossy(),
            )
            .expect("a sudo shim that could be written was refused")
        };

        // The shape that broke it: a name that resolves to nothing.
        let dangling = run(&|p| {
            std::os::unix::fs::symlink("/nonexistent/sudo.ws", p.join("sudo")).unwrap();
        });
        assert_eq!(
            dangling,
            Vec::<String>::new(),
            "a dangling sudo was bound anyway"
        );
        // A name that resolves to something that is not a file.
        let a_dir = run(&|p| std::os::unix::fs::symlink(p, p.join("sudo")).unwrap());
        assert_eq!(
            a_dir,
            Vec::<String>::new(),
            "a sudo that is a directory was bound"
        );
        // No sudo at all: nothing to shim, and nothing written.
        assert_eq!(
            run(&|_| {}),
            Vec::<String>::new(),
            "bound a sudo that is not there"
        );
        assert!(
            !bin.join("sudo").exists(),
            "a shim was written with no sudo to cover"
        );

        // And the case it is actually for — bound, at the RESOLVED binary rather than at the link.
        let real = path.join("sudo.ws");
        std::fs::write(&real, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        let present =
            run(&|p| std::os::unix::fs::symlink(p.join("sudo.ws"), p.join("sudo")).unwrap());
        assert_eq!(present.len(), 3, "{present:?}");
        assert_eq!(present[0], "--ro-bind-fd");
        assert_eq!(
            present[2],
            real.to_string_lossy(),
            "bound at the link, not at the binary"
        );
        let fd: i32 = present[1].parse().unwrap();
        let bound = std::fs::read_to_string(format!("/proc/self/fd/{fd}")).unwrap();
        // SAFETY: the descriptor sudo_binds left open for bwrap, owned by nothing else here.
        unsafe { libc::close(fd) };
        let written = std::fs::read_to_string(bin.join("sudo")).unwrap();
        assert_eq!(
            bound, written,
            "the file bound is not the shim written into the box's bin"
        );
        assert_eq!(
            std::fs::metadata(bin.join("sudo"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!(
                "{}\nprintf '%s\\0%s' \"$skein_box\" \"$skein_launcher\"",
                written.lines().take(3).collect::<Vec<_>>().join("\n")
            ))
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("web-main\0{launcher}"),
            "the shim files through a launcher or a box other than its own"
        );
        assert_eq!(written.splitn(4, '\n').nth(3), Some(SUDO_SHIM_SH));
    }
}

//! Where skein's own files live in the sandbox, and building and installing the server there
//! (`bootstrap.sh` and the build scripts).

use super::*;

/// The install, as one downloadable file — and the only implementation of the build.
///
/// At the repo ROOT rather than under `src/`, because its path is a published interface: a person
/// installs skein by fetching it raw from GitHub, so moving it breaks the line in the README and
/// every line anyone has pasted anywhere else.
const BOOTSTRAP_SH: &str = include_str!("../../bootstrap.sh");

/// Where the server binary is installed inside the fleet sandbox. Beside the launcher for the same
/// reason everything else is: the fleet root belongs to skein and outlives every box.
pub fn server_path() -> String {
    format!("{}/.skein/skein-server", fleet_root())
}

/// Where each build is installed, one directory per build (SKEIN-1557, TARGET.md outcome 1b).
/// [`server_path`] and [`skein_cli_path`] are links into the one [`current_release_link`] names.
pub fn releases_dir() -> String {
    format!("{}/.skein/releases", fleet_root())
}

/// The link naming the release the doorway starts.
pub fn current_release_link() -> String {
    format!("{}/.skein/current", fleet_root())
}

/// The link naming the release the doorway starts instead when the current one never answers.
pub fn previous_release_link() -> String {
    format!("{}/.skein/previous", fleet_root())
}

/// Where the doorway writes what it did when a new build never answered (src/server-doorway.py,
/// `record`), and where `bootstrap.sh` removes it at the next install's swap.
pub fn release_state_path() -> String {
    format!("{}/.skein/release-state", fleet_root())
}

/// `release-state` as written, or `None` when there is none: nothing has happened to a release
/// since the last install, which removes it. Only the event is read: which build failed, why, and
/// who rolled back. The `serving` and `previous` lines the doorway and `bootstrap.sh` still write,
/// for the install's own closing message, are not read here: which build serves is the running
/// binary and the links ([`release_shown`], `crate::state::release`).
///
/// Read through the file's own mtime for `at`, since each writer, the doorway, `bootstrap.sh` and
/// [`roll_releases`], replaces the file in one rename and nothing else touches it.
pub fn recorded_release_state() -> Option<crate::state::release::Declared> {
    let path = release_state_path();
    let text = std::fs::read_to_string(&path).ok()?;
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let at = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or_default();
    Some(crate::state::release::Declared {
        state: field("state"),
        failed: field("failed"),
        failed_build: field("failed_build"),
        failed_why: field("failed_why"),
        previous_why: field("previous_why"),
        at,
    })
}

/// **What the Update pane is told about skein's own release** (SKEIN-1516): the record's event,
/// only while the build answering, `running`, and the two links bear it out, with what serves read
/// from the `current` link ([`crate::state::release::derive`]). `None` when nothing happened, or
/// what the record says is no longer true of what serves.
pub fn release_shown(running: &str) -> Option<crate::state::release::Shown> {
    use crate::state::release::{derive, Linked, Observed};
    let linked = |link: &str| {
        linked_release(link).map(|r| Linked {
            name: r.name,
            build: r.build,
        })
    };
    derive(
        &recorded_release_state()?,
        &Observed {
            running: running.to_string(),
            current: linked(&current_release_link()),
            previous: linked(&previous_release_link()),
        },
    )
}

/// `release-state`'s `state` when a person rolled back from the cockpit (SKEIN-1877), distinct
/// from the doorway's `rolled-back`, which it writes when a new build never answered.
pub const ROLLED_BACK_BY_PERSON: &str = "rolled-back-by-person";

/// `release-state`'s `state` when an update's new build answered and its new doorway did not, so
/// `bootstrap.sh` renamed `server-doorway.py.previous` back into place and reloaded it (SKEIN-1886).
/// Only the doorway is the old one; the build serving is the new one.
pub const DOORWAY_RESTORED: &str = "doorway-restored";

/// A release one of the two links names: its directory's name and the build it says it is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Release {
    /// The directory's name under [`releases_dir`]: a revision, or `before-releases`.
    pub name: String,
    /// What its `build` file says, which is what the build answers on `/api/health`; the name when
    /// it has none.
    pub build: String,
}

/// The release `link` names, or `None` when it names none with a server in it.
fn linked_release(link: &str) -> Option<Release> {
    let target = std::fs::read_link(link).ok()?;
    let dir = std::path::Path::new(link).parent()?.join(&target);
    if !dir.join("skein-server").is_file() {
        return None;
    }
    let name = dir.file_name()?.to_string_lossy().into_owned();
    let build = std::fs::read_to_string(dir.join("build"))
        .map(|b| b.trim().to_string())
        .unwrap_or_default();
    Some(Release {
        build: if build.is_empty() {
            name.clone()
        } else {
            build
        },
        name,
    })
}

/// The release [`previous_release_link`] names, which a Roll back would start, or `None` when
/// there is none to go to.
pub fn previous_release() -> Option<Release> {
    linked_release(&previous_release_link())
}

/// Which way a person's roll went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rolled {
    /// To the build before: `release-state` now says [`ROLLED_BACK_BY_PERSON`].
    Back,
    /// To the newer build again, after a roll back or a fall-back: `release-state` is removed,
    /// as a successful install removes it.
    Forward,
}

/// Why [`roll_releases`] changed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollRefused {
    /// No `previous` link, or it names no release with a server in it.
    NothingToRollTo,
    /// `previous` is not the release the person was offered: another roll, an install or a
    /// fall-back has moved the links since the page read them.
    Moved,
}

/// A person's Roll back, or Roll forward (SKEIN-1877): `current` and `previous` change places, and
/// `release-state` says what was done. Nothing is started here; the caller reloads the doorway,
/// which starts whatever `current` names.
///
/// `to` is the release the person was shown, so a page read before the links moved cannot swap
/// them a second time.
///
/// **Back or forward is read off the two releases, never off `release-state`** (SKEIN-1970): a roll
/// is forward when `previous` was installed after `current` ([`installed_at`]), which is the case
/// after a person's roll back and after the doorway's own fall-back, and then the file is removed;
/// otherwise it is back, and the file records that a person rolled back. The record used to decide
/// it, and nothing removes the record when it stops being true, so a stale `rolled-back` turned a
/// roll back into a "forward" that removed the record and left the pane saying nothing. The running
/// build's stamp cannot order two builds (it is `git describe`, not a date), so it is not asked.
///
/// Each link is replaced by a rename of a link made beside it, as `bootstrap.sh`'s `relink` and
/// the doorway's `swap` do it, so a reader never finds a link missing.
pub fn roll_releases(to: &str) -> Result<Rolled, RollRefused> {
    let back = previous_release().ok_or(RollRefused::NothingToRollTo)?;
    if back.name != to {
        return Err(RollRefused::Moved);
    }
    let current_link = current_release_link();
    let previous_link = previous_release_link();
    let (Ok(current), Ok(previous)) = (
        std::fs::read_link(&current_link),
        std::fs::read_link(&previous_link),
    ) else {
        return Err(RollRefused::NothingToRollTo);
    };
    let forward = match (installed_at(&current_link), installed_at(&previous_link)) {
        (Some(now), Some(before)) => before > now,
        // A release whose server cannot be read is no newer than anything: the roll is back.
        _ => false,
    };
    let relink = |link: &str, target: &std::path::Path| -> Result<(), RollRefused> {
        let staged = format!("{link}.new");
        let _ = std::fs::remove_file(&staged);
        std::os::unix::fs::symlink(target, &staged)
            .and_then(|_| std::fs::rename(&staged, link))
            .map_err(|_| RollRefused::NothingToRollTo)
    };
    relink(&previous_link, &current)?;
    relink(&current_link, &previous)?;
    let path = release_state_path();
    if forward {
        let _ = std::fs::remove_file(&path);
        return Ok(Rolled::Forward);
    }
    // Only the event: which build serves and which one a roll forward starts are the links, read
    // where they are ([`release_shown`]).
    let text = format!("state={ROLLED_BACK_BY_PERSON}\n");
    let staged = format!("{path}.new");
    if std::fs::write(&staged, text)
        .and_then(|_| std::fs::rename(&staged, &path))
        .is_err()
    {
        // The links have moved and the doorway will start the build the person chose; only the
        // pane's line about it is lost, so this is not a refusal.
        eprintln!("skein: rolled back, but could not write {path}");
    }
    Ok(Rolled::Back)
}

/// When the release `link` names was installed: its `skein-server`'s mtime. `bootstrap.sh` copies
/// each build's server into a release of its own without keeping the file's time, so the copy is
/// dated by the install; the release it makes of an install from before releases links or copies
/// the old binary keeping its time, so it is older still. A roll moves only links, and the doorway
/// writes only `answered` beside the server, so nothing after the install moves it.
fn installed_at(link: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(std::path::Path::new(link).join("skein-server"))
        .and_then(|m| m.modified())
        .ok()
}

/// Where `bootstrap.sh` records the memory and CPUs somebody stated at install.
pub fn fleet_size_path() -> String {
    format!("{}/.skein/fleet-size", fleet_root())
}

/// The size somebody stated, as `(memory, cpus)`, or `None` when nobody ever did.
///
/// **The file's existence is the answer, not the numbers in it.** `Config::fleet_memory` reads back
/// this build's `26g` on a fleet nobody configured — that is what [`crate::config::configured_field`]
/// exists to see past — and `fleet_cpus` is empty on every fleet made before the gate existed. This
/// file is only written after `bootstrap.sh` has checked a stated size against what the sandbox
/// actually has, so it is the one record that means "a person decided this, and it was true".
///
/// Shell-shaped rather than JSON because the writer is `bootstrap.sh`, which runs before there is
/// any skein to parse it with.
pub fn recorded_fleet_size() -> Option<(String, String)> {
    let text = std::fs::read_to_string(fleet_size_path()).ok()?;
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    Some((field("memory=")?, field("cpus=")?))
}

/// Where the `skein` CLI is installed inside the fleet sandbox — **beside the server, and that
/// adjacency is load-bearing**.
///
/// [`crate::sandbox::skein_exe`] spells `skein` as the sibling of the running executable, on the
/// premise that "the two binaries are built and installed together". That is true of a cargo build
/// directory and was false of this install, which built and copied `--bin skein-server` alone: the
/// sibling lookup found nothing, fell back to the bare name, and nothing named `skein` is on a
/// sandbox's `$PATH` either. So `launch_command_as` produced `skein start <box> …` and every box start
/// in-fleet died on `sh: skein: command not found` — which is the exact failure `skein_exe`'s doc
/// comment describes and believed it had closed.
pub fn skein_cli_path() -> String {
    format!("{}/.skein/skein", fleet_root())
}

/// Where skein's own checkout lives inside the sandbox, so the sandbox can build the server it
/// runs (SKEIN-448, under SKEIN-312: nothing is built or run on the host).
///
/// Under the fleet root's `.skein` **for a security reason and not for tidiness**, and that is the
/// whole of this item. `box-session.sh` puts a tmpfs over the fleet root and binds `.skein` back
/// **read-only** into every box, so anything here is readable by a box and writable by none.
pub fn skein_source_path() -> String {
    format!("{}/.skein/src", fleet_root())
}

/// Where the Rust toolchain that builds skein lives — and **why it is not the sandbox's own**.
///
/// The sandbox may have its own `~/.cargo` and `~/.rustup`, and using them would be the obvious
/// thing. But the sandbox's own `$HOME` is shadowed by every box's private home, and
/// docs/decisions/a-box-is-covered-not-enumerated.md's rule is that **no shared writable path may contain anything another box executes.** A
/// server built with a toolchain a box could reach puts the process holding `credentials/`,
/// `github-pats/` and the API token downstream of a compiler that box can overwrite. The fleet
/// root's `.skein` is the one place every box gets read-only.
///
/// So `CARGO_HOME` and `RUSTUP_HOME` are pointed here explicitly. Doing nothing is the unsafe
/// option, which is exactly the kind of default worth a paragraph.
pub fn skein_toolchain_path() -> String {
    format!("{}/.skein/toolchain", fleet_root())
}

/// Where the socket-holder is installed.
pub fn server_doorway_path() -> String {
    format!("{}/.skein/server-doorway.py", fleet_root())
}

/// The line a person types on their computer to run `command` where skein runs, or `None` where
/// the computer has no way in ([`crate::place::Way::exec`]).
pub fn on_the_host(command: &str) -> Option<String> {
    let exec = crate::place::Way::here().exec?;
    Some(exec(&crate::place::fleet_sandbox(), command))
}

/// The script `bootstrap.sh` leaves beside the binaries, which puts the cockpit's door back: run at
/// every sandbox start, and by a person. It also puts back the link [`stop_serving`] takes away.
pub fn start_door_path() -> String {
    format!("{}/.skein/start-door.sh", fleet_root())
}

/// Where the doorway records that it holds the cockpit's port.
///
/// The distinction this file exists to make is between *something answers on the port* and *the
/// doorway answers on the port* — a squatter satisfies the first, and publishing the cockpit's
/// mapping to one is exactly how the browser hands it the fleet token (docs/decisions/the-cockpit-port-is-never-free.md). A TCP connect cannot
/// tell them apart; a pid that is alive and is this doorway can.
pub fn server_door_stamp_path() -> String {
    format!("{}/.skein/server.door", fleet_root())
}

/// The tmux socket the server session lives on. **Under [`fleet_private_dir`] — ISO-3, answered.**
///
/// It sat beside `private/` rather than in it for most of a year, in the half of `.skein` every box
/// can read, and the hole that left is not one a mode bit narrows: a read-only bind mount refuses
/// nothing at all to a socket, and tmux admits a client whose peer uid matches its own, which every
/// box's does under one fleet-wide uid. So every box could `connect()` to the session supervising
/// the cockpit, and tmux honours `MSG_SHELL` and `MSG_EXEC` — `run-shell` at fleet scope, from any
/// box. `tests/isolation_bwrap/private.rs::a_box_cannot_connect_to_the_fleets_tmux_socket` is the
/// check, and it asks the kernel rather than a bind list.
///
/// Moving it costs nothing on the skein side, which was true the whole time it did not move: every
/// caller reaches it at *sandbox* scope, outside every box, where the launcher's tmpfs never
/// applies. What held it here was that the path is spelled twice more in `bootstrap.sh`, which
/// installs the fleet and starts the same session from shell before any Rust exists to ask — and
/// moving one spelling without the other gives a fleet two tmux servers and two doorways contending
/// for the cockpit's port, which is worse than the exposure. So they moved in one commit, and
/// `a_bootstrap_run_by_hand_puts_everything_where_skein_looks_for_it` is what fails if they ever
/// stop agreeing.
///
/// **`private/` has to exist before tmux can bind here**, which is not true of the path this
/// replaces: `.skein` is made by `bootstrap.sh` long before anything starts a session. [`start_server`]
/// and `start-door.sh` each `mkdir -p` it on the line above their `tmux -S`.
///
/// **Eight bytes longer, and a unix socket path is 108** (SKEIN-442, where a deep checkout put the
/// per-box socket over the limit and the launcher died with `File name too long`). Measured rather
/// than assumed, at the longest realistic fleet roots: `/boxes` gives 33; `tests/fleet_move.rs`'s
/// `/var/tmp/skein-move-it-<pid>/boxes` gives 63; the browser tier's default
/// `/var/tmp/skein-uifix/<prefix>-<pid>-XXXXXX/fleet` gives 88 at its longest prefix. The binding
/// constraint is still the *box* socket, `<fleet root>/<box>/session.sock`, which is longer than
/// this for any box name over twelve characters and is what `tests/ui/onboarding.mjs` projects
/// against its own limit.
pub fn server_tmux_sock() -> String {
    server_tmux_sock_in(&fleet_root())
}

/// [`server_tmux_sock`] against a fleet root that is not `$SKEIN_FLEET_ROOT` — see
/// [`fleet_private_dir_in`] for why a parameter and not a literal, which is a question this path in
/// particular has already answered the expensive way.
pub fn server_tmux_sock_in(fleet_root: &str) -> String {
    format!("{}/server.tmux", fleet_private_dir_in(fleet_root))
}

/// The port the cockpit listens on **inside** the sandbox. 7878 because that is the number every
/// browser bookmark and README already carries; `$SKEIN_SERVER_PORT` overrides it in the same
/// spirit as `$SKEIN_FLEET_ROOT` — without the seam this path could only be exercised against a
/// real sandbox, and binding the real 7878 in a test collides with a real cockpit.
pub fn server_sandbox_port() -> u16 {
    std::env::var("SKEIN_SERVER_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7878)
}

/// The repository the sandbox builds skein from. Public by default, because the owner's install
/// story is "download one file, run one sbx command" and a default that needs a credential is not
/// that. `$SKEIN_SOURCE_URL` overrides — a fork, or a private mirror the sandbox has been given an
/// `sbx secret` for.
///
/// **The one the installed skein was built from, where there is a checkout to say**: its `origin`,
/// which `bootstrap.sh` sets. The variable was the install's, and a server started again by the
/// sandbox does not have it, so the page then compared with the public repository while Update
/// fetched the checkout's (SKEIN-2077).
pub fn skein_source_url() -> String {
    let built_from = std::process::Command::new("git")
        .args(["-C", &skein_source_path(), "config", "--local"])
        .args(["--get", "remote.origin.url"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string());
    built_from
        .into_iter()
        .chain(std::env::var("SKEIN_SOURCE_URL").ok())
        .find(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "https://github.com/prateekreddy/skein.git".to_string())
}

/// Which revision to build. A branch, tag or sha — whatever `git checkout` takes.
///
/// **Empty by default, and that is the answer rather than a missing one.** Empty means "whatever
/// the remote's HEAD is", which is what a bare `git clone` already takes, so there is no branch
/// name here to be right about. The literal that used to be here was `main`, and this repo has no
/// `main`: the documented install 404ed fetching the bootstrap and then failed the clone
/// (SKEIN-461). A default branch is also not skein's to choose — it is a property of whatever
/// remote [`skein_source_url`] points at, including a fork.
///
/// The one last built, which `bootstrap.sh` records in `source-ref`, for the reason
/// [`skein_source_url`] gives; the variable where nothing is recorded.
pub fn skein_source_ref() -> String {
    std::fs::read_to_string(format!("{}/.skein/source-ref", fleet_root()))
        .ok()
        .or_else(|| std::env::var("SKEIN_SOURCE_REF").ok())
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

/// Stop the detached session named `session` and the process group it runs — nothing else — for
/// the Update pane's Cancel (SKEIN-1037). `Ok` once the session is gone, whether this stopped it or
/// it had already ended.
///
/// **Exact, and only what that session started.** `=session` is tmux's exact-match form: a bare
/// `-t skein-update` also resolves to any session whose name merely *begins* that way. What is
/// signalled is the pane's own process group — the pane's process is a session leader, so the run
/// and everything under it share the group and nothing outside it does — with SIGTERM, before the
/// session is ended. Ending the session alone sends only SIGHUP, which anything started under
/// `nohup` ignores. No `pkill`, no pattern. `crate::update`'s `cancel_stops_the_named_run…` test runs these bytes
/// against a real tmux beside a session whose name begins the same.
///
/// Beside the build script rather than beside `detach_named` and `detached_alive` only because
/// those live in a file another piece of work is changing as this is written; the three are one
/// family and belong together.
pub fn stop_detached(sandbox: &str, session: &Name) -> Result<(), String> {
    sandbox_itself(sandbox)
        .exec(
            &stop_command_at(&detached_tmux_sock(), session),
            Duration::from_secs(30),
        )
        .map(|_| ())
}

/// What [`stop_detached`] runs, against the detached runs' socket `sock` — named with `-S` on both
/// calls, never left to `$TMUX` (see [`detached_tmux_sock`]).
pub(super) fn stop_command_at(sock: &str, session: &Name) -> String {
    let sock = sh_quote(sock);
    let exact = sh_quote(&format!("={session}"));
    let pane = sh_quote(&format!("={session}:"));
    // `display-message` rather than `list-panes`: it answers for exactly one target and fails,
    // rather than listing nothing, when the target is not there. A pid that is not a number is not
    // signalled, because `kill -- -` of an empty string would be a different command.
    format!(
        "pid=$(tmux -S {sock} display-message -p -t {pane} '#{{pane_pid}}' 2>/dev/null) || exit 0\n\
         case \"$pid\" in '' | *[!0-9]*) exit 0 ;; esac\n\
         kill -TERM -- \"-$pid\" 2>/dev/null\n\
         tmux -S {sock} kill-session -t {exact} 2>/dev/null\n\
         exit 0\n"
    )
}

/// ALL of `bootstrap.sh`, for [`crate::update`] (SKEIN-1031; `update::run_script` says why), with
/// skein's own values for what it reads from the environment ahead of it.
///
/// **One implementation of the build.** A person installing skein downloads `bootstrap.sh` and
/// hands it to `sbx exec` (SKEIN-449); the cockpit upgrading itself runs the copy
/// this server was built with, which hands over to the fetched version's own. This used
/// to be a Rust transcription of those steps, and a transcription of a build is right on the day it
/// is written: the two would have drifted at the first change to either, and the way that failure
/// presents is an upgrade producing a different binary from an install.
///
/// The paths are passed as environment rather than interpolated, because the script must run with
/// no skein to ask — it is the first thing that runs on a fresh sandbox.
/// `a_bootstrap_run_by_hand_puts_everything_where_skein_looks_for_it` asserts the shell derives the
/// same paths this module does, by running it.
///
/// There was a second caller that stopped it at the build, for fleet creation. Nothing called it and
/// it went (SKEIN-1201); `SKEIN_BOOTSTRAP_STOP_AFTER=build` is still `bootstrap.sh`'s own, for a hand
/// run and for its tests.
pub fn build_script_for_update() -> String {
    format!(
        "{exports}\n{BOOTSTRAP_SH}",
        exports = bootstrap_env()
            .iter()
            .map(|(k, v)| format!("{k}={}\nexport {k}", sh_quote(v)))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// **The `sudo` on these tests' `$PATH` runs the command it was asked to, whatever options come
    /// in front of it** (SKEIN-811).
    ///
    /// The four bootstrap tests below install it, and it used to be `exec "$@"` — right only while
    /// `bootstrap.sh` put nothing before the command. With `-n` there, `exec -n mkdir …` fails and
    /// the `case "$1"` the escalation test dispatches on sees `-n` instead of `mkdir`, so both
    /// shapes are asserted: the command runs, and the line before it saw the command.
    ///
    /// **What makes it fail:** `sudo_stub` without `sudo_drops_its_own_options!()` — the `-n` half
    /// then neither marks nor makes, and the first assertion names the argv.
    #[test]
    fn the_sudo_stand_in_runs_the_command_whatever_options_come_first() {
        let scratch = tempdir();
        let bin = scratch.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let saw = scratch.join("saw-mkdir");
        let sudo = bin.join("sudo");
        crate::testutil::write_executable(
            &sudo,
            format!(
                "#!/bin/sh\n{}\n",
                sudo_stub(&format!(
                    "case \"$1\" in mkdir) echo \"$*\" >> {} ;; esac",
                    saw.display()
                ))
            ),
        );

        for (argv, made) in [
            ("sudo -n mkdir -p made-with-n", "made-with-n"),
            ("sudo -n -E mkdir -p made-with-two", "made-with-two"),
            ("sudo mkdir -p made-bare", "made-bare"),
        ] {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(argv)
                .current_dir(&scratch)
                .env("PATH", format!("{}:{}", bin.display(), env!("PATH")))
                .output()
                .unwrap();
            let marks = std::fs::read_to_string(&saw).unwrap_or_default();
            assert!(
                out.status.success() && scratch.join(made).is_dir(),
                "`{argv}` did not run its command through the stand-in: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                marks.lines().any(|l| l == format!("mkdir -p {made}")),
                "the line before the command saw something other than the command for `{argv}`: \
                 {marks:?}"
            );
        }
    }

    /// Nothing the sandbox builds skein with is writable by a box.
    ///
    /// This is SKEIN-448's whole point, and the failure it guards against is quiet: build the
    /// server with the sandbox's own `~/.cargo` and everything works, for ever, while the process
    /// holding `credentials/` and the API token is compiled by a toolchain every box can rewrite
    /// (docs/decisions/a-box-is-covered-not-enumerated.md — "no shared writable path may contain anything another box executes").
    /// There is no symptom. There is only the property, so the property is what is asserted.
    ///
    /// What is asserted here is the placement; whether the launcher delivers it, a box seeing
    /// `.skein` and unable to write it, is `tests/isolation_bwrap/cover.rs`'s
    /// `a_box_can_read_what_skein_was_built_from_and_cannot_write_it`, against real bwrap.
    #[test]
    fn nothing_the_sandbox_builds_skein_with_is_writable_by_a_box() {
        let _env = env_lock();
        // A fixture root, not `/boxes`, which a test may not pin (SKEIN-676). The assertions below
        // are relative to `fleet_root()` and `$HOME`, so the fixture asks the same question.
        let fixture = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", &fixture);

        // Two things can go wrong. Anywhere under the sandbox's own `$HOME` is shadowed by each
        // box's private home, so it is no place for skein's toolchain. And the fleet root's
        // `.skein` is the one place boxes get read-only, so being merely outside a box's home is
        // not enough: `/tmp` is outside it too, and every box can write there.
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/agent".into());
        for path in [skein_source_path(), skein_toolchain_path()] {
            assert!(
                !path.starts_with(&format!("{home}/")),
                "{path} is under the sandbox's own home, which every box's private home shadows"
            );
            assert!(
                path.starts_with(&format!("{}/.skein/", fleet_root())),
                "{path} is outside the fleet root's .skein, which is the directory boxes get \
                 read-only — being merely unshared is not the same as being unwritable"
            );
        }
    }

    /// **Nothing here reaches the machine's apt** (SKEIN-1903).
    ///
    /// bootstrap.sh installs whichever of `cc`, `git`, `tmux`, `curl`, `python3` and `jq` its PATH
    /// lacks, with a real `sudo -n apt-get`, and a test's PATH ends in the compile-time one. So on a
    /// machine missing one of them, a unit test ran apt as root wherever sudo needs no password,
    /// which a CI runner is. Each is stood in, recording, in `bin` (the test brings its own `git`):
    /// `curl` refuses, because nothing before the build may download, and the others succeed.
    /// [`sudo_refuses`] is the other half, for a test that has no `sudo` of its own.
    fn apt_has_nothing_to_do(bin: &std::path::Path, log: &std::path::Path) {
        for (name, exit) in [
            ("cc", 0),
            ("tmux", 0),
            ("python3", 0),
            ("jq", 0),
            ("curl", 1),
        ] {
            let at = bin.join(name);
            crate::testutil::write_executable(
                &at,
                format!(
                    "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> {log}\nexit {exit}\n",
                    log = log.display()
                ),
            );
        }
    }

    /// A `sudo` that records and refuses, so a test whose fleet root is writable can say it never
    /// escalated: the line it leaves in `log` is what [`never_escalated`] looks for.
    fn sudo_refuses(bin: &std::path::Path, log: &std::path::Path) {
        let at = bin.join("sudo");
        crate::testutil::write_executable(
            &at,
            format!(
                "#!/bin/sh\nprintf 'sudo %s\\n' \"$*\" >> {log}\necho 'sudo: the stand-in \
                 refuses: a unit test does not escalate' >&2\nexit 1\n",
                log = log.display()
            ),
        );
    }

    /// Assert that nothing in `ran` (a stub log) is a `sudo`, naming what was asked if one is.
    #[track_caller]
    fn never_escalated(ran: &str) {
        let asked: Vec<&str> = ran.lines().filter(|l| l.starts_with("sudo ")).collect();
        assert!(
            asked.is_empty(),
            "the bootstrap reached for sudo, which outside this test is the real machine's (an \
             apt-get install as root, wherever sudo needs no password): {asked:?}"
        );
    }

    /// A size declaration, and the machine it is a declaration *about*, for the bootstrap tests
    /// that are not asking about sizing.
    ///
    /// The gate refuses an install whose memory and CPUs were never stated, so every test that runs
    /// [`BOOTSTRAP_SH`] has to state them. The reason this is a helper rather than three `.env`
    /// calls is the second half: it pins the **machine** as well as the claim. Left to read the real
    /// `/proc/meminfo` and the real `nproc`, these tests pass on the laptop they were written on and
    /// refuse on the next one — and they proved it, by reading the developer's own 11-CPU sandbox
    /// and their live `config.json` the first time the gate ran under them.
    ///
    /// `nproc` is stubbed into the same `bin` the other stubs go in, so it is found the same way.
    fn stated_size(
        bin: &std::path::Path,
        scratch: &std::path::Path,
    ) -> Vec<(&'static str, String)> {
        let at = bin.join("nproc");
        crate::testutil::write_executable(&at, "#!/bin/sh\necho 4\n");
        // 4 GiB exactly, against a declared 4g: the gate allows the VM's own overhead below the
        // number asked for, and nothing above it.
        let meminfo = scratch.join("meminfo");
        std::fs::write(&meminfo, "MemTotal:        4194304 kB\n").unwrap();
        vec![
            ("SKEIN_MEMINFO", meminfo.to_string_lossy().into_owned()),
            ("SKEIN_FLEET_MEMORY", "4g".to_string()),
            ("SKEIN_FLEET_CPUS", "4".to_string()),
        ]
    }

    /// Memory and CPUs must be *stated*, and the statement is checked against the sandbox.
    ///
    /// sbx fixes both at create and has no resize, so getting them wrong costs the sandbox and every
    /// box checkout on its disk — and omitting the flags is not an error, it is sbx quietly taking
    /// half the host's memory and all of its cores. The gate exists so that cannot happen silently.
    ///
    /// **Stating alone would be a rubber stamp**, so the third and fourth cases matter most: a
    /// create that forgot `-m` and an exec that claims `26g` are a matched pair of assertions about
    /// a sandbox that has neither, and it is what the sandbox HAS that is permanent.
    ///
    /// The `cargo` assertions are the ones a refactor would break. A refusal that arrives after the
    /// build is a refusal that cost the build, and this gate sits where it does on purpose — so the
    /// test pins both directions: nothing compiled when it refused, and something did when it did
    /// not. Without the second, a gate that refused every install would pass this test.
    #[test]
    fn an_install_whose_size_was_never_stated_refuses_before_it_builds() {
        let scratch = crate::testutil::tempdir();

        // Each case gets its own fleet root, so `fleet-size` written by one cannot answer for the
        // next — which is exactly the mistake the gate's own three-source precedence could hide.
        let run = |case: &str, cpus: &str, mem_kb: u64, env: Vec<(&str, &str)>| {
            let root = scratch.join(case);
            let (ok, said, ran) = install_sized(&root, "sbx", cpus, mem_kb, env);
            (ok, said, ran, root)
        };

        // 4 GiB in kB, and the same figure a little short of it: a VM keeps some of its own memory
        // back (247 MiB of a 26g fleet, measured), so the gate allows below and never above.
        const FOUR_GIB_KB: u64 = 4 * 1024 * 1024;

        let (ok, said, ran, _) = run("unstated", "4", FOUR_GIB_KB, vec![]);
        assert!(
            !ok,
            "an install that stated no size was allowed to proceed:\n{said}"
        );
        assert!(
            said.contains("never stated"),
            "the refusal did not say the size was never stated:\n{said}"
        );
        assert!(
            !ran.contains("cargo"),
            "the size was refused only AFTER the build ran, which is the cost the gate's placement \
             exists to avoid:\n{ran}"
        );

        let (ok, said, ran, _) = run(
            "wrong-cpus",
            "4",
            FOUR_GIB_KB,
            vec![("SKEIN_FLEET_MEMORY", "4g"), ("SKEIN_FLEET_CPUS", "2")],
        );
        assert!(
            !ok,
            "a fleet claiming 2 CPUs on a 4-CPU sandbox was allowed:\n{said}"
        );
        assert!(
            said.contains("asked for 2 CPUs and has 4"),
            "the refusal did not name both CPU counts:\n{said}"
        );
        assert!(
            !ran.contains("cargo"),
            "it built before refusing the CPU count:\n{ran}"
        );

        let (ok, said, _, _) = run(
            "wrong-memory",
            "4",
            FOUR_GIB_KB,
            vec![("SKEIN_FLEET_MEMORY", "26g"), ("SKEIN_FLEET_CPUS", "4")],
        );
        assert!(
            !ok,
            "a fleet claiming 26g on a 4 GiB sandbox was allowed:\n{said}"
        );
        assert!(
            said.contains("asked for 26g"),
            "the refusal did not name the memory it was told to expect:\n{said}"
        );

        // Stated, correct, and the build proceeds — without this the three refusals above would all
        // pass against a gate that simply never let anything through.
        let (ok, said, ran, root) = run(
            "stated",
            "4",
            FOUR_GIB_KB,
            vec![("SKEIN_FLEET_MEMORY", "4g"), ("SKEIN_FLEET_CPUS", "4")],
        );
        assert!(ok, "a correctly stated size was refused:\n{said}");
        assert!(
            ran.contains("cargo"),
            "a stated, matching size did not reach the build:\n{ran}"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".skein/fleet-size")).unwrap_or_default(),
            "memory=4g\ncpus=4\n",
            "the size that was checked was not recorded, so `skein doctor` cannot tell a chosen \
             size from one sbx picked"
        );
    }

    /// The bootstrap up to its build, with git and cargo stubbed, in the fleet at `root`: on a
    /// machine of this `way`, CPU count and memory, with `env` stated. Whether it succeeded, what it
    /// said, and what it ran.
    fn install_sized(
        root: &std::path::Path,
        way: &str,
        cpus: &str,
        mem_kb: u64,
        env: Vec<(&str, &str)>,
    ) -> (bool, String, String) {
        let marks = root.join("marks");
        std::fs::create_dir_all(&marks).unwrap();
        crate::testutil::mark_way(&marks, way);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = root.join("ran.log");
        let stub = |name: &str, body: &str| {
            let at = bin.join(name);
            crate::testutil::write_executable(
                &at,
                format!(
                    "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> {log}\n{body}\n",
                    log = log.display()
                ),
            );
        };
        stub("nproc", &format!("echo {cpus}"));
        apt_has_nothing_to_do(&bin, &log);
        sudo_refuses(&bin, &log);
        stub(
            "git",
            "case \"$*\" in *rev-parse*) echo deadbee ;; esac\nexit 0",
        );
        stub(
            "cargo",
            &format!(
                "mkdir -p {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\nexit 0",
                src = root.join(".skein/src").display(),
            ),
        );
        let meminfo = root.join("meminfo");
        std::fs::write(&meminfo, format!("MemTotal: {mem_kb} kB\n")).unwrap();

        let mut cmd = std::process::Command::new("bash");
        cmd.arg("-c")
            .arg(BOOTSTRAP_SH)
            .env("PATH", format!("{}:{}", bin.display(), env!("PATH")))
            .env_remove("BASH_ENV")
            .env_remove("SKEIN_FLEET_MEMORY")
            .env_remove("SKEIN_FLEET_CPUS")
            .env("SKEIN_FLEET_ROOT", root)
            .env("SKEIN_LXC_PROBE_ROOT", &marks)
            .env("SKEIN_HOME", root.join("home"))
            .env("SKEIN_MEMINFO", &meminfo)
            .env("SKEIN_BOOTSTRAP_STOP_AFTER", "build");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("bootstrap.sh ran");
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        never_escalated(&ran);
        (out.status.success(), said, ran)
    }

    /// **An Update after a resize goes on where a host command resizes, and records the new size**
    /// (SKEIN-2079). An Update states no size, so the gate reads the one the last install recorded.
    ///
    /// What would make it fail: that record checked against the resized machine, which stops every
    /// Update after `skein-fleet resize` or `incus config set`; the record left at the old size; the
    /// check dropped for an sbx sandbox, or for a size stated for this run; or a refusal that sends
    /// a person to another way's commands.
    #[test]
    fn an_update_after_a_resize_in_place_goes_on_and_records_the_new_size() {
        const GIB_KB: u64 = 1024 * 1024;
        let scratch = crate::testutil::tempdir();
        let stated = |mem, cpus| vec![("SKEIN_FLEET_MEMORY", mem), ("SKEIN_FLEET_CPUS", cpus)];
        let other = |way: &str| match way {
            "vm" => ["sbx ", "incus "],
            "incus" => ["sbx ", "skein-fleet resize"],
            _ => ["incus ", "skein-fleet resize"],
        };
        for way in crate::place::WAYS.map(|way| way.key) {
            let resize = match way {
                "vm" => "skein-fleet resize --cpus N",
                "incus" => "incus config set ",
                "sbx" => "sbx rm ",
                other => panic!("bootstrap.sh does not know {other}"),
            };
            let root = scratch.join(way);
            let (ok, said, _) = install_sized(&root, way, "4", 4 * GIB_KB, stated("4g", "4"));
            assert!(ok, "{way}: the first install was refused:\n{said}");

            let size = || std::fs::read_to_string(root.join(".skein/fleet-size")).unwrap();
            let update = vec![("SKEIN_BOOTSTRAP_FROM", "update")];
            let (ok, said, _) = install_sized(&root, way, "6", 8 * GIB_KB, update);
            if way == "sbx" {
                assert!(!ok, "{way}: a sandbox of another size was not refused");
                assert!(said.contains(resize), "{way}: {said}");
                assert_eq!(size(), "memory=4g\ncpus=4\n");
            } else {
                assert!(ok, "{way}: the Update after a resize was refused:\n{said}");
                assert_eq!(size(), "memory=8192m\ncpus=6\n", "{way}");
            }

            let (ok, said, _) = install_sized(&root, way, "6", 8 * GIB_KB, stated("8g", "2"));
            assert!(
                !ok,
                "{way}: a stated CPU count the machine lacks was let by"
            );
            assert!(said.contains("asked for 2 CPUs and has 6"), "{way}: {said}");
            assert!(said.contains(resize), "{way}: {said}");
            for program in other(way) {
                assert!(!said.contains(program), "{way} is told {program}: {said}");
            }
        }
    }

    /// The bootstrap, RUN — with git and cargo stubbed, because the only parts this machine
    /// cannot do are the network fetch and a cold Rust build.
    ///
    /// This used to assert substrings of a script Rust built. That could only ever check that the
    /// text said the right thing; it could not check that the text *works*, and the text is now a
    /// file a person downloads and runs by hand, where "works" is the entire requirement. So the
    /// stubs record their argv and the assertions are about what actually happened: where cargo was
    /// pointed, what it was asked to build, and where the binary ended up.
    ///
    /// The two variables are the whole security property and they fail **silently**: unset, the
    /// build succeeds against the sandbox's own toolchain under its home, which `box-session.sh`
    /// bound read-write into every box until SKEIN-1350 (docs/decisions/a-box-is-covered-not-enumerated.md).
    #[test]
    fn the_bootstrap_builds_with_the_private_toolchain_and_renames_the_binary_into_place() {
        // The root is pinned in THIS process as well as in the two children below, and the lock is
        // what lets it be. The children always carried it; the two `skein_cli_path`/`server_path`
        // assertions at the end are resolved here, and with the variable unset they were answered
        // `/boxes/.skein/…` — a pair of paths under the live fleet, agreeing with each other for a
        // reason that had nothing to do with what this test installed. `util::fleet_root` refuses
        // an unpinned test now (SKEIN-690), and pinning it moves those two back onto the fixture.
        let _g = crate::testutil::env_lock();
        let scratch = crate::testutil::tempdir();
        let root = scratch.join("fleet");
        std::env::set_var("SKEIN_FLEET_ROOT", &root);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = root.join("ran.log");

        // Stubs that record and then do the least they can get away with. `git` answers the one
        // question the script asks of it; `cargo` produces the file the script will install.
        let stub = |name: &str, body: &str| {
            let at = bin.join(name);
            crate::testutil::write_executable(&at, format!(
                    "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> {log}\nCARGO_HOME_SEEN=\"$CARGO_HOME\"\nprintf '{name}-cargo-home %s\\n' \"$CARGO_HOME_SEEN\" >> {log}\n{body}\n",
                    log = log.display(),
                ));
        };
        stub(
            "git",
            "case \"$*\" in *rev-parse*) echo deadbee ;; esac\nexit 0",
        );
        stub(
            "cargo",
            &format!(
                "mkdir -p {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\nexit 0",
                src = root.join(".skein/src").display(),
            ),
        );
        apt_has_nothing_to_do(&bin, &log);
        sudo_refuses(&bin, &log);

        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(BOOTSTRAP_SH)
            .env("PATH", format!("{}:{}", bin.display(), env!("PATH")))
            // See `the_image_is_given_everything_the_install_runs_before_it_runs_it`: `$BASH_ENV` is
            // sourced ahead of the script and can put a real cargo in front of the stub.
            .env_remove("BASH_ENV")
            .env("SKEIN_FLEET_ROOT", &root)
            .envs(stated_size(&bin, &scratch))
            // Pinned for the same reason as the machine above: the volume discovery now runs
            // BEFORE the build, so an unset `$SKEIN_HOME` sends these tests reading the real
            // `/proc/self/mountinfo` — and they found the developer's live fleet when it did.
            .env("SKEIN_HOME", scratch.join("home"))
            .env("SKEIN_BOOTSTRAP_STOP_AFTER", "build")
            .env("SKEIN_SOURCE_REF", "some-branch")
            .output()
            .expect("bootstrap.sh ran");
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        never_escalated(&ran);
        assert!(
            out.status.success(),
            "the bootstrap failed:\n{said}\nit ran:\n{ran}"
        );

        let private = root.join(".skein/toolchain/cargo");
        assert!(
            ran.contains(&format!("cargo-cargo-home {}", private.display())),
            "cargo was not pointed at the private toolchain at {}, so it used the sandbox's own — \
             which box-session.sh binds read-write into every box, putting the process that holds \
             the fleet's credentials downstream of a compiler any box can overwrite.\nit ran:\n{ran}",
            private.display(),
        );
        assert!(
            ran.contains("--locked"),
            "the build is not --locked, so it resolves whatever crates.io looks like today rather \
             than what the revision pins:\n{ran}"
        );
        assert!(
            ran.contains("some-branch"),
            "SKEIN_SOURCE_REF was ignored, so an upgrade cannot ask for a revision:\n{ran}"
        );

        // And with no ref asked for, the clone names no branch at all — a bare clone takes the
        // remote's own default, which is the whole of SKEIN-461's fix. Asserted by running it,
        // because "the shell takes the other arm of the `if`" is not something reading it proves.
        let fresh = scratch.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let log2 = fresh.join("ran.log");
        std::fs::write(
            bin.join("cargo"),
            format!(
                "#!/bin/sh\nprintf 'cargo %s\\n' \"$*\" >> {log2}\nmkdir -p \
                 {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\nexit 0\n",
                log2 = log2.display(),
                src = fresh.join(".skein/src").display(),
            ),
        )
        .unwrap();
        std::fs::write(
            bin.join("git"),
            format!(
                "#!/bin/sh\nprintf 'git %s\\n' \"$*\" >> {log2}\ncase \"$*\" in \
                 *rev-parse*) echo deadbee ;; esac\nexit 0\n",
                log2 = log2.display(),
            ),
        )
        .unwrap();
        let out2 = std::process::Command::new("bash")
            .arg("-c")
            .arg(BOOTSTRAP_SH)
            .env("PATH", format!("{}:{}", bin.display(), env!("PATH")))
            // See `the_image_is_given_everything_the_install_runs_before_it_runs_it`: `$BASH_ENV` is
            // sourced ahead of the script and can put a real cargo in front of the stub.
            .env_remove("BASH_ENV")
            .env("SKEIN_FLEET_ROOT", &fresh)
            .envs(stated_size(&bin, &scratch))
            .env("SKEIN_HOME", scratch.join("home"))
            .env("SKEIN_BOOTSTRAP_STOP_AFTER", "build")
            .env_remove("SKEIN_SOURCE_REF")
            .output()
            .expect("bootstrap.sh ran with no ref");
        let ran2 = std::fs::read_to_string(&log2).unwrap_or_default();
        never_escalated(&std::fs::read_to_string(&log).unwrap_or_default());
        assert!(
            out2.status.success(),
            "the bootstrap failed with no ref asked for:\n{}\n{ran2}",
            String::from_utf8_lossy(&out2.stderr)
        );
        // Found by its subcommand wherever it sits, then held to the exact form: the clone runs
        // with git's credential helper emptied (SKEIN-1171), so a fetch of a public source sends
        // no stored login — a clone that regained a helper fails here, not "nothing cloned".
        let cloned = ran2
            .lines()
            .find(|l| l.starts_with("git ") && l.split_whitespace().any(|w| w == "clone"))
            .unwrap_or_else(|| panic!("nothing cloned:\n{ran2}"));
        assert!(
            cloned.starts_with("git -c credential.helper= clone "),
            "the clone no longer runs with git's credential helper emptied, so it can send a \
             stored login to the source it fetches: {cloned}"
        );
        assert!(
            !cloned.contains("--branch"),
            "with no SKEIN_SOURCE_REF the clone still names a branch, so it cannot take the \
             remote's own default: {cloned}"
        );
        // The binary is where skein will look for it, and it arrived by rename — a `cp` onto a
        // running ELF fails ETXTBSY, so an upgrade against a live fleet would refuse to install.
        assert!(
            root.join(".skein/skein-server").exists(),
            "nothing was installed at the server path:\n{ran}"
        );
        // The CLI, BESIDE the server. `sandbox::skein_exe` resolves `skein` as the sibling of the
        // running executable, so installing the server alone left every box start running a bare
        // `skein` that is on no sandbox's PATH: `sh: skein: command not found`. Asserted as a
        // sibling rather than merely as a file, because adjacency is the whole contract.
        assert_eq!(
            std::path::Path::new(&skein_cli_path()).parent(),
            std::path::Path::new(&server_path()).parent(),
            "the CLI and the server are no longer installed in the same directory, so \
             `skein_exe`'s sibling lookup cannot find one from the other"
        );
        assert!(
            root.join(".skein/skein").is_file(),
            "the `skein` CLI was not installed beside the server, so `launch_command_as` builds a bare \
             `skein start …` and every box start dies on `sh: skein: command not found`:\n{ran}"
        );
        assert!(
            ran.contains("--bin skein") && ran.contains("--bin skein-server"),
            "the build did not ask for both binaries:\n{ran}"
        );
        assert!(
            !root.join(".skein/skein-server.new").exists(),
            "the staging file was left behind, so the install was a copy and not a rename:\n{ran}"
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "deadbee",
            "the build did not report the revision it built, which is what the cockpit records"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **A source that asks for a newer Rust than skein's own toolchain has gets it before the
    /// build, and one that does not fetches nothing** (SKEIN-2077).
    ///
    /// The toolchain is installed once, so without this every Update fails at the build from the
    /// day the source's `rust-version` passes it. Three runs over one fleet: the toolchain is newer
    /// than the source asks; then older, with a rustup whose download fails; then older, with one
    /// that works.
    ///
    /// What would make it fail: the comparison dropped (no rustup in the third run), made as text
    /// (`1.100` reads older than `1.89` in the first), or after the build; a failed download that
    /// goes on to the build, or ends without the words an install's failed download ends with.
    #[test]
    fn a_source_that_needs_a_newer_rust_updates_the_toolchain_before_the_build() {
        let scratch = crate::testutil::tempdir();
        let root = scratch.join("fleet");
        let bin = scratch.join("bin");
        let own = root.join(".skein/toolchain/cargo/bin");
        let src = root.join(".skein/src");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let log = scratch.join("ran.log");
        let (has, wants, mirror) = (
            scratch.join("has"),
            scratch.join("wants"),
            scratch.join("mirror"),
        );
        let write = |at: std::path::PathBuf, body: String| {
            crate::testutil::write_executable(&at, format!("#!/bin/sh\n{body}\n"));
        };
        write(
            bin.join("git"),
            format!(
                "mkdir -p {src}\nprintf '[package]\\nrust-version = \"%s\"\\n' \"$(cat {wants})\" > \
                 {src}/Cargo.toml\ncase \"$*\" in *rev-parse*) echo deadbee ;; esac\nexit 0",
                src = src.display(),
                wants = wants.display(),
            ),
        );
        write(own.join("cargo"), {
            let good = good_cargo(&log, &src);
            good.trim_start_matches("#!/bin/sh\n").to_string()
        });
        write(
            own.join("rustc"),
            format!(
                "echo \"rustc $(cat {}) (0000000 2026-01-01)\"",
                has.display()
            ),
        );
        write(
            own.join("rustup"),
            format!(
                "echo \"rustup $* stall=$RUSTUP_DOWNLOAD_TIMEOUT\" >> {log}\n[ -f {mirror} ] || \
                 {{ echo 'error: operation timed out' >&2; exit 1; }}\necho 1.120.0 > {has}",
                log = log.display(),
                mirror = mirror.display(),
                has = has.display(),
            ),
        );
        apt_has_nothing_to_do(&bin, &log);
        sudo_refuses(&bin, &log);

        let install = |toolchain: &str, source: &str| {
            std::fs::write(&has, toolchain).unwrap();
            std::fs::write(&wants, source).unwrap();
            let _ = std::fs::remove_file(&log);
            let out = std::process::Command::new("bash")
                .arg("-c")
                .arg(BOOTSTRAP_SH)
                .env("PATH", format!("{}:{}", bin.display(), env!("PATH")))
                .env_remove("BASH_ENV")
                .env("SKEIN_FLEET_ROOT", &root)
                .envs(stated_size(&bin, &scratch))
                .env("SKEIN_HOME", scratch.join("home"))
                .env("SKEIN_BOOTSTRAP_STOP_AFTER", "build")
                .env("SKEIN_NET_STALL_SECS", "7")
                .env_remove("SKEIN_SOURCE_REF")
                .output()
                .expect("bootstrap.sh ran");
            let ran = std::fs::read_to_string(&log).unwrap_or_default();
            never_escalated(&ran);
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stderr).to_string(),
                ran,
            )
        };

        let (ok, said, ran) = install("1.100.0", "1.89");
        assert!(ok, "an install with a new enough Rust failed:\n{said}");
        assert!(
            !ran.contains("rustup "),
            "a toolchain that is new enough was updated:\n{ran}"
        );

        let (ok, said, ran) = install("1.100.0", "1.110");
        assert!(
            !ok && !ran.contains("cargo-good build"),
            "a toolchain that could not be updated went on to the build:\n{said}\nit ran:\n{ran}"
        );
        assert!(
            said.contains("this source needs Rust 1.110 and skein's own toolchain is 1.100.0")
                && said.contains("operation timed out")
                && said.contains("rustup could not download the Rust toolchain")
                && said.contains("run bootstrap.sh again"),
            "a failed toolchain update does not say what an install's says:\n{said}"
        );

        std::fs::write(&mirror, "").unwrap();
        let (ok, said, ran) = install("1.100.0", "1.110");
        assert!(ok, "the update of an old toolchain failed:\n{said}");
        let at = |what: &str| ran.lines().position(|l| l.starts_with(what));
        let updated = at("rustup update --no-self-update stable stall=7");
        assert!(
            updated.is_some() && updated < at("cargo-good build"),
            "the build ran on a toolchain older than its source asks for, or the download had no \
             bound:\n{ran}"
        );
    }

    /// A rustup shim is not a toolchain, and the gate has to ask for the toolchain.
    ///
    /// The install got as far as the clone and then died on the build:
    ///
    ///     error: rustup could not choose a version of cargo to run, because one wasn't specified
    ///     explicitly, and no default is configured.
    ///
    /// The gate was `command -v cargo`, and that answer is worthless *in this script* — because
    /// three lines above it the script points `RUSTUP_HOME` at the private toolchain, which is
    /// empty until the gate fills it. So every rustup shim on the PATH keeps answering `command
    /// -v` while resolving against a rustup home with no default in it: the image's own
    /// `~/.cargo/bin/cargo`, and the one an interrupted earlier run of this very script left under
    /// `$CARGO_HOME/bin`. Both are a file called cargo that cannot build.
    ///
    /// Two arms, because there are two states and only one of them is fixed by installing:
    ///
    ///   1. **A shim on the PATH.** rustup-init has to run. Restore `command -v cargo` and it does
    ///      not, and the build dies exactly as it did in the sandbox.
    ///   2. **A shim under `$RUSTUP_HOME` already.** rustup-init *runs* and does not help: finding
    ///      a rustup it can update, it leaves the toolchains alone and never honours
    ///      `--default-toolchain`. Only `rustup default stable` names one. Delete that line and
    ///      this arm reaches the refusal.
    ///
    /// The stubs are arranged so the fix is what makes them work, rather than the assertion being
    /// about which line the script contains: the cargo that can build only ever comes into
    /// existence *inside* the block being tested.
    #[test]
    fn a_rustup_shim_that_cannot_choose_a_toolchain_is_not_a_cargo() {
        let scratch = crate::testutil::tempdir();

        // One arm. `emits` is the rustup-init that this arm's `curl` will print down the pipe —
        // the only thing in the test allowed to produce a working cargo.
        let arm = |name: &str, emits: &str| -> (std::process::Output, String, std::path::PathBuf) {
            let root = scratch.join(name);
            let bin = root.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let log = root.join("ran.log");
            let src = root.join(".skein/src");

            let write = |at: std::path::PathBuf, body: String| {
                crate::testutil::write_executable(&at, body);
            };
            // The image's shim: it is on the PATH, it is called cargo, and it cannot build.
            write(
                bin.join("cargo"),
                format!(
                    "#!/bin/sh\nprintf 'cargo-shim %s\\n' \"$*\" >> {log}\nprintf 'error: rustup \
                     could not choose a version of cargo to run\\n' >&2\nexit 1\n",
                    log = log.display()
                ),
            );
            write(
                bin.join("git"),
                format!(
                    "#!/bin/sh\nprintf 'git %s\\n' \"$*\" >> {log}\ncase \"$*\" in *rev-parse*) \
                     echo deadbee ;; esac\nexit 0\n",
                    log = log.display()
                ),
            );
            write(
                bin.join("curl"),
                format!(
                    "#!/bin/sh\nprintf 'curl %s\\n' \"$*\" >> {log}\ncase \"$*\" in\n  \
                     *sh.rustup.rs*)\n{emits}\n    ;;\n  *) exit 1 ;;\nesac\nexit 0\n",
                    log = log.display()
                ),
            );
            // Silences the apt step rather than testing it — `the_image_is_given_everything_the_\
            // install_runs_before_it_runs_it` owns that, and a real `sudo apt-get` here would be
            // a network round trip inside a unit test.
            for present in ["cc", "tmux", "jq", "python3"] {
                write(bin.join(present), "#!/bin/sh\nexit 0\n".to_string());
            }

            let out = std::process::Command::new("bash")
                .arg("-c")
                .arg(BOOTSTRAP_SH)
                .env("PATH", format!("{}:{}", bin.display(), env!("PATH")))
                // `$BASH_ENV` is sourced ahead of the script and puts a real, working cargo in
                // front of the stub — which is the one thing this test must not have.
                .env_remove("BASH_ENV")
                .env("SKEIN_FLEET_ROOT", &root)
                .envs(stated_size(&bin, &scratch))
                .env("SKEIN_HOME", scratch.join("home"))
                .env("SKEIN_BOOTSTRAP_STOP_AFTER", "build")
                .env_remove("SKEIN_SOURCE_REF")
                .output()
                .expect("bootstrap.sh ran");
            let ran = std::fs::read_to_string(&log).unwrap_or_default();
            let _ = src;
            (out, ran, root)
        };

        // 1. rustup-init installs a cargo that works. Nothing else in this arm can.
        let installs = format!(
            "    cat <<'RUSTUP'\n#!/bin/sh\nmkdir -p \"$CARGO_HOME/bin\"\ncat > \
             \"$CARGO_HOME/bin/cargo\" <<'CARGO'\n{cargo}CARGO\nchmod 755 \
             \"$CARGO_HOME/bin/cargo\"\nRUSTUP",
            cargo = good_cargo(
                &scratch.join("shim/ran.log"),
                &scratch.join("shim/.skein/src")
            ),
        );
        let (out, ran, root) = arm("shim", &installs);
        assert!(
            out.status.success(),
            "a rustup shim on the PATH answered the gate, so no toolchain was installed and the \
             build died the way it died in the sandbox:\n{}\nit ran:\n{ran}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            ran.contains("curl") && ran.contains("sh.rustup.rs"),
            "rustup-init was never fetched, so the gate was satisfied by a shim that cannot \
             build:\n{ran}"
        );
        assert!(
            ran.contains("cargo-good build"),
            "the build did not run under the toolchain the gate installed:\n{ran}"
        );
        assert!(
            root.join(".skein/skein-server").is_file() && root.join(".skein/skein").is_file(),
            "nothing was installed:\n{ran}"
        );

        // 2. rustup-init runs, updates the rustup it found, and leaves the toolchains alone — so
        //    cargo still cannot choose one until something names a default.
        let leaves_it_alone = format!(
            "    cat <<'RUSTUP'\n#!/bin/sh\nmkdir -p \"$CARGO_HOME/bin\"\ncat > \
             \"$CARGO_HOME/bin/cargo\" <<'CARGO'\n#!/bin/sh\nprintf 'cargo-still-shim %s\\n' \
             \"$*\" >> {log}\nexit 1\nCARGO\ncat > \"$CARGO_HOME/bin/rustup\" \
             <<'RUSTUPBIN'\n#!/bin/sh\nprintf 'rustup %s\\n' \"$*\" >> {log}\ncase \"$*\" in\n  \
             'default stable')\n    cat > \"$CARGO_HOME/bin/cargo\" <<'CARGO2'\n{cargo}CARGO2\n    \
             chmod 755 \"$CARGO_HOME/bin/cargo\"\n    ;;\nesac\nexit 0\nRUSTUPBIN\nchmod 755 \
             \"$CARGO_HOME/bin/cargo\" \"$CARGO_HOME/bin/rustup\"\nRUSTUP",
            log = scratch.join("half/ran.log").display(),
            cargo = good_cargo(
                &scratch.join("half/ran.log"),
                &scratch.join("half/.skein/src")
            ),
        );
        let (out2, ran2, root2) = arm("half", &leaves_it_alone);
        assert!(
            out2.status.success(),
            "an install that found a rustup to update left it with no default toolchain, and \
             nothing named one — which is what an interrupted earlier run leaves behind, and it \
             cannot be got out of by running the install again:\n{}\nit ran:\n{ran2}",
            String::from_utf8_lossy(&out2.stderr)
        );
        assert!(
            ran2.contains("rustup default stable"),
            "no default toolchain was named after an install that would not name one:\n{ran2}"
        );
        assert!(
            ran2.contains("cargo-good build")
                && root2.join(".skein/skein-server").is_file()
                && root2.join(".skein/skein").is_file(),
            "the repaired toolchain did not go on to build:\n{ran2}"
        );
    }

    /// **An update of the toolchain that was cut short, which leaves a cargo and no rustc, is
    /// installed again whole**, and the build runs on it. Without that every Update fails in cargo's
    /// words until somebody removes the toolchain by hand.
    ///
    /// What would make it fail: bootstrap.sh asking cargo alone whether the toolchain runs.
    #[test]
    fn a_toolchain_with_a_cargo_and_no_rustc_is_installed_again() {
        let scratch = crate::testutil::tempdir();
        let root = scratch.join("fleet");
        let (bin, own) = (scratch.join("bin"), root.join(".skein/toolchain/cargo/bin"));
        let half = root.join(".skein/toolchain/rustup/toolchains/stable/bin");
        for dir in [&bin, &own, &half] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let log = scratch.join("ran.log");
        let write = |at: std::path::PathBuf, body: String| {
            crate::testutil::write_executable(&at, format!("#!/bin/sh\n{body}\n"));
        };
        let good = good_cargo(&log, &root.join(".skein/src"));
        crate::testutil::write_executable(&own.join("cargo"), good);
        // What rustup's own shim does: answers from its toolchain, and fails with none there.
        write(
            own.join("rustc"),
            format!("exec {}/rustc \"$@\"", half.display()),
        );
        write(
            bin.join("git"),
            "case \"$*\" in *rev-parse*) echo deadbee ;; esac".into(),
        );
        write(
            bin.join("curl"),
            format!(
                "case \"$*\" in *sh.rustup.rs*) ;; *) exit 1 ;; esac\ncat <<'RUSTUP'\necho \
                 rustup-init >> {log}\nmkdir -p {half}\nprintf '#!/bin/sh\\necho rustc 1.100.0\\n' \
                 > {half}/rustc\nchmod 755 {half}/rustc\nRUSTUP",
                log = log.display(),
                half = half.display(),
            ),
        );
        apt_has_nothing_to_do(&bin, &log);
        sudo_refuses(&bin, &log);
        let install = || {
            let _ = std::fs::remove_file(&log);
            let out = std::process::Command::new("bash")
                .arg("-c")
                .arg(BOOTSTRAP_SH)
                .env("PATH", format!("{}:{}", bin.display(), env!("PATH")))
                .env_remove("BASH_ENV")
                .env("SKEIN_FLEET_ROOT", &root)
                .envs(stated_size(&bin, &scratch))
                .env("SKEIN_HOME", scratch.join("home"))
                .env("SKEIN_BOOTSTRAP_STOP_AFTER", "build")
                .env_remove("SKEIN_SOURCE_REF")
                .output()
                .expect("bootstrap.sh ran");
            let ran = std::fs::read_to_string(&log).unwrap_or_default();
            never_escalated(&ran);
            let said = String::from_utf8_lossy(&out.stderr).to_string();
            assert!(out.status.success(), "{said}\nit ran:\n{ran}");
            ran
        };
        let ran = install();
        let at = |what: &str| ran.lines().position(|l| l.starts_with(what));
        assert!(
            at("rustup-init").is_some() && at("rustup-init") < at("cargo-good build"),
            "the build ran on a toolchain with no rustc:\n{ran}"
        );
        let again = install();
        assert!(
            !again.contains("rustup-init"),
            "a whole toolchain was installed again:\n{again}"
        );
    }

    /// The body of a `cargo` stub that can build: it records, and it leaves the two binaries the
    /// install renames into place. Shared by the arms above because in both of them it is what
    /// rustup-init writes, and the two arms differ only in what it takes to get there.
    fn good_cargo(log: &std::path::Path, src: &std::path::Path) -> String {
        format!(
            "#!/bin/sh\nprintf 'cargo-good %s\\n' \"$*\" >> {log}\nmkdir -p \
             {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' \
             > {src}/target/release/skein\nexit 0\n",
            log = log.display(),
            src = src.display(),
        )
    }

    /// The install's very first write is at the filesystem root, and it escalates for it.
    ///
    /// The whole install stopped here — `sbx exec -i skein-fleet bash < bootstrap.sh` printed two
    /// bare `mkdir: Permission denied` lines and nothing else, which are the two arguments of the
    /// script's `mkdir -p "$src" "$toolchain"`: `/boxes` is at the filesystem root and the sandbox
    /// user cannot create it. [`ensure_fleet_root`] has escalated for exactly this since long
    /// before `bootstrap.sh` existed, but it runs from a skein binary and the bootstrap's job is to
    /// build the first one, so the step had to be carried across.
    ///
    /// The reason it shipped broken is written into [`ensure_fleet_root`]'s own doc comment: every
    /// test points `$SKEIN_FLEET_ROOT` at a writable temp dir, so the seam that makes this file
    /// testable at all is the seam that hides its first real step. This test is that comment's
    /// answer — a fleet root whose PARENT is unwritable, so the plain `mkdir -p` fails the way it
    /// failed in the sandbox and the only way through is the escalation.
    ///
    /// `sudo` is stubbed rather than real: the assertion is that the script reaches for it with the
    /// right argv, and a test that needed a password (or a passwordless sudoers) would be a test
    /// about the machine it runs on. Delete the escalation and the bootstrap exits non-zero here.
    #[test]
    fn the_bootstrap_escalates_for_a_fleet_root_it_cannot_create() {
        let scratch = crate::testutil::tempdir();
        let bin = scratch.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = scratch.join("ran.log");

        // The unwritable parent, and the root beneath it. Mode 0o555 on a directory we own is
        // enough: the write bit is what `mkdir` needs, and owning it is what lets the stubbed sudo
        // put it back — which is also how the temp dir can be cleaned up afterwards.
        use std::os::unix::fs::PermissionsExt;
        let locked = scratch.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        // state-paths: a fleet root under a directory nobody may write
        let root = locked.join("boxes");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert_eq!(
            std::fs::create_dir(locked.join("probe"))
                .expect_err("the fixture's parent is still writable")
                .kind(),
            std::io::ErrorKind::PermissionDenied,
            "the fixture's parent can be written to after all, so the script's plain `mkdir -p` \
             would succeed and this test would assert nothing about escalation — which is exactly \
             how the bug shipped"
        );

        let stub = |name: &str, body: &str| {
            let at = bin.join(name);
            crate::testutil::write_executable(
                &at,
                format!(
                    "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> {log}\n{body}\n",
                    log = log.display(),
                ),
            );
        };
        // The stub is what a real sudo would be: it runs the command. It only has to lift the write
        // bit first, because everything downstream of the mkdir — the chown to our own uid, the
        // chmod on a directory we own — an unprivileged process can already do.
        stub(
            "sudo",
            &non_interactive_sudo_stub(&format!(
                "case \"$1\" in mkdir) chmod u+w {locked} ;; esac",
                locked = locked.display(),
            )),
        );
        // This `sudo` runs what it is given, so the apt step must have nothing to give it.
        apt_has_nothing_to_do(&bin, &log);
        stub(
            "git",
            "case \"$*\" in *rev-parse*) echo deadbee ;; esac\nexit 0",
        );
        stub(
            "cargo",
            &format!(
                "mkdir -p {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\nexit 0",
                src = root.join(".skein/src").display(),
            ),
        );

        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(BOOTSTRAP_SH)
            // A working directory of its own, so a stub that misread its arguments writes into the
            // fixture and not the repository (SKEIN-811; `fleet::limits`'s harness has the story).
            .current_dir(&scratch)
            .env("PATH", format!("{}:{}", bin.display(), env!("PATH")))
            // See `the_image_is_given_everything_the_install_runs_before_it_runs_it`: `$BASH_ENV` is
            // sourced ahead of the script and can put a real cargo in front of the stub.
            .env_remove("BASH_ENV")
            .env("SKEIN_FLEET_ROOT", &root)
            .envs(stated_size(&bin, &scratch))
            // Pinned for the same reason as the machine above: the volume discovery now runs
            // BEFORE the build, so an unset `$SKEIN_HOME` sends these tests reading the real
            // `/proc/self/mountinfo` — and they found the developer's live fleet when it did.
            .env("SKEIN_HOME", scratch.join("home"))
            .env("SKEIN_BOOTSTRAP_STOP_AFTER", "build")
            .output()
            .expect("bootstrap.sh ran");
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        let said = String::from_utf8_lossy(&out.stderr).to_string();

        // Put the parent back before any assertion can panic, so a failure does not also leave an
        // undeletable temp directory behind.
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));

        assert!(
            out.status.success(),
            "the bootstrap could not create a fleet root it does not have permission to mkdir, \
             which is every real install: `/boxes` is at the filesystem root.\nit said:\n{said}\n\
             it ran:\n{ran}"
        );
        assert!(
            !ran.contains("apt-get"),
            "the bootstrap asked the machine's apt for something, through a sudo that runs it:\n{ran}"
        );
        assert!(
            ran.contains(&format!("sudo -n mkdir -p {}", root.display())),
            "the fleet root was not created with `sudo -n`, so it was made some other way that \
             will not work at the filesystem root, or by a sudo that can wait on a password prompt \
             nobody sees (SKEIN-1038):\nit ran:\n{ran}"
        );
        assert!(
            root.join(".skein/src").is_dir() && root.join(".skein/toolchain").is_dir(),
            "the fleet root exists but is not usable by the sandbox user — the escalation created \
             it and did not hand it over, which is the `mkdir: Permission denied` again one \
             directory deeper:\nit ran:\n{ran}"
        );
        assert!(
            root.join(".skein/skein-server").exists(),
            "the build did not finish past the fleet root:\n{said}\nit ran:\n{ran}"
        );
    }

    /// The `shell` image ships none of what this script runs, and it is given all of it, once.
    ///
    /// The `shell` image ships no compiler. Past the fleet root, the install therefore downloaded
    /// every crate and then failed the first three build scripts it tried to link — `libc`,
    /// `proc-macro2`, `quote` — with `error: linker `cc` not found`. Nothing skein depends on needs
    /// a C library; a Rust toolchain is simply not a build on its own.
    ///
    /// The seam that hid this is the one that hid the fleet root: every other test of this file
    /// inherits the developer's `$PATH`, where `cc` has always been. So this test builds the PATH
    /// instead of inheriting it — the handful of real binaries the script actually runs, and
    /// nothing else — which is the only way "the image does not have it" is a state a test can be
    /// in. `apt-get` is stubbed, and its stub does what the real one would: it puts `cc` on the
    /// PATH. A stub that only recorded would leave the script correctly refusing to continue.
    ///
    /// `cargo` is stubbed too, and its stub refuses to link when `cc` is absent — the one thing
    /// about the real cargo this is about. So deleting the apt step does not merely drop a line
    /// from the log; it reproduces the failure, with the sandbox's own words in it.
    #[test]
    fn the_image_is_given_everything_the_install_runs_before_it_runs_it() {
        let scratch = crate::testutil::tempdir();
        let bin = scratch.join("bin");
        let sys = scratch.join("sys");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&sys).unwrap();

        // The real programs the script runs that no stub can stand in for, symlinked one by one so
        // that everything absent from this list is absent from the run. `bash` is here because
        // `Command` resolves the program through the PATH it is given, not the one it inherits.
        let real = |name: &str| -> std::path::PathBuf {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("command -v {name}"))
                .output()
                .expect("looked for a program");
            let at = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert!(
                !at.is_empty(),
                "this machine has no {name}, so the fixture cannot be built"
            );
            std::path::PathBuf::from(at)
        };
        // `awk` and `sed` joined this list when the size gate did. They were always in the file —
        // the volume discovery has always used `awk` — but that ran after the build, so a run that
        // stopped at `build` never reached it. The gate runs before the toolchain, which is what
        // makes them part of what the image must already have.
        // `rm`, `ln` and `readlink` joined it with releases (SKEIN-1557): coreutils, the package
        // `cp` and `mv` come from, so no image that has those lacks them.
        for name in [
            "bash", "mkdir", "cp", "mv", "chmod", "sleep", "awk", "sed", "rm", "ln", "readlink",
        ] {
            std::os::unix::fs::symlink(real(name), sys.join(name)).unwrap();
        }
        let path = format!("{}:{}", bin.display(), sys.display());

        // The machine the size gate measures, pinned. Note there is deliberately no `nproc` on the
        // PATH above: the count falls through to the `awk` reading below, so this fixture also
        // proves the fallback works on an image that ships no `nproc`.
        let meminfo = scratch.join("meminfo");
        std::fs::write(&meminfo, "MemTotal:        4194304 kB\n").unwrap();
        let cpuinfo = scratch.join("cpuinfo");
        std::fs::write(&cpuinfo, "processor\t: 0\nprocessor\t: 1\n").unwrap();

        let run = |root: &std::path::Path, stop_after_build: bool| {
            let mut command = std::process::Command::new("bash");
            command
                .arg("-c")
                .arg(BOOTSTRAP_SH)
                // Its own working directory, for the reason at the escalation test's (SKEIN-811).
                .current_dir(&scratch)
                .env("PATH", &path)
                // The built PATH is the whole fixture, and `$BASH_ENV` is sourced by every
                // non-interactive bash before the first line runs — which is where a developer's
                // `~/.cargo/env` puts a real cargo back in front of the stub. Removing it is what
                // makes "this image does not have that" mean it.
                .env_remove("BASH_ENV")
                .env("SKEIN_MEMINFO", &meminfo)
                .env("SKEIN_CPUINFO", &cpuinfo)
                .env("SKEIN_FLEET_MEMORY", "4g")
                .env("SKEIN_FLEET_CPUS", "2")
                // Pinned so the volume DISCOVERY is skipped: it is `the_servers_home_is_the_mounted
                // _volume_and_not_the_sandboxs_own`'s subject, not this test's, and letting it run
                // here would put its `sort` on the list of things this image is claimed to need —
                // and send this test reading the developer's real mounts to find it.
                .env("SKEIN_HOME", root.join("home"))
                .env("SKEIN_FLEET_ROOT", root);
            match stop_after_build {
                true => command.env("SKEIN_BOOTSTRAP_STOP_AFTER", "build"),
                // The serve path, which no other test of this file runs — and which is where the
                // third missing package was found, after a build that had already succeeded.
                false => command.env_remove("SKEIN_BOOTSTRAP_STOP_AFTER"),
            };
            command.output().expect("bootstrap.sh ran")
        };
        let stub = |name: &str, log: &std::path::Path, body: &str| {
            let at = bin.join(name);
            crate::testutil::write_executable(
                &at,
                format!(
                    "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> {log}\n{body}\n",
                    log = log.display(),
                ),
            );
        };

        // ---- an image with no compiler ----
        let root = scratch.join("bare");
        let log = scratch.join("bare.log");
        stub(
            "git",
            &log,
            "case \"$*\" in *rev-parse*) echo deadbee ;; esac\nexit 0",
        );
        stub(
            "cargo",
            &log,
            &format!(
                "command -v cc >/dev/null 2>&1 || {{ echo 'error: linker `cc` not found' >&2; exit 101; }}\n                 mkdir -p {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\nexit 0",
                src = root.join(".skein/src").display(),
            ),
        );
        stub("sudo", &log, &non_interactive_sudo_stub(""));
        // What apt really does, in one line of it: the package arrives and `cc` is on the PATH. The
        // script asks the PATH and not apt, so a stub that recorded and installed nothing would be
        // testing the wrong claim — and would fail, correctly.
        stub(
            "apt-get",
            &log,
            &format!(
                "case \"$*\" in *build-essential*) printf '#!/bin/sh\\nexit 0\\n' > {cc}; chmod 755 {cc} ;; esac\nexit 0",
                cc = bin.join("cc").display(),
            ),
        );

        let out = run(&root, true);
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(
            out.status.success(),
            "the bootstrap could not build on an image with no C compiler, which is the `shell` \
             image every install starts from:\n{said}\nit ran:\n{ran}"
        );
        for package in ["build-essential", "tmux"] {
            assert!(
                ran.contains(&format!("apt-get install -y -qq {package}"))
                    || ran
                        .lines()
                        .any(|l| l.starts_with("apt-get install") && l.contains(package)),
                "{package} was not installed, and the image does not have it:\nit ran:\n{ran}"
            );
        }
        assert!(
            ran.contains("apt-get install -y -qq build-essential"),
            "no compiler was installed, so `cargo build` reaches `error: linker `cc` not found` \
             after downloading every crate:\nit ran:\n{ran}"
        );
        assert!(
            ran.lines().any(|l| l.starts_with("apt-get update")),
            "apt-get install ran without an update first; a fresh image ships an empty index, \
             where that reports `no installation candidate` and reads as a missing package:\n{ran}"
        );
        assert!(
            ran.contains("cargo build"),
            "the build never ran, so nothing above it is being tested:\nit ran:\n{ran}"
        );
        assert!(
            root.join(".skein/skein-server").exists(),
            "the binary was not installed:\n{said}\nit ran:\n{ran}"
        );

        // ---- the same image, run all the way to the cockpit ----
        //
        // The build is not the end of this script, and the third missing package was found past it:
        // a finished release binary, and then `bash: line 227: tmux: command not found`. Every other
        // test of this file stops at `SKEIN_BOOTSTRAP_STOP_AFTER=build`, so the serve path had no
        // coverage at all — which is why a `tmux` this script has always run went unnoticed.
        //
        // Here apt is asked for tmux and does not deliver it, which is the case the message is for.
        let root = scratch.join("serving");
        let log = scratch.join("serving.log");
        stub(
            "cargo",
            &log,
            &format!(
                "command -v cc >/dev/null 2>&1 || {{ echo 'error: linker `cc` not found' >&2; exit 101; }}\n\
                 mkdir -p {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\nexit 0",
                src = root.join(".skein/src").display(),
            ),
        );
        stub("apt-get", &log, "exit 0");

        let out = run(&root, false);
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(
            !out.status.success(),
            "the bootstrap reported success with no tmux to run the cockpit under:\n{said}"
        );
        assert!(
            root.join(".skein/skein-server").exists(),
            "the run did not get as far as installing the binary, so it is failing somewhere \
             earlier than the door and this asserts nothing about tmux:\n{said}\nit ran:\n{ran}"
        );
        // NOT `said.contains("tmux")`, which cannot fail: the apt step announces `the image is
        // missing tmux curl python3 jq` on the same stream, so that assertion passed with the whole
        // check deleted. The sabotage found that, not the author. What discriminates is the two
        // below — the message's own words, and the absence of anything from further down the
        // script.
        assert!(
            said.contains("nothing to run the cockpit under"),
            "the install stopped for want of tmux without saying so. The `has-session` call \
             swallows its own stderr, so what a person is left with is a bash line number:\n{said}"
        );
        for downstream in ["command not found", "cannot stat"] {
            assert!(
                !said.contains(downstream),
                "the script ran past the missing tmux and failed at `{downstream}` instead, so the \
                 message a person gets is the shell's rather than skein's:\n{said}"
            );
        }

        // ---- and an image that already has one ----
        //
        // `apt-get update` is a minute against a mirror. The bootstrap is documented as idempotent
        // and is what an upgrade re-runs, so an unconditional apt would put that minute on every
        // single upgrade for no package at all.
        let root = scratch.join("stocked");
        let log = scratch.join("stocked.log");
        for present in ["cc", "curl", "python3", "tmux", "jq"] {
            stub(present, &log, "exit 0");
        }
        stub(
            "git",
            &log,
            "case \"$*\" in *rev-parse*) echo deadbee ;; esac\nexit 0",
        );
        stub(
            "cargo",
            &log,
            &format!(
                "command -v cc >/dev/null 2>&1 || {{ echo 'error: linker `cc` not found' >&2; exit 101; }}\n                 mkdir -p {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\nexit 0",
                src = root.join(".skein/src").display(),
            ),
        );
        stub("sudo", &log, &non_interactive_sudo_stub(""));
        stub("apt-get", &log, "exit 0");

        let out = run(&root, true);
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            out.status.success(),
            "the bootstrap failed on an image that has everything:\n{}\nit ran:\n{ran}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !ran.contains("apt-get"),
            "apt ran on an image that was already complete — that is a mirror round trip on every \
             upgrade, for no package:\nit ran:\n{ran}"
        );
    }

    /// A first install, run to its end with `bootstrap.sh` itself: every program it reaches for is
    /// a stub recording into `log` on `PATH` ahead of the real ones, the fleet root is `root` and
    /// the mounted volume `volume`. tmux is the stub that matters: `has-session` says no, so the
    /// start branch is taken, and `new-session`'s LAST argument, the supervisor, is kept in
    /// `session` rather than parsed out of the log, because a caller runs it.
    struct FirstInstall {
        root: std::path::PathBuf,
        bin: std::path::PathBuf,
        log: std::path::PathBuf,
        session: std::path::PathBuf,
        volume: std::path::PathBuf,
        /// The stubs' directory ahead of the compile-time `PATH`.
        path: String,
        out: std::process::Output,
    }

    impl FirstInstall {
        fn run(scratch: &std::path::Path) -> FirstInstall {
            // Pinned at a directory with nothing in it, so the machine the test runs on is not
            // what decides which install this is: an sbx sandbox, which shows nothing of LXC.
            FirstInstall::run_under(scratch, &scratch.join("no-lxc"))
        }

        /// The same install, with `lxc_root` where bootstrap.sh looks for the signs of an LXC
        /// container (`$SKEIN_LXC_PROBE_ROOT`).
        fn run_under(scratch: &std::path::Path, lxc_root: &std::path::Path) -> FirstInstall {
            let root = scratch.join("fleet");
            let bin = root.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let log = root.join("ran.log");
            let session = root.join("session.cmd");
            let volume = scratch.join("volume");
            std::fs::create_dir_all(&volume).unwrap();

            let write = |at: std::path::PathBuf, body: String| {
                crate::testutil::write_executable(&at, body);
            };
            let stub = |name: &str, body: &str| {
                write(
                    bin.join(name),
                    format!(
                        "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> {log}\n{body}\n",
                        log = log.display()
                    ),
                )
            };
            write(
                bin.join("tmux"),
                format!(
                    "#!/bin/sh\nprintf 'tmux %s\\n' \"$*\" >> {log}\nfor a in \"$@\"; do\n  case \"$a\" \
                     in has-session) exit 1 ;; esac\ndone\nwhile [ $# -gt 1 ]; do shift; done\nprintf \
                     '%s' \"$1\" > {session}\nexit 0\n",
                    log = log.display(),
                    session = session.display(),
                ),
            );
            // The clone leaves the doorway where the install copies it from. A stub that only
            // recorded would leave the script correctly failing on a `cp` of a file that is not
            // there.
            let checkout = root.join(".skein/src/src");
            stub(
                "git",
                &format!(
                    "mkdir -p {checkout}\nprintf 'DOORWAY' > {checkout}/server-doorway.py\ncase \"$*\" \
                     in *rev-parse*|*describe*) echo deadbee ;; esac\nexit 0",
                    checkout = checkout.display()
                ),
            );
            stub(
                "cargo",
                &format!(
                    "mkdir -p {src}/target/release\nprintf 'ELF' > {src}/target/release/skein-server\n\
                     printf 'ELF' > {src}/target/release/skein\nexit 0",
                    src = root.join(".skein/src").display(),
                ),
            );
            for present in ["cc", "curl", "jq"] {
                stub(present, "exit 0");
            }
            // python3 is a stub so the image counts as complete, and so the install's last step —
            // asking the server on the port which build it is (`python3 -`) — is answered with the
            // build the git stub reports, since nothing here serves. The real question, against a
            // real doorway, is `tests/fleet_move.rs`'s.
            stub("python3", "[ \"$1\" = - ] && echo deadbee\nexit 0");

            let path = format!("{}:{}", bin.display(), env!("PATH"));
            let out = std::process::Command::new("bash")
                .arg("-c")
                .arg(BOOTSTRAP_SH)
                .env("PATH", &path)
                // `$BASH_ENV` is sourced ahead of the script and puts real programs in front of
                // stubs.
                .env_remove("BASH_ENV")
                .env("SKEIN_FLEET_ROOT", &root)
                .envs(stated_size(&bin, scratch))
                .env("SKEIN_HOME", &volume)
                .env("SKEIN_LXC_PROBE_ROOT", lxc_root)
                .env_remove("SKEIN_BOOTSTRAP_STOP_AFTER")
                .env_remove("SKEIN_SOURCE_REF")
                .output()
                .expect("bootstrap.sh ran");
            let installed = FirstInstall {
                root,
                bin,
                log,
                session,
                volume,
                path,
                out,
            };
            assert!(
                installed.out.status.success(),
                "the install did not reach the end:\n{}\nit ran:\n{}",
                installed.said(),
                installed.ran()
            );
            installed
        }

        /// What the install printed for the person.
        fn said(&self) -> String {
            String::from_utf8_lossy(&self.out.stderr).into_owned()
        }

        /// Every stub call so far, one per line.
        fn ran(&self) -> String {
            std::fs::read_to_string(&self.log).unwrap_or_default()
        }
    }

    /// **An install in an Incus container ends with that container's facts, not sbx's.**
    ///
    /// The sbx ending tells the person to stop the sandbox and start it detached, or it stops; in
    /// an Incus container there is no such step, and the honest things to say are whether the
    /// cockpit comes back at the container's next start, and that the wall is weaker than a VM's.
    /// What would make it fail: the LXC facts no longer read (either of the two), the sbx ending
    /// printed in a container, the unit's presence not looked at, or the boundary line dropped.
    #[test]
    fn an_install_in_an_incus_container_ends_with_the_containers_own_steps() {
        let sbx_ending = "sbx run -d";
        let scratch = crate::testutil::tempdir();
        let plain = FirstInstall::run(&scratch);
        assert!(
            plain.said().contains(sbx_ending),
            "the sbx install no longer ends with its detached start, so nothing below is compared \
             against it:\n{}",
            plain.said()
        );
        assert!(
            !plain.said().contains("shares the host's kernel")
                && !plain.said().contains("sharing the host's kernel")
        );

        // systemd's word, and the unit in place.
        let scratch = crate::testutil::tempdir();
        let lxc = scratch.join("lxc");
        std::fs::create_dir_all(lxc.join("run/systemd")).unwrap();
        std::fs::write(lxc.join("run/systemd/container"), "lxc\n").unwrap();
        std::fs::create_dir_all(lxc.join("etc/systemd/system")).unwrap();
        std::fs::write(
            lxc.join("etc/systemd/system/skein-door.service"),
            "[Unit]\n",
        )
        .unwrap();
        let said = FirstInstall::run_under(&scratch, &lxc).said();
        assert!(
            !said.contains(sbx_ending),
            "an Incus fleet was told sbx's steps:\n{said}"
        );
        assert!(said.contains("sharing the host's kernel"), "{said}");
        assert!(said.contains("dedicated VM or machine"), "{said}");
        assert!(said.contains("puts the cockpit back each time"), "{said}");

        // LXC's own directory, no systemd unit: told how the door comes back instead.
        let scratch = crate::testutil::tempdir();
        let lxc = scratch.join("lxc");
        std::fs::create_dir_all(lxc.join("dev/.lxc")).unwrap();
        let said = FirstInstall::run_under(&scratch, &lxc).said();
        assert!(
            !said.contains(sbx_ending),
            "an Incus fleet was told sbx's steps:\n{said}"
        );
        assert!(said.contains("Nothing puts the cockpit back"), "{said}");
        assert!(said.contains("start-door.sh"), "{said}");
    }

    /// **An install in skein's own VM ends with that VM's steps, not sbx's** (SKEIN-2079). What
    /// would make it fail: the VM's mark not read, or the sbx ending printed for it.
    #[test]
    fn an_install_in_skeins_vm_ends_with_skein_fleets_steps() {
        let scratch = crate::testutil::tempdir();
        let vm = scratch.join("vm");
        crate::testutil::mark_way(&vm, "vm");
        let said = FirstInstall::run_under(&scratch, &vm).said();
        let ending = said.split("the install is done").nth(1).expect(&said);
        assert!(
            !ending.contains("sbx"),
            "the VM was told sbx's steps:\n{ending}"
        );
        assert!(ending.contains("skein-fleet start"), "{ending}");
        assert!(ending.contains("private/api-token"), "{ending}");
    }

    /// Opening the door is a **file in the sandbox**, and running that file is all it takes.
    ///
    /// Nothing in the fleet sandbox starts the cockpit at boot. pid 1 is `tini`; there is no
    /// systemd, no cron, no `systemctl` — measured in the live fleet, not assumed. So a sandbox
    /// that stops and starts comes back with the entire install intact on disk and nothing
    /// serving: no tmux session, no doorway, :7878 unbound, and the host's published port
    /// connecting to nothing. It is not rare either — a fleet a session started stops within
    /// half a minute of its last `sbx exec` disconnecting (README "Install").
    ///
    /// While the four lines that open the door lived *inside* `bootstrap.sh`, the only way to run
    /// them again was to run the installer again: a fetch, a build, and a minute, to redo four
    /// lines that were already right. They are now `start-door.sh`, installed beside the binaries.
    ///
    /// Three things, and the second is the one that matters:
    ///
    ///   1. the install writes the file and opens the door by running it — not by doing it itself,
    ///      so there is one implementation and a restart cannot run different bytes than a person;
    ///   2. **the file works alone**, with no `$SKEIN_HOME` and nothing else in its environment,
    ///      which is the state anything running at sandbox start would be in;
    ///   3. the supervisor string it hands tmux actually *runs*, and carries the volume — asserted
    ///      by executing it, because a command line that looks right and a command line that works
    ///      are exactly what came apart to produce this whole class of bug.
    #[test]
    fn the_door_is_a_file_the_install_runs_rather_than_a_passage_of_the_install() {
        let scratch = crate::testutil::tempdir();
        let installed = FirstInstall::run(&scratch);
        let FirstInstall {
            root,
            bin,
            log,
            session,
            volume,
            path,
            ..
        } = &installed;
        let (said, ran) = (installed.said(), installed.ran());
        let write = |at: std::path::PathBuf, body: String| {
            crate::testutil::write_executable(&at, body);
        };

        // 1. The file exists, and the install opened the door by RUNNING it.
        let door = root.join(".skein/start-door.sh");
        assert!(
            door.is_file(),
            "the install did not leave a start-door.sh, so putting the door back after a sandbox \
             restart costs a fetch and a build again:\n{said}"
        );
        assert!(
            ran.contains("tmux -S") && ran.contains("new-session -d -s skein-server"),
            "the install finished without starting the cockpit's supervisor:\nit ran:\n{ran}"
        );

        // 2. And it works ALONE — no `$SKEIN_HOME`, nothing but the fleet root it is installed
        //    under, which is every environment a restart could give it.
        std::fs::remove_file(log).unwrap();
        std::fs::remove_file(session).unwrap();
        let out2 = std::process::Command::new(&door)
            .env("PATH", path)
            .env_remove("BASH_ENV")
            .env("SKEIN_FLEET_ROOT", root)
            .env_remove("SKEIN_HOME")
            .output()
            .expect("start-door.sh ran");
        let ran2 = std::fs::read_to_string(log).unwrap_or_default();
        assert!(
            out2.status.success(),
            "start-door.sh cannot open the door on its own, so nothing that runs at sandbox start \
             could use it:\n{}\nit ran:\n{ran2}",
            String::from_utf8_lossy(&out2.stderr)
        );
        assert!(
            ran2.contains("new-session -d -s skein-server"),
            "start-door.sh ran and started no supervisor:\nit ran:\n{ran2}"
        );

        // 3. The supervisor it handed tmux is a command that RUNS, and it carries the volume.
        //    `$SKEIN_HOME` was not in the environment above, so the only place this can have come
        //    from is the marker the install wrote — which is the point: the container's own `$HOME`
        //    is not the mount, and a server that writes its token there loses it at the next
        //    restart.
        let supervise = std::fs::read_to_string(session).expect("tmux was given a command");
        let doorway = root.join(".skein/server-doorway.py");
        write(
            bin.join("python3"),
            format!(
                "#!/bin/sh\nprintf 'python3 %s home=%s\\n' \"$*\" \"$SKEIN_HOME\" \
                 >> {log}\nrm -f {doorway}\nexit 0\n",
                log = log.display(),
                doorway = doorway.display(),
            ),
        );
        let out3 = std::process::Command::new("sh")
            .arg("-c")
            .arg(&supervise)
            .env("PATH", path)
            .env_remove("BASH_ENV")
            .output()
            .expect("the supervisor ran");
        let ran3 = std::fs::read_to_string(log).unwrap_or_default();
        assert!(
            out3.status.success(),
            "the supervisor tmux was given does not run:\n{}\nfrom:\n{supervise}",
            String::from_utf8_lossy(&out3.stderr)
        );
        let started = ran3
            .lines()
            .find(|l| l.starts_with("python3 "))
            .unwrap_or_else(|| panic!("the supervisor never started the doorway:\n{ran3}"));
        assert!(
            started.contains(&format!("home={}", volume.display())),
            "the doorway was started with the wrong home, so skein-server writes its token and box \
             state somewhere that does not survive the sandbox: {started}"
        );
        assert!(
            started.contains(&doorway.display().to_string())
                && started.contains("7878")
                && started.contains(&root.join(".skein/skein-server").display().to_string()),
            "the doorway was not given the port and the server behind it: {started}"
        );
        // And it keeps what the doorway prints in the volume's `server.log`, under the cap
        // `fleet::start_server`'s supervisor is given, so neither path runs unlogged or rotates at
        // another size.
        let cap = super::super::server::SERVER_LOG_MAX;
        assert!(
            supervise.contains(&crate::state::home::server_log(volume).display().to_string())
                && supervise.contains(&format!(" {cap} env SKEIN_HOME=")),
            "start-door.sh's supervisor does not log into the volume's server.log under \
             fleet::SERVER_LOG_MAX ({cap}):\n{supervise}"
        );
    }

    /// **A first install ends with the line that opens the cockpit from the host**, the one the
    /// API's refusal and the cockpit's own 401 wall give: [`crate::apiauth::OPEN_FROM_THE_HOST`]
    /// (SKEIN-1185).
    ///
    /// What would make it fail: the install's last words reworded to point at output nobody sees
    /// ("open what the cockpit prints"), or its `$(cat …)` escaped so the person is shown a token's
    /// value or nothing.
    #[test]
    fn a_first_install_ends_with_the_way_into_the_cockpit() {
        let scratch = crate::testutil::tempdir();
        let said = FirstInstall::run(&scratch).said();
        assert!(
            said.contains(crate::apiauth::OPEN_FROM_THE_HOST),
            "the install's last words do not give `{}`:\n{said}",
            crate::apiauth::OPEN_FROM_THE_HOST
        );
    }

    /// **The kit is what runs the cure, and it is written twice — so the two copies must agree.**
    ///
    /// `start-door.sh` puts the door back, and sbx's `commands.startup` is what runs it: it runs at
    /// every sandbox start and is the only hook this sandbox has, pid 1 being `tini` with no
    /// systemd, no cron and no `systemctl`. So the fleet gets a kit of its own.
    ///
    /// It has two writers by necessity. [`ensure_fleet_kit`] writes it on every server start,
    /// which is no use on a FIRST install — nothing has ever run against that volume, and the next
    /// line a person types is the `sbx run -d` that would attach the kit — so `bootstrap.sh` writes
    /// it too. A writer nobody looks at starts installing a kit that parses and does nothing, and
    /// the symptom is a restart that silently does not serve.
    ///
    /// So a first install is run and the kit it leaves on the volume is compared, byte for byte,
    /// with [`fleet_kit_spec`]. The installer's heredoc is quoted, so it writes the default fleet
    /// root `/boxes` whatever root it runs under; skein's side is rendered at the fixture root and
    /// that root put back to the default. What would make it fail: either writer's kit edited
    /// without the other, or the install writing no kit.
    #[test]
    fn the_two_writers_of_the_fleet_kit_agree() {
        let _g = env_lock();
        let scratch = crate::testutil::tempdir();
        let installed = FirstInstall::run(&scratch);
        let root = installed.root.to_string_lossy().into_owned();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", &root);
        let rendered = fleet_kit_spec();
        drop(env);
        assert!(
            rendered.contains(&root),
            "fleet_kit_spec no longer writes the fleet root at all, so the swap below is vacuous"
        );
        let from_skein = rendered.replace(&root, crate::util::DEFAULT_FLEET_ROOT);
        let from_bootstrap = std::fs::read_to_string(
            crate::state::home::fleet_kit(&installed.volume).join("spec.yaml"),
        )
        .expect("the install wrote no fleet kit, so a first install has none");
        assert_eq!(
            from_bootstrap, from_skein,
            "the installer and skein write different fleet kits, so one of them is installing a \
             startup hook that is not the one under test"
        );
        assert!(
            from_skein.contains("commands:") && from_skein.contains("start-door.sh"),
            "the fleet kit names no startup command, so a restart runs nothing: {from_skein}"
        );
    }

    /// `$SKEIN_HOME` is the mounted volume, never the sandbox's own `$HOME`.
    ///
    /// This is where skein keeps `api-token`, `repos.json`, `config.json` and every box's state, and
    /// it defaulted to `$HOME/.skein` — right on a host, wrong inside the sandbox, and wrong in the
    /// way that costs most: it *works*. The server starts, generates a token, and writes all of it
    /// into the container's own `/home/<user>/.skein`, which is not the volume and does not survive
    /// the sandbox. What a person sees is a cockpit asking for the fleet's token while
    /// `~/.skein/api-token` on the host holds a different one, or none.
    ///
    /// The two differ because sbx bind-mounts a workspace at its HOST absolute path while giving the
    /// sandbox a home of its own — read off a live sandbox's `mountinfo`, not assumed:
    ///
    /// ```text
    /// 74 107 0:54 /Users/you/work/x /Users/you/work/x rw,... - virtiofs host rw
    /// HOME=/home/agent
    /// ```
    ///
    /// So the fixture sets `$HOME` to a decoy and asserts the decoy is *absent* from what the
    /// supervisor is given. Asserting the volume is present would pass just as well with both.
    #[test]
    fn the_servers_home_is_the_mounted_volume_and_not_the_sandboxs_own() {
        let scratch = crate::testutil::tempdir();
        let bin = scratch.join("bin");
        let sys = scratch.join("sys");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&sys).unwrap();
        let real = |name: &str| -> std::path::PathBuf {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("command -v {name}"))
                .output()
                .expect("looked for a program");
            let at = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert!(
                !at.is_empty(),
                "this machine has no {name}, so the fixture cannot be built"
            );
            std::path::PathBuf::from(at)
        };
        // `awk`, `sort`, `grep` and `sed` are what the discovery itself runs; `cat` is the closing
        // message. All base-image programs, none of them stubbable without testing the stub.
        for name in [
            "bash", "mkdir", "cp", "mv", "chmod", "sleep", "awk", "sort", "grep", "sed", "cat",
            // With releases (SKEIN-1557); coreutils, beside `cp` and `mv`.
            "rm", "ln", "readlink",
        ] {
            std::os::unix::fs::symlink(real(name), sys.join(name)).unwrap();
        }
        let path = format!("{}:{}", bin.display(), sys.display());

        let meminfo = scratch.join("meminfo");
        std::fs::write(&meminfo, "MemTotal:        4194304 kB\n").unwrap();
        let cpuinfo = scratch.join("cpuinfo");
        std::fs::write(&cpuinfo, "processor\t: 0\nprocessor\t: 1\n").unwrap();

        let stub = |name: &str, log: &std::path::Path, body: &str| {
            let at = bin.join(name);
            crate::testutil::write_executable(
                &at,
                format!(
                    "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> {log}\n{body}\n",
                    log = log.display(),
                ),
            );
        };

        // A decoy `$HOME`, which is what the old default would have used. Everything the sandbox
        // really has is here except the volume.
        let decoy = scratch.join("container-home");
        std::fs::create_dir_all(decoy.join(".skein")).unwrap();
        let volume = scratch.join("Users/you/.skein");
        std::fs::create_dir_all(&volume).unwrap();

        // `mountinfo` as the kernel writes it: six fixed fields, then optionals, then `-`. Only the
        // fifth is read. The fleet root's own `.skein` is included precisely because it must be
        // skipped — it is a directory the script made, not the volume.
        let mountinfo = |lines: &[String]| -> std::path::PathBuf {
            let at = scratch.join(format!("mountinfo-{}", lines.len()));
            std::fs::write(&at, lines.join("\n") + "\n").unwrap();
            at
        };
        let line =
            |at: &str| format!("74 107 0:54 / {at} rw,nosuid,nodev,relatime - virtiofs host rw");

        let run = |root: &std::path::Path, mounts: &std::path::Path| {
            std::process::Command::new("bash")
                .arg("-c")
                .arg(BOOTSTRAP_SH)
                // Its own working directory, for the reason at the escalation test's (SKEIN-811).
                .current_dir(&scratch)
                .env("PATH", &path)
                .env_remove("BASH_ENV")
                .env_remove("SKEIN_HOME")
                // Stated, because the size gate runs immediately after the discovery this is about
                // and would otherwise refuse before the assertion below could be reached. Pinned to
                // a fixture for the same reason it is everywhere else: unpinned, this passes on the
                // machine it was written on.
                .env("SKEIN_MEMINFO", &meminfo)
                .env("SKEIN_CPUINFO", &cpuinfo)
                .env("SKEIN_FLEET_MEMORY", "4g")
                .env("SKEIN_FLEET_CPUS", "2")
                .env_remove("SKEIN_BOOTSTRAP_STOP_AFTER")
                .env("HOME", &decoy)
                .env("SKEIN_MOUNTINFO", mounts)
                .env("SKEIN_FLEET_ROOT", root)
                .output()
                .expect("bootstrap.sh ran")
        };

        // ---- exactly one volume ----
        let root = scratch.join("fleet");
        let log = scratch.join("one.log");
        stub(
            "git",
            &log,
            "case \"$*\" in *rev-parse*|*describe*) echo deadbee ;; esac\nexit 0",
        );
        stub(
            "cargo",
            &log,
            &format!(
                "mkdir -p {src}/target/release {src}/src\n\
                 printf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\n\
                 printf 'doorway' > {src}/src/server-doorway.py\nexit 0",
                src = root.join(".skein/src").display(),
            ),
        );
        stub("sudo", &log, &non_interactive_sudo_stub(""));
        stub("apt-get", &log, "exit 0");
        for present in ["cc", "curl", "python3", "tmux", "jq"] {
            stub(present, &log, "exit 0");
        }
        // Nothing serves here, so the install's closing question — which build answers on the
        // port, asked as `python3 -` — is answered by the stub with the build git reports.
        stub("python3", &log, "[ \"$1\" = - ] && echo deadbee\nexit 0");
        // Re-stubbed after the loop: the supervisor must be *started*, so `has-session` has to say
        // there is none. A stub that exited 0 for everything would take the reload branch and this
        // would assert nothing about what the session is given.
        stub(
            "tmux",
            &log,
            "case \"$*\" in *has-session*) exit 1 ;; esac\nexit 0",
        );

        let mounts = mountinfo(&[
            line(&root.join(".skein").display().to_string()),
            line(&volume.display().to_string()),
            line(&decoy.join(".claude/skills").display().to_string()),
        ]);
        let out = run(&root, &mounts);
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(
            out.status.success(),
            "the bootstrap failed with one volume mounted:\n{said}\nit ran:\n{ran}"
        );
        // From `new-session` to the end, not that line alone: the supervisor argument opens with
        // `skein_logged`'s definition, which spans lines (SKEIN-1317).
        let started = ran
            .find("new-session")
            .map(|at| &ran[at..])
            .unwrap_or_else(|| panic!("no supervisor was started:\n{ran}"));
        assert!(
            started.contains(&format!("SKEIN_HOME='{}'", volume.display())),
            "the server was not pointed at the mounted volume {}:\n{started}",
            volume.display()
        );
        assert!(
            !started.contains(&format!("{}/.skein", decoy.display())),
            "the server was pointed at the container's own $HOME, where its token and every repo it \
             is told about die with the sandbox:\n{started}"
        );

        // ---- no volume, and two volumes: both refuse ----
        //
        // Refusing is the point. A guess here is invisible until somebody cannot open the cockpit,
        // and the old default guessed every time.
        for what in ["none", "two"] {
            let root = scratch.join(format!("fleet-{what}"));
            let log = scratch.join(format!("{what}.log"));
            // Built from THIS arm's fleet root, not the previous one. A first draft took the outer
            // `root`, so the "none" arm's only line named a directory the run did not skip — it
            // found one candidate, succeeded, and asserted nothing.
            let lines = match what {
                "none" => vec![line(&root.join(".skein").display().to_string())],
                _ => vec![
                    line(&volume.display().to_string()),
                    line(&scratch.join("other/.skein").display().to_string()),
                ],
            };
            stub(
                "cargo",
                &log,
                &format!(
                    "mkdir -p {src}/target/release {src}/src\n\
                     printf 'ELF' > {src}/target/release/skein-server\nprintf 'ELF' > {src}/target/release/skein\n\
                     printf 'doorway' > {src}/src/server-doorway.py\nexit 0",
                    src = root.join(".skein/src").display(),
                ),
            );
            let out = run(&root, &mountinfo(&lines));
            let said = String::from_utf8_lossy(&out.stderr).to_string();
            assert!(
                !out.status.success(),
                "with {what} volumes the bootstrap carried on and guessed:\n{said}"
            );
            assert!(
                said.contains("SKEIN_HOME"),
                "the refusal does not name the variable that would fix it, so it is a dead end \
                 ({what}):\n{said}"
            );
        }
    }

    /// No branch name is chosen by default, by skein or by its install.
    ///
    /// SKEIN-461: the install said `main`, this repo has no `main`, and the failure landed in two
    /// stages — a 404 fetching `bootstrap.sh`, then a failed clone for anyone who had the file
    /// already. A literal branch is a fact about somebody's remote, not about skein, and a fork
    /// would make it wrong again for a different reason.
    ///
    /// So the assertion is an ABSENCE: no default branch in [`skein_source_ref`], and none in the
    /// clone a first install makes. A bare clone resolves to the remote's own default, whatever it
    /// is called. The install commands the docs show fetch from `HEAD`, which
    /// `tools/install-check.py` holds.
    #[test]
    fn no_branch_name_is_hardcoded_in_the_install() {
        let _env = env_lock();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", "/nonexistent/fleet")
            .unset("SKEIN_SOURCE_REF");
        assert_eq!(
            skein_source_ref(),
            "",
            "skein_source_ref names a branch by default; if that branch is not on the remote, \
             every install and every upgrade fails at the clone"
        );

        // The install's own default, by running one: with no `$SKEIN_SOURCE_REF`, the clone it
        // makes names no branch, so it is the remote's default whatever that is called.
        let scratch = crate::testutil::tempdir();
        let ran = FirstInstall::run(&scratch).ran();
        let clones: Vec<&str> = ran
            .lines()
            .filter(|l| l.starts_with("git ") && l.contains(" clone "))
            .collect();
        assert!(!clones.is_empty(), "the install cloned nothing:\n{ran}");
        for clone in clones {
            assert!(
                !clone.contains("--branch") && !clone.contains(" -b "),
                "the install clones a named branch when nobody asked for one: {clone}"
            );
        }
    }

    /// The shell derives the same paths this module does — asserted by running it, not by reading
    /// it.
    ///
    /// `bootstrap.sh` cannot ask skein where anything goes; it is the first thing that runs on a
    /// sandbox where skein does not exist. So it computes `$fleet_root/.skein/…` itself, and this
    /// is the join: the same four paths, out of the shell and out of Rust, compared. A rename on
    /// either side fails here rather than at somebody's install.
    #[test]
    fn a_bootstrap_run_by_hand_puts_everything_where_skein_looks_for_it() {
        let _env = env_lock();
        // A fixture root, not `/boxes`: a test may not pin the live fleet root (SKEIN-676), and this
        // one hands the root to a shell as well. Both sides derive from whatever root they are
        // given, so any root shows whether they agree.
        let fixture = crate::testutil::tempdir();
        let root = fixture.to_str().unwrap();
        std::env::set_var("SKEIN_FLEET_ROOT", root);
        let mine = [
            skein_source_path(),
            skein_toolchain_path(),
            server_path(),
            skein_cli_path(),
            server_doorway_path(),
            server_door_stamp_path(),
            server_tmux_sock(),
        ];
        std::env::remove_var("SKEIN_FLEET_ROOT");

        // The script's own variable names, printed by the script's own assignments — everything
        // above the first line that does real work.
        let prelude: String = BOOTSTRAP_SH
            .lines()
            .take_while(|l| !l.starts_with("say()"))
            .collect::<Vec<_>>()
            .join("\n");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!(
                "{prelude}\nprintf '%s\\n' \"$src\" \"$toolchain\" \"$server\" \"$skein_dir/skein\" \"$doorway\" \"$stamp\" \"$sock\""
            ))
            .env("SKEIN_FLEET_ROOT", root)
            .output()
            .expect("the bootstrap's prelude ran");
        let theirs: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            theirs,
            mine.to_vec(),
            "bootstrap.sh and src/fleet/install.rs disagree about where skein's own files live, so an \
             install would put them somewhere skein never looks. stderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// **A roll's direction is read off the releases, and a stale `release-state` cannot turn it**
    /// (SKEIN-1970). Two releases, the newer one `current`, and a `rolled-back` record left from a
    /// fall-back that is over: the roll to the older one is back, and records the person's roll
    /// back; the roll to the newer one after it is forward, and removes the record.
    ///
    /// What would make it fail: [`roll_releases`] deciding from the record's word (the first roll
    /// comes back `Forward` and removes the record), or comparing the releases the wrong way round.
    #[test]
    fn a_stale_record_does_not_turn_a_roll_back_into_a_roll_forward() {
        let _g = env_lock();
        let root = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", root.join("home"));
        env.set("SKEIN_FLEET_ROOT", root.join("fleet"));
        let skein = root.join("fleet/.skein");
        let installed = std::time::SystemTime::now();
        for (name, ago) in [("aaaa111", 3600), ("bbbb222", 60)] {
            let dir = skein.join("releases").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("build"), name).unwrap();
            std::fs::File::create(dir.join("skein-server"))
                .unwrap()
                .set_modified(installed - std::time::Duration::from_secs(ago))
                .unwrap();
        }
        std::os::unix::fs::symlink("releases/bbbb222", skein.join("current")).unwrap();
        std::os::unix::fs::symlink("releases/aaaa111", skein.join("previous")).unwrap();
        let record = std::path::PathBuf::from(release_state_path());
        std::fs::write(
            &record,
            "state=rolled-back\nfailed=cccc333\nfailed_build=cccc333\nfailed_why=x\n",
        )
        .unwrap();

        assert_eq!(roll_releases("aaaa111"), Ok(Rolled::Back));
        assert_eq!(
            std::fs::read_to_string(&record).unwrap_or_default(),
            format!("state={ROLLED_BACK_BY_PERSON}\n"),
            "the roll to the older build did not record the person's roll back"
        );
        assert_eq!(
            std::fs::read_link(skein.join("current")).unwrap(),
            std::path::Path::new("releases/aaaa111")
        );
        assert_eq!(roll_releases("bbbb222"), Ok(Rolled::Forward));
        assert!(
            !record.exists(),
            "the roll forward to the newer build left the record"
        );
    }
}

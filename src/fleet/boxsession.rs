//! **A box's session, started from inside its namespace** (SKEIN-1518): what bwrap runs, behind the
//! signal wall. `skein box-start --session` gives the box's tools their paths
//! ([`crate::place::SESSION_NAMES`]), starts its tmux server with the pane's command in it, and
//! says the server's pid, the anchor skein addresses the box by, on stdout.
//!
//! This program is skein's and not the box's: `skein box-start --bwrap` names it by absolute path,
//! and tmux with it ([`fixed_path`]). No shell runs before the box's tmux server, so no profile, rc
//! file or `BASH_ENV` of the box's gets a word in on this stdout, which is the channel skein reads
//! the anchor from (SKEIN-1492). The agent still gets a login shell: the pane's command is one, and
//! what it prints goes to the pane.
//!
//! That is not what skein rests on. A process in the box can still write to this stdout through
//! `/proc`, so skein checks at fleet scope that the pid named here is in this box
//! (`anchor_belongs_probe` in `place::record`), and records nothing if it is not.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What [`run`] is told, and where the box's own paths are.
pub(super) struct SessionSpec<'a> {
    pub box_name: &'a str,
    pub root: &'a str,
    /// tmux, by absolute path.
    pub tmux: &'a str,
    pub session: &'a str,
    pub pidfile: &'a str,
    /// The repo's tools area in the box, or empty.
    pub tools: &'a str,
    pub kinds: &'a str,
    /// The rustup home the start's mounts gave the box, or empty.
    pub rustup_home: &'a str,
}

/// The mode of `skein box-start` that is this file.
pub(super) const MODE: &str = "--session";

impl SessionSpec<'_> {
    /// The words that run this inside the box with `skein`, before the pane's command.
    pub(super) fn words(&self, skein: &str) -> Vec<String> {
        [
            skein,
            super::boxstart::VERB,
            MODE,
            self.box_name,
            self.root,
            self.tmux,
            self.session,
            self.pidfile,
            self.tools,
            self.kinds,
            self.rustup_home,
            "--",
        ]
        .map(str::to_string)
        .to_vec()
    }
}

/// `name` on the fixed, root-owned PATH fleet-scope code resolves its commands against
/// ([`crate::place::FLEET_PATH`]), never on one a box can write into.
pub(super) fn fixed_path(name: &str) -> Option<String> {
    super::binds::on_path(crate::place::FLEET_PATH, name)
}

/// Where a box's tmux socket is: in its root and not under `/tmp`, which is bound over, so that
/// skein can list and attach to boxes without entering every namespace. The same path inside and
/// out.
pub fn sock_in(root: &str) -> String {
    format!("{root}/session.sock")
}

/// `skein box-start --session <box> <root> <tmux> <session> <pidfile> <tools> <kinds> <rustup home>
/// -- <pane command…>`: start the session and say its anchor. Exits 1 with the reason on stderr
/// when there is none, leaving no server behind.
pub(super) fn run(args: &[String]) -> ! {
    let [box_name, root, tmux, session, pidfile, tools, kinds, rustup_home, dashes, pane @ ..] =
        args
    else {
        eprintln!("skein: {MODE} is run by skein box-start, inside a box");
        std::process::exit(2)
    };
    if dashes != "--" || pane.is_empty() {
        eprintln!("skein: {box_name} cannot start: it was given no command to run");
        std::process::exit(2)
    }
    let spec = SessionSpec {
        box_name,
        root,
        tmux,
        session,
        pidfile,
        tools,
        kinds,
        rustup_home,
    };
    match start(&spec, pane) {
        Ok(anchor) => {
            // For the box to read. skein never reads it: it is in the box's root, which the box
            // writes, so a sibling's pid could be put there, and skein's next crossing would run in
            // that sibling's namespace. skein reads the line below.
            if let Err(e) = std::fs::write(pidfile, format!("{anchor}\n")) {
                let said = format!("skein: {box_name}'s pid was not written to {pidfile} ({e})");
                eprintln!("{}", crate::place::notice(&said));
            }
            println!("SKEIN_ANCHOR {anchor}");
            std::process::exit(0)
        }
        Err(why) => {
            eprintln!("skein: {box_name} cannot start: {why}");
            std::process::exit(1)
        }
    }
}

/// Start the tmux server and give its pid: the anchor. A namespace lives as long as some process is
/// in it, and tmux's server leaves this process behind, so its pid is the one that lives exactly as
/// long as the box does: `kill-server` drops the last process in the namespace, which frees it.
fn start(spec: &SessionSpec, pane: &[String]) -> Result<u32, String> {
    let tree = PathBuf::from(format!("{}/tree", spec.root));
    // Here and not with bwrap's `--chdir`, so that a checkout that cannot be entered is said. tmux is
    // started in it and this process is not: a build measuring coverage writes where it stands.
    std::fs::metadata(tree.join("."))
        .map_err(|e| format!("its checkout {} cannot be entered ({e})", tree.display()))?;
    let env = environment(spec, &tree)?;
    close_on_exec();
    let sock = sock_in(spec.root);
    let started = Command::new(spec.tmux)
        .args(["-S", &sock, "new-session", "-d", "-s", spec.session, "--"])
        .args(pane)
        .envs(env)
        .current_dir(&tree)
        // Decided here and not before bwrap, which would then be found through a directory the box
        // writes. The agent gets it from the server, and a crossing the same string from
        // `Place::wrap` (SKEIN-851).
        .env("PATH", crate::place::box_path(&home()?))
        .env("PWD", &tree)
        // `$TMUX` is inherited from whatever session started skein, and names a path under the
        // sandbox's `/tmp`, which this box does not have: the server then fails to start while the
        // client exits 0.
        .env_remove("TMUX")
        .env_remove("TMUX_TMPDIR")
        .status()
        .map_err(|e| format!("tmux did not run ({e})"))?;
    if !started.success() {
        return Err(format!("its tmux server did not start ({started})"));
    }
    let ask = |words: &[&str]| {
        Command::new(spec.tmux)
            .args(["-S", &sock])
            .args(words)
            .stdin(Stdio::null())
            .output()
    };
    let said = ask(&["display", "-p", "#{pid}"]);
    let pid = match &said {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().parse().ok(),
        _ => None,
    };
    pid.ok_or_else(|| {
        let why = match said {
            Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
            Err(e) => e.to_string(),
        };
        // A server skein has no address for is one nothing can enter or stop.
        let _ = ask(&["kill-server"]);
        format!("its tmux server started and did not give its pid, so its command may have ended at once ({why})")
    })
}

fn home() -> Result<String, String> {
    std::env::var("HOME").map_err(|_| "there is no HOME, or it is not text".to_string())
}

/// What the session is given for its tools, with the area's own two directories made.
fn environment(spec: &SessionSpec, tree: &Path) -> Result<Vec<(&'static str, String)>, String> {
    let home = home()?;
    let area = !spec.tools.is_empty() && Path::new(spec.tools).is_dir();
    if area {
        for dir in ["tools/bin", "cache"] {
            let _ = std::fs::create_dir_all(Path::new(spec.tools).join(dir));
        }
    }
    let mut of = crate::place::SessionOf {
        home: &home,
        tree: &tree.to_string_lossy(),
        fleet_root: &super::boxstart::fleet_root_env(),
        tools: spec.tools,
        area,
        kinds: spec.kinds,
        rustup_home: spec.rustup_home,
        toolchain: false,
    };
    of.toolchain = Path::new(&of.fleet_toolchain()).is_dir();
    Ok(crate::place::session_env(&of))
}

/// Close every descriptor past stderr when tmux is exec'd: the start's held directories, and
/// its lock on the box (`boxstart::one_start_at_a_time`), which ends with the start and not with the
/// box.
fn close_on_exec() {
    let Ok(open) = std::fs::read_dir("/proc/self/fd") else {
        return;
    };
    for fd in open
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|fd| *fd > 2)
    {
        // SAFETY: setting FD_CLOEXEC on a descriptor of this process; one already closed answers
        // EBADF.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
}

//! `skein box-start --session`, the program bwrap runs, on its own: no namespace, a tmux server of
//! its own at a scratch socket. What it says, what the server is given, and what is left when it
//! cannot start one. A whole start through it is every other file here.

use super::*;
use std::os::fd::{AsRawFd, FromRawFd};
use std::process::{Output, Stdio};

/// A box root to start sessions in, whose server, if any, is ended when this goes.
struct Root {
    dir: Scratch,
}

impl Root {
    fn new(tag: &str) -> Root {
        let dir = scratch_named(tag);
        fs::create_dir_all(dir.join("tree")).unwrap();
        fs::create_dir_all(dir.join("home")).unwrap();
        Root { dir }
    }

    fn sock(&self) -> PathBuf {
        self.dir.join("session.sock")
    }

    /// Run `--session` over `pane` with the fixed tmux, from an environment holding `HOME`, the
    /// fleet root and what `more` adds, and nothing of this test's own.
    fn start(&self, pane: &str, more: &dyn Fn(&mut Command)) -> Output {
        let tmux = sh("PATH=/usr/local/bin:/usr/bin:/bin command -v tmux");
        self.start_with(&tmux, pane, more)
    }

    fn start_with(&self, tmux: &str, pane: &str, more: &dyn Fn(&mut Command)) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_skein"));
        cmd.args(["box-start", "--session", "web-main"])
            .arg(&self.dir)
            .args([tmux, "skein-agent"])
            .arg(self.dir.join("pid"))
            .args(["", "rust", "", "--", "bash", "-c", pane])
            .env_clear()
            .env("HOME", self.dir.join("home"))
            .env("SKEIN_FLEET_ROOT", self.dir.join("boxes"))
            .env_remove("SKEIN_HOME")
            .stdin(Stdio::null());
        more(&mut cmd);
        cmd.output().expect("run skein box-start --session")
    }

    fn server_answers(&self) -> bool {
        Command::new("tmux")
            .arg("-S")
            .arg(self.sock())
            .arg("ls")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .arg("-S")
            .arg(self.sock())
            .arg("kill-server")
            .stderr(Stdio::null())
            .status();
    }
}

/// **The session says its server's pid and gives the server what the box's tools need, and nothing
/// of the start's stays open in it** (SKEIN-1518).
///
/// What makes it fail: an anchor that is not the server, or not the pid the box was told; `$TMUX`
/// left set, which sends the server to a socket directory the box does not have; the box's PATH or
/// its tools' names not set; the session started outside the checkout; a descriptor the start held
/// kept by the server for the box's whole life.
#[test]
fn a_session_says_its_servers_pid_and_gives_it_the_boxs_environment() {
    if !have("tmux") {
        return skip("no tmux here, so a box's session was NOT started");
    }
    let root = Root::new("insession");
    let held = fs::File::open(&root.dir).unwrap();
    // SAFETY: a valid descriptor; the copy has no FD_CLOEXEC, as the start's held ones have none.
    let kept = unsafe { fs::File::from_raw_fd(libc::dup(held.as_raw_fd())) };
    let out = root.start("exec sleep 300", &|c| {
        c.env("TMUX", "/nowhere/sock,1,0")
            .env("TMUX_TMPDIR", "/nowhere");
    });
    drop((held, kept));
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "the session did not start: {said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let anchor = said
        .strip_prefix("SKEIN_ANCHOR ")
        .map(str::trim)
        .unwrap_or_else(|| panic!("the first thing said is not the anchor: {said:?}"));
    assert_eq!(
        fs::read_to_string(root.dir.join("pid")).unwrap().trim(),
        anchor
    );
    let server = PathBuf::from(format!("/proc/{anchor}"));
    let env = fs::read(server.join("environ")).expect("the anchor is a process");
    let mut env: Vec<String> = env
        .split(|b| *b == 0)
        .filter(|v| !v.is_empty())
        .map(|v| String::from_utf8_lossy(v).to_string())
        // A build measuring coverage marks its own environment.
        .filter(|v| !v.starts_with("__LLVM_PROFILE_"))
        .collect();
    env.sort();
    let home = root.dir.join("home").display().to_string();
    let mut want = vec![
        format!("CARGO_INSTALL_ROOT={home}/.local"),
        "DISABLE_AUTOUPDATER=1".to_string(),
        "DISABLE_UPDATES=1".to_string(),
        format!("HOME={home}"),
        format!("PATH={}", skein::place::box_path(&home)),
        format!("PLAYWRIGHT_BROWSERS_PATH={home}/.cache/ms-playwright"),
        "PLAYWRIGHT_SKIP_BROWSER_GC=1".to_string(),
        format!("PWD={}", root.dir.join("tree").display()),
        format!("SKEIN_FLEET_ROOT={}", root.dir.join("boxes").display()),
    ];
    want.sort();
    assert_eq!(env, want, "the box's server was given another environment");
    let root_at = fs::canonicalize(&root.dir).unwrap();
    let left: Vec<PathBuf> = fs::read_dir(server.join("fd"))
        .unwrap()
        .filter_map(|e| fs::read_link(e.ok()?.path()).ok())
        .filter(|to| *to == root_at)
        .collect();
    assert!(
        left.is_empty(),
        "the box's server holds a descriptor of the start's: {left:?}"
    );
}

/// **A session that cannot start says why, says no anchor, and leaves no server** (SKEIN-1518).
///
/// What makes it fail: a checkout that cannot be entered started somewhere else; a command that
/// ends at once reported as a box, or its server left running with no address; a refusal that is
/// silent.
#[test]
fn a_session_that_cannot_start_says_why_and_leaves_no_server() {
    if !have("tmux") {
        return skip("no tmux here, so a box's session was NOT started");
    }
    let refused = |root: &Root, out: Output, why: &str| {
        let (said, err) = (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        );
        assert_eq!(out.status.code(), Some(1), "{said}{err}");
        assert_eq!(said, "", "a start that failed said something to skein");
        assert!(
            err.contains("skein: web-main cannot start: ") && err.contains(why),
            "{err}"
        );
        assert!(!root.server_answers(), "a start that failed left a server");
    };
    let root = Root::new("insession-notree");
    fs::remove_dir(root.dir.join("tree")).unwrap();
    let out = root.start("exec sleep 300", &|_| {});
    refused(&root, out, "cannot be entered");

    // A server that never comes up: its socket's directory is not one.
    let root = Root::new("insession-nosock");
    fs::create_dir(root.sock()).unwrap();
    let out = root.start("exec sleep 300", &|_| {});
    refused(&root, out, "its tmux server did not start");

    // A server that is up and will not say its pid: skein has no address for it.
    let root = Root::new("insession-nopid");
    let real = sh("PATH=/usr/local/bin:/usr/bin:/bin command -v tmux");
    let mute = root.dir.join("mute-tmux");
    crate::common::write_executable(
        &mute,
        format!("#!/bin/sh\n[ \"$3\" = display ] && exit 1\nexec {real} \"$@\"\n"),
    );
    let out = root.start_with(mute.to_str().unwrap(), "exec sleep 300", &|_| {});
    refused(&root, out, "did not give its pid");
}

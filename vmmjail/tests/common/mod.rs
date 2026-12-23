//! What `tests/jail.rs` and `tests/krun.rs` share: an image directory built from real binaries,
//! and a way to run the jail as the host program will.
//!
//! The jail runs as built, or as `$SKEIN_VMMJAIL_BIN` when that is set: on Ubuntu the AppArmor
//! profile in `vmmjail/apparmor/` names an installed path, so CI installs the binary there and
//! points this at it.
//!
//! Each run gets a cgroup of its own from `systemd-run --user --scope -p Delegate=yes`, as the host
//! program will ask for one. `SKEIN_VMMJAIL_TEST_NO_CGROUP=1` runs without one instead, for a
//! machine with no systemd user manager; the tests of the limits then fail, and say why.

#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn jail_bin() -> PathBuf {
    std::env::var_os("SKEIN_VMMJAIL_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_skein-vmmjail")))
}

pub fn has_kvm() -> bool {
    Path::new("/dev/kvm").exists()
}

/// A fresh directory for one test, under cargo's own scratch space for this package.
pub fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("vmmjail")
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// The libraries a dynamically linked binary loads, as `ldd` lists them.
fn closure(bin: &Path) -> Vec<PathBuf> {
    let out = Command::new("ldd").arg(bin).output().expect("ldd runs");
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .filter(|w| w.starts_with('/'))
        .map(PathBuf::from)
        .collect()
}

/// Copy `bin` into `image` at `inside` (an absolute path in the jail), with every library it loads
/// at the path the loader will look for it.
pub fn install(image: &Path, bin: &Path, inside: &str) {
    let put = |from: &Path, to: &Path| {
        let dest = image.join(to.strip_prefix("/").unwrap());
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, fs::read(from).unwrap()).unwrap();
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).unwrap();
    };
    put(bin, Path::new(inside));
    for lib in closure(bin) {
        put(&lib, &lib);
    }
}

/// A jail's three directories, laid out the way the host program will lay them out.
pub struct Layout {
    pub root: PathBuf,
    pub image: PathBuf,
    pub share: PathBuf,
    pub sockets: PathBuf,
}

impl Layout {
    pub fn new(name: &str) -> Layout {
        let root = scratch(name);
        let l = Layout {
            image: root.join("image"),
            share: root.join("share"),
            sockets: root.join("sockets"),
            root,
        };
        for d in [&l.image, &l.share, &l.sockets] {
            fs::create_dir_all(d).unwrap();
        }
        fs::set_permissions(&l.sockets, fs::Permissions::from_mode(0o700)).unwrap();
        l
    }

    /// The jail's arguments for this layout, before the caller's own options.
    pub fn args(&self) -> Vec<String> {
        let mut a = vec![
            "--image".into(),
            self.image.display().to_string(),
            "--share".into(),
            self.share.display().to_string(),
            "--sockets".into(),
            self.sockets.display().to_string(),
        ];
        if !has_kvm() {
            a.push("--no-kvm".into());
        }
        a
    }
}

fn no_cgroup() -> bool {
    std::env::var("SKEIN_VMMJAIL_TEST_NO_CGROUP").is_ok_and(|v| v == "1")
}

/// The command that runs the jail with `args` (the layout's, the options, `--`, the program and its
/// arguments).
pub fn jail_command(args: &[String]) -> Command {
    let mut cmd = if no_cgroup() {
        let mut c = Command::new(jail_bin());
        c.arg("--no-cgroup");
        c
    } else {
        let mut c = Command::new("systemd-run");
        c.args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "-p",
            "Delegate=yes",
            "--",
        ]);
        c.arg(jail_bin());
        c
    };
    cmd.args(args);
    cmd
}

/// [`jail_command`], run to its end.
pub fn run_jail(args: &[String]) -> Output {
    let out = jail_command(args).output().unwrap_or_else(|e| {
        panic!(
            "could not start the jail ({e}); without a systemd user manager set \
             SKEIN_VMMJAIL_TEST_NO_CGROUP=1"
        )
    });
    out
}

/// The process's exit code as a shell reports it, which is what the jail passes on.
pub fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

pub fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// 128 + SIGSYS: the code a process killed by the seccomp filter ends with.
pub const KILLED_BY_SECCOMP: i32 = 128 + libc::SIGSYS;
/// 128 + SIGKILL: the code the memory limit's OOM kill ends with.
pub const KILLED: i32 = 128 + libc::SIGKILL;

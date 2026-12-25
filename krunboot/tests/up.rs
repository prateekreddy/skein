//! `skein-krun up` as it ships, with stand-ins for the jail and the network helper: what `up` does
//! when it is told to end, when the helper ends under it, and when it is killed. The jail's
//! stand-in answers on `control.sock` as the VMM does, and writes down what it was asked.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const JAIL: &str = r#"#!/usr/bin/env python3
import os, socket, sys
top = os.path.dirname(os.path.abspath(sys.argv[0]))
at = sys.argv[sys.argv.index("--sockets") + 1] + "/control.sock"
if os.path.exists(at):
    os.unlink(at)
l = socket.socket(socket.AF_UNIX)
l.bind(at)
l.listen(8)
open(top + "/vm.pid", "w").write(str(os.getpid()))
open(top + "/vms", "a").write("a VM\n")
while True:
    c, _ = l.accept()
    word = c.makefile().readline().strip()
    if not word:
        continue
    open(top + "/asked", "a").write(word + "\n")
    c.sendall(b"ok state=ready\n")
    if word in ("stop", "kill"):
        sys.exit(0 if word == "stop" else 137)
"#;

struct Rig {
    top: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        // Short: a socket's path has a limit, and macOS's temporary directory is long.
        let top = std::env::temp_dir().join(format!("sk-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let r = Rig { top };
        for d in ["release", "share", "state/volumes"] {
            fs::create_dir_all(r.at(d)).unwrap();
        }
        let mut kernel = vec![0u8; 64];
        if cfg!(target_arch = "x86_64") {
            kernel[..4].copy_from_slice(b"\x7fELF");
        } else {
            kernel[0x38..0x3c].copy_from_slice(b"ARM\x64");
        }
        fs::write(r.at("release/skein-fleet.vmlinuz"), kernel).unwrap();
        for f in ["initrd", "raw", "cmdline"] {
            fs::write(r.at(&format!("release/skein-fleet.{f}")), "x").unwrap();
        }
        let sock = r.at("state/sockets");
        r.program("jail", JAIL);
        r.program(
            "helper",
            &format!(
                "#!/bin/sh\necho $$ > {}/helper.pid\n: > {1}/passt.sock\n: > {1}/gvproxy.sock\n\
                 exec sleep 600\n",
                r.top.display(),
                sock.display()
            ),
        );
        r
    }

    fn at(&self, name: &str) -> PathBuf {
        self.top.join(name)
    }

    fn program(&self, name: &str, body: &str) {
        fs::write(self.at(name), body).unwrap();
        fs::set_permissions(self.at(name), fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn up(&self) -> Child {
        let said = fs::File::create(self.at("said")).unwrap();
        Command::new(env!("CARGO_BIN_EXE_skein-krun"))
            .arg("up")
            .arg("--release")
            .arg(self.at("release"))
            .arg("--state")
            .arg(self.at("state"))
            .arg("--share")
            .arg(self.at("share"))
            .arg("--jail")
            .arg(self.at("jail"))
            .arg("--passt")
            .arg(self.at("helper"))
            .arg("--gvproxy")
            .arg(self.at("helper"))
            .args(["--volume-size", "1", "--no-scope"])
            .stdout(Stdio::null())
            .stderr(said)
            .spawn()
            .unwrap()
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).unwrap_or_default()
    }

    fn pid(&self, name: &str) -> libc::pid_t {
        self.read(name).trim().parse().unwrap()
    }

    /// Wait for the VM's stand-in to be up.
    fn started(&self) {
        within(20, || {
            !self.read("vm.pid").is_empty() && self.at("state/sockets/control.sock").exists()
        });
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        for f in ["vm.pid", "helper.pid"] {
            if let Ok(p) = self.read(f).trim().parse::<libc::pid_t>() {
                unsafe { libc::kill(p, libc::SIGKILL) };
            }
        }
        let _ = fs::remove_dir_all(&self.top);
    }
}

fn within(seconds: u64, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !done() {
        assert!(Instant::now() < end, "not within {seconds} s");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn code(child: &mut Child, seconds: u64) -> Option<i32> {
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return s.code();
        }
        if Instant::now() > end {
            let _ = child.kill();
            panic!("`up` had not ended after {seconds} s");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// **While a VM runs, another is refused, though the `up` that started it was killed**, and the
/// refusal names the process and disturbs nothing.
///
/// What would make it fail: no lock on the volumes; one that goes with `up`; one asked for only
/// after the sockets were cleared for the new VM.
#[test]
fn a_second_vm_is_refused_while_the_first_has_the_volumes() {
    let r = Rig::new("lock");
    let mut first = r.up();
    r.started();
    first.kill().unwrap();
    first.wait().unwrap();

    let mut second = r.up();
    assert_eq!(code(&mut second, 20), Some(125));
    let said = r.read("said");
    assert_eq!(r.read("vms"), "a VM\n", "{said}");
    assert!(
        said.contains(&format!("still running (process {})", r.pid("vm.pid"))),
        "{said}"
    );
    let stop = |r: &Rig| {
        Command::new(env!("CARGO_BIN_EXE_skein-krun"))
            .args(["stop", "--wait", "20", "--sockets"])
            .arg(r.at("state/sockets"))
            .status()
            .unwrap()
    };
    // The first VM is still answered for where it was, and once it has gone the next one starts.
    assert!(stop(&r).success());
    assert_eq!(r.read("asked"), "stop\n");
    fs::remove_file(r.at("vm.pid")).unwrap();
    let mut third = r.up();
    r.started();
    assert_eq!(r.read("vms"), "a VM\na VM\n");
    assert!(stop(&r).success());
    assert_eq!(code(&mut third, 20), Some(0));
}

/// **`up` told to end has the guest power off first**: launchd says no more than this at a logout.
///
/// What would make it fail: `up` ending at the signal, which ends the VM as a power cut does.
#[test]
fn up_told_to_end_powers_the_guest_off() {
    let r = Rig::new("term");
    let mut up = r.up();
    r.started();
    unsafe { libc::kill(up.id() as libc::pid_t, libc::SIGTERM) };
    assert_eq!(code(&mut up, 20), Some(0), "{}", r.read("said"));
    assert_eq!(r.read("asked"), "stop\n");
}

/// **A VM whose network helper has ended is powered off, and `up` fails**, so the service starts
/// both again.
///
/// What would make it fail: only the jail waited for, which leaves a VM with no network that
/// reads as ready; or an exit of 0, which the service takes for a stop.
#[test]
fn a_vm_without_its_network_helper_is_ended_to_be_started_again() {
    let r = Rig::new("net");
    let mut up = r.up();
    r.started();
    unsafe { libc::kill(r.pid("helper.pid"), libc::SIGKILL) };
    assert_eq!(code(&mut up, 30), Some(125), "{}", r.read("said"));
    assert_eq!(r.read("asked"), "stop\n");
    assert!(r.read("said").contains("the VM has no network"));
}

/// **A VMM does not start on a volume another has open**, and leaves that one's sockets alone.
///
/// What would make it fail: no lock taken by the VMM itself, which is what holds the volumes on
/// Linux when the `up` and the jail that started it have gone.
#[test]
#[cfg(target_os = "linux")]
fn a_vmm_does_not_open_a_volume_another_has() {
    let r = Rig::new("vmm");
    let volume = r.at("state/volumes/boxes.img");
    fs::write(&volume, "the fleet's work").unwrap();
    let theirs = fs::File::options().write(true).open(&volume).unwrap();
    let mut l: libc::flock = unsafe { std::mem::zeroed() };
    l.l_type = libc::F_WRLCK as libc::c_short;
    let fd = std::os::fd::AsRawFd::as_raw_fd(&theirs);
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_OFD_SETLK, &l) }, 0);
    let vmm = |sockets: &std::path::Path| {
        fs::create_dir_all(sockets).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_skein-krun"))
            .args(["vmm", "--kernel", "/nowhere", "--kernel-format", "raw"])
            .args([
                "--initrd",
                "/nowhere",
                "--cmdline",
                "",
                "--root",
                "/nowhere",
            ])
            .args(["--cpus", "1", "--memory", "256", "--share", "/nowhere"])
            .arg("--volume")
            .arg(format!("skein-boxes={}", volume.display()))
            .arg("--sockets")
            .arg(sockets)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let said = vmm(&r.at("s1"));
    assert!(said.contains("another VM that is still running"), "{said}");
    assert!(!r.at("s1/control.sock").exists());
    drop(theirs);
    let said = vmm(&r.at("s2"));
    assert!(said.contains("load the kernel /nowhere"), "{said}");
}

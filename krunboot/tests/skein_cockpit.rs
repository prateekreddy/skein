//! The image's `skein-cockpit` as it ships, with its paths in a folder of the test's own and stand-ins
//! for `skein`, `git` and what a full disk would refuse.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Vm {
    top: PathBuf,
}

impl Vm {
    /// A VM with skein installed, booted with `cmdline`. Its door, once open, is `<top>/opened`.
    fn new(name: &str, cmdline: &str) -> Vm {
        let top = std::env::temp_dir().join(format!("skein-cockpit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        for d in ["home/.skein-move", "boxes/.skein", "tmp", "bin"] {
            fs::create_dir_all(top.join(d)).unwrap();
        }
        fs::write(top.join("cmdline"), format!("quiet {cmdline}\n")).unwrap();
        let shipped = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../image/mkosi.extra/usr/lib/skein/skein-cockpit"
        );
        let mut text = fs::read_to_string(shipped).unwrap();
        for (from, to) in [
            ("/mnt/host/.skein", "home"),
            ("/boxes/.skein", "boxes/.skein"),
            ("/var/tmp", "tmp"),
            ("/proc/cmdline", "cmdline"),
            ("/dev/disk/by-id", "disks"),
        ] {
            assert!(text.contains(from), "{from}");
            text = text.replace(from, &top.join(to).display().to_string());
        }
        fs::write(top.join("skein-cockpit"), text).unwrap();
        let vm = Vm { top };
        let opened = vm.top.join("opened");
        vm.script(
            "boxes/.skein/start-door.sh",
            &format!("touch {}", opened.display()),
        );
        vm
    }

    fn script(&self, at: &str, body: &str) {
        let at = self.top.join(at);
        fs::write(&at, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn boot(&self) -> (Output, String) {
        let path = std::env::var("PATH").unwrap();
        let out = Command::new("sh")
            .arg(self.top.join("skein-cockpit"))
            .env("SKEIN_COCKPIT_SCOPED", "1")
            .env("PATH", format!("{}:{path}", self.top.join("bin").display()))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        (out, said)
    }

    fn moving(&self, name: &str) -> PathBuf {
        self.top.join("home/.skein-move").join(name)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.moving(name)).unwrap_or_default()
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.top);
    }
}

/// **A move back gives its backup the name only once it is whole** (SKEIN-2162): where the copy to the
/// host stops half way, as on a full disk, the status says it failed, nothing of the copy is left to
/// fill the disk, and the door opens. The next boot that is asked writes it whole.
///
/// What would make it fail: a step after the send whose failure is passed over.
#[test]
fn a_backup_cut_off_on_its_way_to_the_host_is_not_called_done() {
    let vm = Vm::new("cut", "skein.back=1");
    vm.script("boxes/.skein/skein", "echo 'every box' > \"$3\"");
    vm.script("bin/sleep", "exec /bin/sleep 0.1");
    fs::write(vm.moving("back.request"), "skein-fleet\n").unwrap();
    for step in ["mv", "chmod", "sync"] {
        // What each does where the disk is full; `mv` leaves the part it had copied.
        vm.script(
            &format!("bin/{step}"),
            &format!(
                "case \"$*\" in *back.bundle*) ;; *) exec /bin/{step} \"$@\" ;; esac\n\
                 [ {step} != mv ] || head -c 4 \"$1\" > \"$2\"\n\
                 echo '{step}: No space left on device' >&2; exit 1"
            ),
        );
        let (_, said) = vm.boot();
        fs::remove_file(vm.top.join("bin").join(step)).unwrap();
        assert_eq!(vm.read("back.status"), "1\n", "{step}: {said}");
        assert!(
            vm.read("back.result").contains("No space left"),
            "{step}: {said}"
        );
        assert!(!vm.moving("back.bundle").exists(), "{step}: {said}");
        assert!(!vm.moving("back.bundle.part").exists(), "{step}: {said}");
        assert!(vm.top.join("opened").exists(), "{step}: {said}");
        fs::remove_file(vm.moving("back.status")).unwrap();
    }
    let (_, said) = vm.boot();
    assert_eq!(vm.read("back.status"), "0\n", "{said}");
    assert_eq!(vm.read("back.bundle"), "every box\n", "{said}");
}

/// **The console says how far a move back is, once for each size**, which is what the host's wait shows
/// and goes by.
///
/// What would make it fail: no word while the backup is written; a line that repeats while nothing
/// grows, by which a VM that is stuck looks busy.
#[test]
fn a_move_back_says_how_far_it_is_while_it_grows() {
    let vm = Vm::new("far", "skein.back=1");
    vm.script("bin/sleep", "exec /bin/sleep 0.1");
    vm.script(
        "boxes/.skein/skein",
        "head -c 2097152 /dev/zero > \"$3\"; /bin/sleep 1; head -c 3145728 /dev/zero >> \"$3\"; /bin/sleep 1",
    );
    fs::write(vm.moving("back.request"), "skein-fleet\n").unwrap();
    let (_, said) = vm.boot();
    assert_eq!(vm.read("back.status"), "0\n", "{said}");
    for size in ["2 MiB", "5 MiB"] {
        let line = format!("a move back to sbx: {size} of the backup are in the VM\n");
        assert_eq!(said.matches(&line).count(), 1, "{size}: {said}");
    }
}

/// **A move that cannot begin to be received has a status all the same**, for the host waits on it.
///
/// What would make it fail: `: >` on the marker, where a failure ends the shell.
#[test]
fn a_move_that_cannot_be_received_says_so() {
    let vm = Vm::new("marker", "skein.move=1");
    vm.script("boxes/.skein/skein", "echo received");
    fs::write(vm.moving("move.bundle"), "the boxes\n").unwrap();
    // A link to nowhere, which nobody can write through.
    let marker = vm.top.join("boxes/.skein/receive-mode");
    std::os::unix::fs::symlink(vm.top.join("gone/receive-mode"), &marker).unwrap();
    let (out, said) = vm.boot();
    assert!(!out.status.success(), "{said}");
    assert_eq!(vm.read("status"), "1\n", "{said}");
}

/// **Nothing is installed, received or opened where the disk of the boxes is attached and not
/// mounted**, and the console says so in the two lines the host's wait and status read. Mounted, or
/// with no such disk at all, the boot goes on.
///
/// What would make it fail: the mount not asked for, which installs a new, empty skein beside the
/// disk; asked for after the move or the door.
#[test]
fn nothing_is_installed_where_the_disk_of_the_boxes_is_not_mounted() {
    let vm = Vm::new(
        "unmounted",
        "skein.source=https://127.0.0.1/skein.git skein.move=1",
    );
    vm.script(
        "bin/git",
        &format!("touch {}/cloned; exit 1", vm.top.display()),
    );
    vm.script("boxes/.skein/skein", "echo received");
    fs::write(vm.moving("move.bundle"), "the boxes\n").unwrap();
    fs::create_dir_all(vm.top.join("disks")).unwrap();
    let disk = vm.top.join("disks/virtio-skein-boxes");
    fs::write(&disk, "").unwrap();
    vm.script("bin/mountpoint", "[ \"$*\" != '-q /boxes' ]");
    let (out, said) = vm.boot();
    assert!(!out.status.success(), "{said}");
    for line in [
        "skein-cockpit: the first install stopped: the disk that holds your boxes",
        "skein-cockpit: to go on: skein-fleet stop",
    ] {
        assert!(said.contains(line), "{said}");
    }
    assert_eq!(vm.read("status"), "", "a move was received: {said}");
    for made in ["cloned", "opened"] {
        assert!(!vm.top.join(made).exists(), "{made}: {said}");
    }

    fs::remove_file(vm.moving("move.bundle")).unwrap();
    for (what, mounts) in [("no disk", "exit 1"), ("mounted", "exit 0")] {
        vm.script("bin/mountpoint", mounts);
        match what {
            "no disk" => fs::remove_file(&disk).unwrap(),
            _ => fs::write(&disk, "").unwrap(),
        }
        let (_, said) = vm.boot();
        assert!(vm.top.join("opened").exists(), "{what}: {said}");
        fs::remove_file(vm.top.join("opened")).unwrap();
    }
}

/// **A first install that waits for the network says so more often than the host's wait gives up on a
/// silent VM** (`skein-fleet wait`, 600 s), for as long as it takes.
///
/// What would make it fail: a pause between two tries that goes on doubling.
#[test]
fn a_first_install_never_pauses_for_as_long_as_the_host_waits() {
    let vm = Vm::new("pauses", "skein.source=https://127.0.0.1/skein.git");
    fs::remove_file(vm.top.join("boxes/.skein/start-door.sh")).unwrap();
    vm.script("bin/git", "echo no network; exit 1");
    let pauses = vm.top.join("pauses");
    // The seventh pause after a try ends it all: the pauses inside a try, and of the memory's watch,
    // are 40 s and less, but for the first of 30 s.
    vm.script(
        "bin/sleep",
        &format!(
            "[ \"$1\" -ge 30 ] || exec /bin/sleep 0.05\n\
             [ \"$1\" != 40 ] || exit 0\n\
             echo $1 >> {p}; [ $(wc -l < {p}) -lt 7 ] || kill $PPID",
            p = pauses.display()
        ),
    );
    let (_, said) = vm.boot();
    let pauses: Vec<u32> = fs::read_to_string(&pauses)
        .unwrap()
        .lines()
        .map(|l| l.parse().unwrap())
        .collect();
    assert_eq!(pauses.len(), 7, "{said}");
    assert!(pauses.iter().all(|p| *p < 600), "{pauses:?}");
}

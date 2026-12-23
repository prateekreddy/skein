//! `skein-fleet` as it ships, with the real `skein-krun`, against a made-up host: `sbx`, `skein`,
//! `systemctl` and `journalctl` are stand-ins on the PATH, and `systemctl start` runs the script
//! `<top>/vm`, which does what the VM would do to the share.
//!
//! Linux only: the script takes its macOS paths from `uname`.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const OWN: &str = "the host's own bytes\n";

struct Rig {
    top: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let top = std::env::temp_dir().join(format!("skein-fleet-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let r = Rig { top };
        for d in ["home/.skein", "bin", "inside", "host"] {
            fs::create_dir_all(r.top.join(d)).unwrap();
        }
        fs::write(r.top.join("host/own"), OWN).unwrap();
        let current = r.top.join("home/.local/share/skein-fleet/current");
        fs::create_dir_all(&current).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("install/skein-fleet"),
            current.join("skein-fleet"),
        )
        .unwrap();
        symlink(env!("CARGO_BIN_EXE_skein-krun"), current.join("skein-krun")).unwrap();
        let t = r.top.display();
        r.script(
            "bin/systemctl",
            &format!("case \"$*\" in *' start '*) [ ! -x {t}/vm ] || {t}/vm ;; esac"),
        );
        r.script("bin/journalctl", &format!("cat {t}/console 2>/dev/null"));
        // The sandbox's /var/tmp is `<top>/inside`.
        r.script(
            "bin/sbx",
            &format!(
                "shift; [ \"$1\" != -i ] || shift; shift\n\
                 if [ \"$1\" = sh ]; then c=$3; else c=$*; fi\n\
                 exec sh -c \"$(printf %s \"$c\" | sed 's|/var/tmp/|{t}/inside/|g')\""
            ),
        );
        r.script(
            "bin/skein",
            "case \"$1 $2\" in\n\
             'migrate send') echo 'the boxes' > \"$3\" ;;\n\
             'migrate receive') echo 'then: skein fleet-owner claim vm-1' ;;\n\
             'fleet-owner check') exit 3 ;;\n\
             esac",
        );
        r
    }

    fn script(&self, at: &str, body: &str) {
        let at = self.top.join(at);
        fs::write(&at, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the VM does once it is started, in the move's folder.
    fn vm(&self, body: &str) {
        self.script("vm", &format!("cd {}\n{body}", self.moving("").display()));
    }

    fn moving(&self, name: &str) -> PathBuf {
        self.top.join("home/.skein/.skein-move").join(name)
    }

    fn own(&self) -> PathBuf {
        self.top.join("host/own")
    }

    fn run(&self, args: &[&str]) -> (Output, String) {
        let out = Command::new("sh")
            .arg(
                self.top
                    .join("home/.local/share/skein-fleet/current/skein-fleet"),
            )
            .args(args)
            .env("HOME", self.top.join("home"))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.top.join("bin").display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        (out, said)
    }

    /// The host's own folder is as it was, and nothing of the backup is left in the sandbox.
    fn nothing_leaked(&self, said: &str) {
        assert_eq!(fs::read_to_string(self.own()).unwrap(), OWN, "{said}");
        assert_eq!(fs::read_dir(self.top.join("host")).unwrap().count(), 1);
        let left: Vec<_> = fs::read_dir(self.top.join("inside"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert!(left.is_empty(), "left in the sandbox: {left:?}\n{said}");
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.top);
    }
}

/// **A move onto the VM hands the backup over, private to the person, and shows what the VM said
/// without what would steer the terminal**, past a link waiting at the name it writes first.
///
/// What would make it fail: the backup written by the shell's `>` (it goes to the host's own file);
/// the result printed as it came; the backup left in the share or the sandbox.
#[test]
fn a_move_hands_the_backup_over_and_shows_a_clean_result() {
    let r = Rig::new("move");
    fs::create_dir_all(r.moving("")).unwrap();
    symlink(r.own(), r.moving("move.bundle.part")).unwrap();
    r.vm("cp move.bundle ../got; stat -c %a move.bundle > ../mode\n\
          printf 'received \\033[2J\\007all\\n' > result; echo 0 > status");
    let (out, said) = r.run(&["migrate"]);
    assert!(out.status.success(), "{said}");
    let share = r.top.join("home/.skein");
    assert_eq!(
        fs::read_to_string(share.join("got")).unwrap(),
        "the boxes\n"
    );
    assert_eq!(fs::read_to_string(share.join("mode")).unwrap(), "600\n");
    assert!(said.contains("received all\n"), "{said}");
    assert!(!said.contains(['\u{1b}', '\u{7}']), "{said:?}");
    assert!(!r.moving("move.bundle").exists());
    r.nothing_leaked(&said);
}

/// **A move's folder that is a link stops the move before the sandbox is asked for anything.**
///
/// What would make it fail: the folder found by name (`mkdir -p` and `chmod` take the link).
#[test]
fn a_move_folder_that_is_a_link_is_refused() {
    let r = Rig::new("folder");
    symlink(r.top.join("host"), r.top.join("home/.skein/.skein-move")).unwrap();
    // A VM that answers, so a move that went on ends here and not in an hour.
    r.vm("for f in result status back.result back.status; do echo 1 > $f; done");
    for args in [&["migrate"][..], &["migrate", "--back"]] {
        let (out, said) = r.run(args);
        assert!(!out.status.success(), "{said}");
        assert!(said.contains("is not a folder"), "{said}");
        assert!(!said.contains("migrate send"), "{said}");
        r.nothing_leaked(&said);
    }
}

/// **A move back reads only the backup the VM wrote.** The links wait where the request is written
/// and where the backup is read.
///
/// What would make it fail: the request written through its link; the backup's link followed, which
/// puts the host's own file in the sandbox.
#[test]
fn a_move_back_does_not_send_what_a_link_points_at() {
    let r = Rig::new("back");
    fs::create_dir_all(r.moving("")).unwrap();
    symlink(r.own(), r.moving("back.request.part")).unwrap();
    r.vm(&format!(
        "ln -s {} back.bundle; echo written > back.result; echo 0 > back.status",
        r.own().display()
    ));
    r.script(
        "bin/skein",
        &format!(
            "case \"$1 $2\" in 'fleet-owner check') exit 3 ;; esac\necho \"$@\" >> {}/asked",
            r.top.display()
        ),
    );
    let (out, said) = r.run(&["migrate", "--back"]);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("is not an ordinary file"), "{said}");
    assert!(!r.top.join("asked").exists(), "the sandbox was handed it");
    r.nothing_leaked(&said);
    assert_eq!(
        fs::read_to_string(r.moving("back.request")).unwrap(),
        "skein-fleet\n"
    );
}

/// **A move back that the sandbox refuses leaves no backup in it, and one that works clears the
/// folder.**
///
/// What would make it fail: the sandbox's copy removed only when all went well.
#[test]
fn a_move_back_leaves_no_backup_in_the_sandbox_either_way() {
    let r = Rig::new("refused");
    r.vm("echo 'the boxes' > back.bundle; echo written > back.result; echo 0 > back.status");
    let works = fs::read_to_string(r.top.join("bin/skein")).unwrap();
    r.script(
        "bin/skein",
        "case \"$1 $2\" in 'fleet-owner check') exit 3 ;; 'migrate receive') test -s \"$3\" && echo no room; exit 1 ;; esac",
    );
    let (out, said) = r.run(&["migrate", "--back"]);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("no room"), "{said}");
    r.nothing_leaked(&said);

    fs::write(r.top.join("bin/skein"), works).unwrap();
    let (out, said) = r.run(&["migrate", "--back"]);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("moved back"), "{said}");
    assert!(!r.moving("").exists());
    r.nothing_leaked(&said);
}

/// **A copy of passt the system has moved on from is said, with the command that refreshes it, and
/// the fleet still starts.** The script's three system paths are pointed into the rig.
///
/// What would make it fail: no comparison at start; a start refused; a word said when the two are
/// the same.
#[test]
fn an_older_copy_of_passt_is_said_and_does_not_stop_the_start() {
    let r = Rig::new("passt");
    let script = r
        .top
        .join("home/.local/share/skein-fleet/current/skein-fleet");
    let mut text = fs::read_to_string(&script).unwrap();
    let t = r.top.display().to_string();
    for (from, to) in [
        ("/usr/local/libexec", format!("{t}/libexec")),
        ("/usr/bin/passt", format!("{t}/passt")),
        (
            "/proc/sys/kernel/apparmor_restrict_unprivileged_userns",
            format!("{t}/restricted"),
        ),
    ] {
        assert!(text.contains(from), "{from}");
        text = text.replace(from, &to);
    }
    fs::write(&script, text).unwrap();
    fs::write(r.top.join("restricted"), "1\n").unwrap();
    fs::create_dir(r.top.join("libexec")).unwrap();
    r.script("libexec/skein-passt", "# 1");
    r.script("passt", "# 1");
    r.script("vm", &format!("touch {t}/started"));

    let (out, said) = r.run(&["start"]);
    assert!(out.status.success(), "{said}");
    assert!(!said.contains("older copy"), "{said}");
    fs::remove_file(r.top.join("started")).unwrap();

    r.script("passt", "# 2");
    let (out, said) = r.run(&["start"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains(&format!(
            "sudo install -m 0755 {t}/passt {t}/libexec/skein-passt && "
        )),
        "{said}"
    );
    assert!(r.top.join("started").exists());
}

/// **The VM's console is shown without what would steer the terminal.**
///
/// What would make it fail: the journal's lines printed as they are.
#[test]
fn the_console_is_shown_without_control_characters() {
    let r = Rig::new("log");
    fs::write(
        r.top.join("console"),
        "[\u{1b}[0;32m  OK  \u{1b}[0m] up\u{7}\r\n\tcafé\n",
    )
    .unwrap();
    let (out, said) = r.run(&["log"]);
    assert!(out.status.success(), "{said}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[  OK  ] up\n\tcafé\n"
    );
}

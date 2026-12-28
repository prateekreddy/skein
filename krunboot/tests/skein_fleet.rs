//! `skein-fleet` as it ships, with the real `skein-krun`, against a made-up host: `sbx`, `skein`,
//! `systemctl` and `journalctl` are stand-ins on the PATH, and `systemctl start` runs the script
//! `<top>/vm`, which does what the VM would do to the share. `<top>/active` is there while the VM
//! runs, and `<top>/sandbox` says whether the sandbox does; each has the cockpit's port meanwhile, and
//! `<top>/both` is made when one starts while the other has it.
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
        r.krun();
        symlink(r.top.join("krun"), current.join("skein-krun")).unwrap();
        r.sandbox("running");
        let t = r.top.display();
        r.script(
            "bin/systemctl",
            &format!(
                "case \"$*\" in\n\
                 *' start '*) ! grep -q running {t}/sandbox || touch {t}/both\n\
                 touch {t}/active; [ ! -x {t}/vm ] || {t}/vm ;;\n\
                 *' stop '* | *' disable --now '*) rm -f {t}/active ;;\n\
                 *' is-active '*) [ -f {t}/active ] ;;\n\
                 esac"
            ),
        );
        // Only whether something has the port: 7 is curl's code for a connection refused.
        r.script(
            "bin/curl",
            &format!(
                "[ -f {t}/active ] || [ -f {t}/held ] || grep -q running {t}/sandbox || exit 7"
            ),
        );
        r.script(
            "bin/ss",
            &format!("[ ! -f {t}/held ] || sed -n 1p {t}/held"),
        );
        r.script("bin/journalctl", &format!("cat {t}/console 2>/dev/null"));
        // The sandbox's /var/tmp is `<top>/inside`.
        r.script(
            "bin/sbx",
            &format!(
                "echo \"$@\" >> {t}/sbx\n\
                 up() {{ [ ! -f {t}/active ] || touch {t}/both; echo running > {t}/sandbox; }}\n\
                 case $1 in\n\
                 ls) printf '{{ \"sandboxes\": [\\n {{ \"name\": \"skein-fleet\", \"id\": \"1\",\\n \
                 \"status\": \"%s\", \"ports\": [{{\"host_port\":7878}}] }} ] }}\\n' \"$(cat {t}/sandbox)\"; exit ;;\n\
                 ports) echo 'HOST IP HOST PORT SANDBOX PORT PROTOCOL'; echo '127.0.0.1 7878 7878 tcp'; exit ;;\n\
                 stop) echo stopped > {t}/sandbox; exit ;;\n\
                 run) up; exit ;;\n\
                 esac\n\
                 grep -q running {t}/sandbox || up\n\
                 shift; [ \"$1\" != -i ] || shift; shift\n\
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

    /// The real `skein-krun`, which here has no VM to ask, so `status` answers for `<top>/active`.
    fn krun(&self) {
        self.script(
            "krun",
            &format!(
                "if [ \"$1\" = status ]; then [ ! -f {}/active ] || echo ok state=ready; exit; fi\n\
                 exec {} \"$@\"",
                self.top.display(),
                env!("CARGO_BIN_EXE_skein-krun")
            ),
        );
    }

    fn sandbox(&self, state: &str) {
        fs::write(self.top.join("sandbox"), format!("{state}\n")).unwrap();
    }

    fn sandbox_is(&self, state: &str) -> bool {
        fs::read_to_string(self.top.join("sandbox")).unwrap().trim() == state
    }

    /// What was asked of `sbx`, one command a line.
    fn asked_of_sbx(&self) -> String {
        fs::read_to_string(self.top.join("sbx")).unwrap_or_default()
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
        let script = "home/.local/share/skein-fleet/current/skein-fleet";
        self.command(&self.top.join(script), args, &[])
    }

    fn command(&self, script: &Path, args: &[&str], env: &[(&str, &Path)]) -> (Output, String) {
        let out = self
            .asks(script, args)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        (out, said)
    }

    fn asks(&self, script: &Path, args: &[&str]) -> Command {
        let path = std::env::var("PATH").unwrap();
        let mut c = Command::new("sh");
        c.arg(script)
            .args(args)
            .env("HOME", self.top.join("home"))
            .env("PATH", format!("{}:{path}", self.top.join("bin").display()))
            .env("TMPDIR", self.busy())
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME");
        c
    }

    /// Where a command says that it is under way: outside `top`, whose files a walk compares.
    fn busy(&self) -> PathBuf {
        let at = self.top.with_extension("busy");
        fs::create_dir_all(&at).unwrap();
        at
    }

    /// The host's own folder is as it was, nothing of the backup is left in the sandbox, and the
    /// sandbox and the VM never both had the port.
    fn nothing_leaked(&self, said: &str) {
        assert!(!self.top.join("both").exists(), "both ran at once\n{said}");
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
        let _ = fs::remove_dir_all(self.saved());
        let _ = fs::remove_dir_all(self.top.with_extension("busy"));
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
    // The sandbox is stopped, and stopped only once the backup in it was taken away.
    assert!(r.sandbox_is("stopped"), "{said}");
    let asked = r.asked_of_sbx();
    let at = |what: &str| {
        asked
            .rfind(what)
            .unwrap_or_else(|| panic!("no {what}: {asked}"))
    };
    assert!(
        at("exec skein-fleet rm -f") < at("stop skein-fleet"),
        "{asked}"
    );
    assert!(!said.contains("the move is not finished"), "{said}");
}

/// **A sandbox that is stopped is not started beside the VM**: a command in it would start it, on
/// the port the VM has. Both ways, and the move back ends with the sandbox up on its own.
///
/// What would make it fail: the first `sbx exec` of either move before the VM has stopped; the
/// sandbox left as `sbx exec` started it, which ends with the last command.
#[test]
fn a_stopped_sandbox_is_started_only_once_the_vm_has_stopped() {
    let r = Rig::new("turns");
    r.sandbox("stopped");
    fs::write(r.top.join("active"), "").unwrap();
    r.vm("echo received > result; echo 0 > status");
    let (out, said) = r.run(&["migrate"]);
    assert!(out.status.success(), "{said}");
    r.nothing_leaked(&said);
    assert!(r.sandbox_is("stopped") && r.top.join("active").exists());

    r.vm("echo 'the boxes' > back.bundle; echo written > back.result; echo 0 > back.status");
    let (out, said) = r.run(&["migrate", "--back"]);
    assert!(out.status.success(), "{said}");
    r.nothing_leaked(&said);
    assert!(r.sandbox_is("running") && !r.top.join("active").exists());
    let kit = r.top.join("home/.skein/fleet-kit");
    let last = format!(
        "stop skein-fleet\nrun -d --name skein-fleet --kit {}\n",
        kit.display()
    );
    assert!(r.asked_of_sbx().contains(&last), "{}", r.asked_of_sbx());
}

/// **A move the VM does not receive says that the sandbox is stopped and how to go back to it**, and
/// one the sandbox refuses to begin leaves it running. Once what stood in the way is mended, the same
/// line moves it.
///
/// What would make it fail: the sandbox stopped before the backup is whole; no word of it; the VM's
/// refusal left there, by which its next boot receives nothing.
#[test]
fn a_move_that_fails_says_how_the_sandbox_is_and_how_to_go_back() {
    let r = Rig::new("notreceived");
    let works = fs::read_to_string(r.top.join("bin/skein")).unwrap();
    r.script("bin/skein", "exit 1");
    let (out, said) = r.run(&["migrate"]);
    assert!(!out.status.success(), "{said}");
    assert!(r.sandbox_is("running"), "{said}");
    assert!(
        !r.asked_of_sbx().contains("\nstop "),
        "{}",
        r.asked_of_sbx()
    );

    fs::write(r.top.join("bin/skein"), works).unwrap();
    r.vm("echo no room > result; echo 1 > status");
    let (out, said) = r.run(&["migrate"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("The sandbox skein-fleet is stopped"),
        "{said}"
    );
    assert!(
        said.contains("sbx run -d --name skein-fleet --kit "),
        "{said}"
    );
    r.nothing_leaked(&said);

    // As the image's skein-cockpit: a boot receives a move that no boot has answered.
    r.vm("[ -f status ] || { echo received > result; echo 0 > status; }");
    let (out, said) = r.run(&["migrate"]);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("moved. The cockpit is at"), "{said}");
    r.nothing_leaked(&said);
}

/// **Nothing is started where something else has the cockpit's port**, and what has it is said, with
/// what to run. An sbx sandbox is named with the move, and a program by its name.
///
/// What would make it fail: a start that does not look; the sandbox stopped for the person; the
/// port's other holder taken for the VM's cockpit by `wait`.
#[test]
fn a_start_says_what_has_the_cockpits_port() {
    let r = Rig::new("port");
    let (out, said) = r.run(&["start"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("the sbx sandbox skein-fleet has 127.0.0.1:7878"),
        "{said}"
    );
    assert!(
        said.contains("skein-fleet migrate --sandbox skein-fleet\n"),
        "{said}"
    );
    assert!(
        said.contains("sbx stop skein-fleet && skein-fleet start\n"),
        "{said}"
    );
    assert!(!r.top.join("active").exists() && r.sandbox_is("running"));

    r.sandbox("stopped");
    let held = "LISTEN 0 5 127.0.0.1:7878 0.0.0.0:* users:((\"python3\",pid=4242,fd=3))\n";
    fs::write(r.top.join("held"), held).unwrap();
    let (out, said) = r.run(&["start"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("python3 (process 4242) has 127.0.0.1:7878"),
        "{said}"
    );
    assert!(!said.contains("sbx"), "{said}");
    assert!(!r.top.join("active").exists());

    // The VM's own hold on it is no reason not to start it again.
    fs::remove_file(r.top.join("held")).unwrap();
    for _ in 0..2 {
        let (out, said) = r.run(&["start"]);
        assert!(out.status.success(), "{said}");
    }
}

/// **An install beside an sbx fleet installs, and leaves the VM for the move to start.** The sbx
/// fleet's cockpit answers there, and is not taken for the VM's.
///
/// What would make it fail: the install starting the VM, or ending as if its cockpit had answered.
#[test]
fn an_install_beside_an_sbx_fleet_leaves_the_vm_for_the_move() {
    let r = Rig::installed("beside", "1");
    let (_, said) = r.run(&["stop"]);
    assert!(!r.top.join("active").exists(), "{said}");
    r.sandbox("running");
    let install = ["install", "--release-url", "http://127.0.0.1:8765"];
    let (out, said) = r.sh(&r.top.join("first"), &install);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(
        said.contains("sbx stop skein-fleet && skein-fleet create\n"),
        "{said}"
    );
    assert!(!said.contains("the cockpit answered"), "{said}");
    r.vm("echo received > result; echo 0 > status");
    let (out, said) = r.run(&["migrate"]);
    assert!(out.status.success(), "{said}");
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

/// **A move back that is run again while the VM is still writing waits for that backup** (SKEIN-2162),
/// with the sandbox stopped and with it running: nothing is stopped, and nothing is written twice.
///
/// What would make it fail: the VM stopped before it is asked what it is doing, or because it has no
/// status yet.
#[test]
fn a_move_back_run_again_waits_for_the_backup_that_is_being_written() {
    for sandbox in ["stopped", "running"] {
        let r = Rig::new(&format!("waits{sandbox}"));
        r.sandbox(sandbox);
        r.script("bin/sleep", "exec /bin/sleep 0.2");
        fs::create_dir_all(r.moving("")).unwrap();
        fs::write(r.top.join("active"), "").unwrap();
        fs::write(r.moving("back.request"), "skein-fleet\n").unwrap();
        r.vm(&format!("touch {}/restarted", r.top.display()));
        // The VM, which was started for it before this.
        let folder = r.moving("");
        let vm = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            fs::write(folder.join("back.bundle"), "the boxes\n").unwrap();
            fs::write(folder.join("back.result"), "written\n").unwrap();
            fs::write(folder.join("back.status"), "0\n").unwrap();
        });
        let (out, said) = r.run(&["migrate", "--back"]);
        vm.join().unwrap();
        assert!(!r.top.join("restarted").exists(), "{sandbox}: {said}");
        assert!(out.status.success(), "{sandbox}: {said}");
        assert!(said.contains("moved back"), "{sandbox}: {said}");
        if sandbox == "stopped" {
            r.nothing_leaked(&said);
        }
    }
}

/// **A move back whose VM has ended says so, and how to go on** (SKEIN-2162), rather than waiting out
/// its time. The clock is ten seconds on each time it is read.
///
/// What would make it fail: a wait that looks only for the status.
#[test]
fn a_move_back_whose_vm_has_ended_is_not_waited_for() {
    let r = Rig::new("ended");
    let t = r.top.display();
    r.script("bin/sleep", "");
    r.script(
        "bin/date",
        &format!(
            "[ \"$*\" = +%s ] || exec /bin/date \"$@\"\n\
             n=$(($(cat {t}/clock 2>/dev/null || echo 0) + 10)); echo $n > {t}/clock; echo $n"
        ),
    );
    r.vm(&format!("rm -f {t}/active"));
    let (out, said) = r.run(&["migrate", "--back"]);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("the VM is not running, so "), "{said}");
    assert!(
        said.contains("    skein-fleet migrate --back --sandbox skein-fleet\n"),
        "{said}"
    );
}

/// **A backup that ends early is written again by the next run**, not sent again (SKEIN-2162): the VM
/// has a whole one to give, and one it once called done can have been cut off.
///
/// What would make it fail: the VM's status left there, by which the same file is sent each time.
#[test]
fn a_move_back_the_sandbox_finds_incomplete_is_written_again() {
    let r = Rig::new("incomplete");
    let t = r.top.display();
    r.vm("[ ! -f back.status ] || exit 0\n\
          printf '{\"backup\":\"one\"}' > ../moving-out.json\n\
          boxes=whole; [ -f ../../../once ] || boxes=cut; touch ../../../once\n\
          printf '{\"created\":\"one\"}\\n%s\\n' $boxes > back.bundle; echo written > back.result; echo 0 > back.status");
    let works = fs::read_to_string(r.top.join("bin/skein")).unwrap();
    r.script(
        "bin/skein",
        &format!(
            "if [ \"$1 $2\" = 'migrate receive' ] && ! grep -q whole \"$3\"; then\n\
             echo \"$3 is incomplete: the file ends inside it\"; exit 1; fi\n{}",
            works.trim_start_matches("#!/bin/sh\n")
        ),
    );
    let (out, said) = r.run(&["migrate", "--back"]);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("is incomplete"), "{said}");
    let (out, said) = r.run(&["migrate", "--back"]);
    assert!(out.status.success(), "{t}: {said}");
    assert!(said.contains("moved back"), "{said}");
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
    r.sandbox("stopped");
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
    let (out, said) = r.run(&["stop"]);
    assert!(out.status.success(), "{said}");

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

impl Rig {
    /// Put the script this host's paths, so what it reads and writes as root is in the rig, and
    /// what it runs as root is written to `<top>/root`; of that, only files are put in place.
    fn host(&self) {
        let t = self.top.display().to_string();
        self.sandbox("stopped");
        let script = self
            .top
            .join("home/.local/share/skein-fleet/current/skein-fleet");
        fs::write(
            &script,
            self.on_this_host(&fs::read_to_string(&script).unwrap()),
        )
        .unwrap();
        for d in ["linger", "libexec", "managers", "serve"] {
            fs::create_dir_all(self.top.join(d)).unwrap();
        }
        fs::write(self.top.join("kvm"), "").unwrap();
        fs::write(self.top.join("restricted"), "0\n").unwrap();
        self.script(
            "bin/sudo",
            &format!("echo \"$@\" >> {t}/root; case $1 in install | mkdir) \"$@\" ;; esac"),
        );
        self.script("bin/passt", "");
        // A fetch is a copy out of `<top>/serve`; the cockpit answers with what `<top>/http` holds.
        self.script(
            "bin/curl",
            &format!(
                "case \"$*\" in *http_code*) cat {t}/http 2>/dev/null; exit 0 ;; esac\n\
                 case \"$*\" in *--noproxy*) [ -f {t}/active ] || [ -f {t}/held ] || \
                 grep -q running {t}/sandbox || exit 7; exit 0 ;; esac\n\
                 while [ $# -gt 1 ]; do [ \"$1\" != -o ] || o=$2; shift; done\n\
                 cp {t}/serve/\"${{1##*/}}\" \"$o\""
            ),
        );
    }

    fn on_this_host(&self, script: &str) -> String {
        let t = self.top.display().to_string();
        let mut text = script.to_string();
        for (from, to) in [
            ("/dev/kvm", "/kvm"),
            ("/usr/local/libexec", "/libexec"),
            ("/var/lib/systemd/linger", "/linger"),
            ("/etc/systemd/system", "/managers"),
            ("/etc/apparmor.d", "/apparmor.d"),
            ("/usr/bin/passt", "/passt"),
            (
                "/proc/sys/kernel/apparmor_restrict_unprivileged_userns",
                "/restricted",
            ),
        ] {
            assert!(text.contains(from), "{from}");
            text = text.replace(from, &format!("{t}{to}"));
        }
        let run = "run() { printf '+ %s\\n' \"$*\" >&2; \"$@\"; }";
        assert!(text.contains(run));
        text.replace(run, CUT_RUN)
    }

    /// Serve a release named `v`, whose skein-fleet says so in the service it writes.
    fn serve(&self, v: &str) {
        let x = self.top.join("x");
        let _ = fs::remove_dir_all(&x);
        fs::create_dir_all(x.join("apparmor")).unwrap();
        let script =
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("install/skein-fleet"))
                .unwrap()
                .replace(
                    "skein's fleet VM, written by",
                    &format!("release {v}, written by"),
                );
        fs::write(x.join("skein-fleet"), self.on_this_host(&script)).unwrap();
        symlink(self.top.join("krun"), x.join("skein-krun")).unwrap();
        fs::write(x.join("VERSION"), v).unwrap();
        fs::write(x.join("last"), "the end of the release").unwrap();
        for f in [
            "skein-vmmjail",
            "apparmor/skein-vmmjail",
            "apparmor/skein-passt",
        ] {
            fs::write(x.join(f), format!("{f} of {v}")).unwrap();
        }
        let uname = |of| {
            let out = self.asks(Path::new("-c"), &[&format!("uname {of}")]);
            let out = { out }.output().unwrap().stdout;
            String::from_utf8(out).unwrap().trim().to_lowercase()
        };
        let arch = uname("-m").replace("arm64", "aarch64");
        let name = format!("skein-fleet-{}-{arch}.tar.gz", uname("-s"));
        let made = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "tar --sort=name --mtime=@0 -czf ../serve/{name} VERSION skein-fleet skein-krun skein-vmmjail last apparmor && \
                 cd ../serve && sha256sum {name} > SHA256SUMS"
            ))
            .current_dir(&x)
            .status()
            .unwrap();
        assert!(made.success());
    }

    /// A host with the release `v` installed, made by the script's own fetch.
    fn installed(name: &str, v: &str) -> Rig {
        let r = Rig::new(name);
        r.host();
        let data = r.data();
        let script = data.join("current/skein-fleet");
        fs::copy(&script, r.top.join("first")).unwrap();
        fs::remove_dir_all(data.join("current")).unwrap();
        fs::write(r.top.join("http"), "401").unwrap();
        r.serve(v);
        let (out, said) = r.sh(
            &r.top.join("first"),
            &["install", "--release-url", "http://127.0.0.1:8765"],
        );
        assert!(out.status.success(), "{said}");
        r
    }

    fn data(&self) -> PathBuf {
        self.top.join("home/.local/share/skein-fleet")
    }

    fn sh(&self, script: &Path, args: &[&str]) -> (Output, String) {
        self.command(script, args, &[])
    }

    fn releases(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.data().join("releases"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }

    fn unit(&self) -> String {
        fs::read_to_string(
            self.top
                .join("home/.config/systemd/user/skein-fleet.service"),
        )
        .unwrap()
    }

    fn as_root(&self) -> String {
        fs::read_to_string(self.top.join("root")).unwrap_or_default()
    }
}

/// **The VM is told which release it runs**, on its kernel command line, which is what skein's page
/// holds against the newest one: after an update, the new one.
///
/// What would make it fail: `skein.release=` left out of what `run` hands `skein-krun`, or taken from
/// something an update leaves as it was.
#[cfg(target_os = "linux")]
#[test]
fn the_vm_is_told_which_release_it_runs() {
    let r = Rig::installed("told", "v1.0.0");
    let told = || {
        let given = r.top.join("given");
        let t = r.top.display();
        r.script(
            "krun",
            &format!("[ \"$1\" != up ] || echo \"$*\" > {t}/given"),
        );
        let (out, said) = r.run(&["run", "--service"]);
        assert!(out.status.success(), "{said}");
        let given = fs::read_to_string(given).unwrap();
        let word = given.split(' ').find(|w| w.starts_with("skein.release="));
        r.krun();
        word.unwrap_or_else(|| panic!("no skein.release= in {given}"))
            .to_string()
    };
    assert_eq!(told(), "skein.release=v1.0.0");
    r.serve("v1.1.0");
    let (out, said) = r.run(&["update", "--release-url", "http://127.0.0.1:8765"]);
    assert!(out.status.success(), "{said}");
    assert_eq!(told(), "skein.release=v1.1.0");
}

/// **A release cut off on its way in is not taken for a whole one.** The temporary directory is on
/// another file system, as `/tmp` often is, and the `mv` stand-in stops half way where a real one
/// killed there would have: only a move across file systems has a half way.
///
/// What would make it fail: unpacking somewhere else and moving it to the release's name.
#[test]
fn a_release_cut_off_half_way_is_fetched_again() {
    let r = Rig::installed("whole", "1");
    r.serve("2");
    r.script(
        "bin/mv",
        "if [ -d \"$1\" ] && [ \"$(stat -c %d \"$1\")\" != \"$(stat -c %d \"$(dirname \"$2\")\")\" ]; then\n\
         mkdir \"$2\" && cp \"$1/VERSION\" \"$2\"; kill -9 $PPID; exit 1; fi\nexec /bin/mv \"$@\"",
    );
    let shm = Path::new("/dev/shm").join(format!("skein-fleet-{}", std::process::id()));
    fs::create_dir_all(&shm).unwrap();
    let dev = |p: &Path| std::os::unix::fs::MetadataExt::dev(&fs::metadata(p).unwrap());
    assert_ne!(dev(&shm), dev(&r.top), "the test needs two file systems");
    let script = r.data().join("current/skein-fleet");
    let update = ["update", "--release-url", "http://127.0.0.1:8765"];
    let tmp = [("TMPDIR", shm.as_path())];
    let _ = r.command(&script, &update, &tmp);
    // Whether that one was cut off or not, the next has a whole release to run.
    let (out, said) = r.command(&script, &update, &tmp);
    let _ = fs::remove_dir_all(&shm);
    assert!(out.status.success(), "{said}");
    let two = r.data().join("releases/2");
    assert!(two.join("last").exists(), "{said}");
    assert_eq!(fs::read_link(r.data().join("current")).unwrap(), two);

    // An unpack that fails names nothing, and leaves nothing.
    r.serve("3");
    r.script("bin/tar", "/bin/tar \"$@\"; exit 1");
    let (out, said) = r.run(&update);
    assert!(!out.status.success(), "{said}");
    assert_eq!(r.releases(), ["1", "2"], "{said}");
}

/// **A command that changes the fleet is refused while another of them is under way** (SKEIN-2165), and
/// changes nothing; one that was killed holds up none.
///
/// What would make it fail: the second one going on (it swaps the release under the first); a killed
/// one's record taken for one under way.
#[test]
fn a_command_that_changes_the_fleet_is_refused_beside_another() {
    let r = Rig::installed("two", "1");
    r.serve("2");
    let (out, said) = r.run(&["update", "--release-url", "http://127.0.0.1:8765"]);
    assert!(out.status.success(), "{said}");
    r.serve("3");
    // The next download stands still until it is let go.
    let curl = fs::read_to_string(r.top.join("bin/curl")).unwrap();
    let t = r.top.display();
    r.script(
        "bin/curl",
        &format!(
            "case \"$*\" in *SHA256SUMS*) touch {t}/asked\n\
             while [ -d {t} ] && [ ! -e {t}/go ]; do sleep 0.1; done ;; esac\n{curl}"
        ),
    );
    let script = r.data().join("current/skein-fleet");
    let update = ["update", "--release-url", "http://127.0.0.1:8765"];
    let first = || {
        let mut c = r.asks(&script, &update);
        c.stderr(std::process::Stdio::null());
        let _ = fs::remove_file(r.top.join("asked"));
        let child = c.spawn().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !r.top.join("asked").exists() {
            assert!(
                std::time::Instant::now() < until,
                "the update asked nothing"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child
    };
    let on = || fs::read_link(r.data().join("current")).unwrap();
    let mut under_way = first();
    for second in [&["rollback"][..], &update, &["resize", "--memory", "2048"]] {
        let (out, said) = r.run(second);
        assert!(!out.status.success(), "{second:?}: {said}");
        assert!(
            said.contains(&format!("(process {})", under_way.id())),
            "{said}"
        );
        assert_eq!(on(), r.data().join("releases/2"), "{second:?}: {said}");
    }
    under_way.kill().unwrap();
    under_way.wait().unwrap();
    let mut again = first();
    fs::write(r.top.join("go"), "").unwrap();
    assert!(again.wait().unwrap().success());
    assert_eq!(on(), r.data().join("releases/3"));
}

/// **An update writes the service the new release wants, and keeps that release and the one before
/// it**; a rollback goes back to both the release and its service.
///
/// What would make it fail: the unit written only by `create`; the old release's script writing
/// it; every release kept, or the one a rollback needs taken away.
#[test]
fn an_update_writes_the_service_again_and_keeps_two_releases() {
    let r = Rig::installed("update", "1");
    for v in ["2", "3"] {
        r.serve(v);
        let (out, said) = r.run(&["update", "--release-url", "http://127.0.0.1:8765"]);
        assert!(out.status.success(), "{said}");
        assert!(
            r.unit().contains(&format!("release {v}, written by")),
            "{}",
            r.unit()
        );
    }
    assert_eq!(r.releases(), ["2", "3"]);
    let (out, said) = r.run(&["rollback"]);
    assert!(out.status.success(), "{said}");
    assert!(r.unit().contains("release 2, written by"), "{}", r.unit());
    assert_eq!(
        fs::read_link(r.data().join("current")).unwrap(),
        r.data().join("releases/2")
    );
}

/// **Later updates fetch from the address the last release came from** (SKEIN-2195): a test version goes
/// on updating from its own, and one moved to the ordinary releases does not go back to it. An address
/// that answered with no release is not kept.
///
/// What would make it fail: the address given to an update, or to an install over another release, used
/// that once; or kept before it has answered.
#[test]
fn later_updates_fetch_from_the_address_that_was_given_last() {
    let r = Rig::installed("address", "1");
    let asks = |url: &str| {
        let (out, said) = r.run(&["update"]);
        assert!(out.status.success(), "{said}");
        assert!(said.contains(&format!("{url}/SHA256SUMS")), "{url}: {said}");
    };
    asks("http://127.0.0.1:8765");
    for (v, verb) in [("2", "update"), ("3", "install")] {
        r.serve(v);
        let url = format!("http://127.0.0.1:8765/{verb}");
        let (out, said) = r.run(&[verb, "--release-url", &url]);
        assert!(out.status.success(), "{said}");
        asks(&url);
    }
    let sums = r.top.join("serve/SHA256SUMS");
    let had = fs::read(&sums).unwrap();
    fs::remove_file(&sums).unwrap();
    let (out, said) = r.run(&["update", "--release-url", "http://127.0.0.1:8765/wrong"]);
    assert!(!out.status.success(), "{said}");
    fs::write(&sums, had).unwrap();
    asks("http://127.0.0.1:8765/install");
}

/// **A rollback brings back the address its release came from** (SKEIN-2197), and a rollback of that one
/// the other's, so a plain update after leaving a test version does not fetch it again. That holds for
/// an update that was cut short too. A release with no address noted leaves the setting as it is.
///
/// What would make it fail: the address left as the last update gave it; or emptied where none is noted.
#[test]
fn a_rollback_brings_back_the_address_its_release_came_from() {
    let r = Rig::installed("addressback", "1");
    let test = "http://127.0.0.1:8765/test";
    let ordinary = "http://127.0.0.1:8765";
    let saved = |url: &str, when: &str| {
        let line = format!(": \"${{SKEIN_FLEET_RELEASE_URL:={url}}}\"");
        let settings = r.settings();
        assert!(settings.lines().any(|l| l == line), "{when}: {settings}");
    };
    let done = |args: &[&str]| {
        let (out, said) = r.run(args);
        assert!(out.status.success(), "{args:?}: {said}");
        said
    };
    // Another address for the same release is that release's from then on.
    done(&["update", "--release-url", ordinary]);
    r.serve("2");
    done(&["update", "--release-url", test]);
    saved(test, "on the test version");
    done(&["rollback"]);
    saved(ordinary, "back on the first");
    done(&["rollback"]);
    saved(test, "forward again");
    done(&["rollback"]);
    let said = done(&["update"]);
    assert!(
        said.contains(&format!("{ordinary}/SHA256SUMS")),
        "a plain update: {said}"
    );

    // On 2 from the ordinary address now, and an update to 3 that stops before it has started it.
    r.serve("3");
    let systemctl = fs::read_to_string(r.top.join("bin/systemctl")).unwrap();
    r.script("bin/systemctl", "kill -9 $PPID; exit 1");
    let (out, said) = r.run(&["update", "--release-url", test]);
    assert!(!out.status.success(), "{said}");
    saved(test, "cut short");
    fs::write(r.top.join("bin/systemctl"), systemctl).unwrap();
    done(&["rollback"]);
    saved(ordinary, "the update that was cut short is undone");

    done(&["update", "--release-url", test]);
    fs::remove_file(r.data().join("releases/2/.from")).unwrap();
    done(&["rollback"]);
    saved(test, "none noted");
}

/// **An update to the release in use downloads only the list of hashes** (SKEIN-2112), and stops
/// nothing; one to a release that is kept, after a rollback, goes to it without downloading it either.
/// A release whose files are not as they were unpacked is fetched again and replaced, by an update and
/// by an install.
///
/// What would make it fail: the release downloaded before the list is read; "already on" said of a
/// release by its name while a file of it is gone or changed; the replaced one made the release a
/// rollback goes back to.
#[test]
fn an_update_to_the_release_in_use_downloads_nothing_large_and_repairs_it() {
    let r = Rig::installed("newest", "1");
    r.serve("2");
    let update = ["update", "--release-url", "http://127.0.0.1:8765"];
    let install = ["install", "--release-url", "http://127.0.0.1:8765"];
    let (out, said) = r.run(&update);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("updated from 1 to 2"), "{said}");
    let downloads = |said: &str| said.matches("--progress-bar").count();

    let (out, said) = r.run(&update);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("skein-fleet: already on 2"), "{said}");
    assert_eq!(downloads(&said), 0, "{said}");
    assert!(!said.contains("systemctl"), "{said}");

    // Where the release in use is: the one put in a damaged one's place is beside it.
    let used = || fs::canonicalize(r.data().join("current")).unwrap();
    let last = || fs::read_to_string(used().join("last")).unwrap_or_default();
    for args in [&update, &install] {
        for damage in ["gone", "changed"] {
            match damage {
                "gone" => fs::remove_file(used().join("last")).unwrap(),
                _ => fs::write(used().join("last"), "something else").unwrap(),
            }
            let (out, said) = r.run(args);
            assert!(out.status.success(), "{args:?}, {damage}: {said}");
            assert_eq!(downloads(&said), 1, "{args:?}, {damage}: {said}");
            assert_eq!(last(), "the end of the release", "{args:?}, {damage}");
            assert!(!said.contains("already on"), "{args:?}, {damage}: {said}");
            assert!(r.top.join("active").exists(), "{args:?}, {damage}: {said}");
            assert_eq!(r.releases().len(), 2, "{args:?}, {damage}: {said}");
            assert_eq!(r.names("previous").as_deref(), Some("1"), "{said}");
        }
    }

    let (out, said) = r.run(&["rollback"]);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("rolled back from 2 to 1"), "{said}");
    let (out, said) = r.run(&update);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("updated from 1 to 2"), "{said}");
    assert_eq!(downloads(&said), 0, "{said}");

    // One unpacked by a skein-fleet that kept no hashes is known once it has been downloaded again.
    fs::remove_file(used().join(".archive")).unwrap();
    fs::remove_file(used().join(".files")).unwrap();
    for times in [1, 0] {
        let (out, said) = r.run(&update);
        assert!(out.status.success(), "{said}");
        assert!(said.contains("skein-fleet: already on 2"), "{said}");
        assert_eq!(downloads(&said), times, "{said}");
    }
}

// ## Every command that changes the install, cut short at every step

/// `run`, the script's one place for a step, as it is in the walk below: it ends the command and
/// everything it started before its `$CUT.at`th half step or after it, as a power cut would.
const CUT_RUN: &str = r#"cut_here() {
    [ -n "${CUT:-}" ] || return 0
    printf '%s\n' "$*" >> "$CUT.n"
    [ "$(wc -l < "$CUT.n")" != "$(cat "$CUT.at")" ] || kill -9 0
}
run() {
    printf '+ %s\n' "$*" >&2
    cut_here before "$@"
    cut_run=0; "$@" || cut_run=$?
    cut_here after "$@"
    return "$cut_run"
}"#;

/// What is on this host, by path: a file's text, a link's end, or nothing for a directory.
type Tree = std::collections::BTreeMap<String, String>;

impl Rig {
    fn saved(&self) -> PathBuf {
        self.top.with_extension("saved")
    }

    /// A host nothing of skein was ever on, whose stand-ins do what root, the service manager and
    /// the package manager would, in the rig: as `os`, `Linux` as Ubuntu is, or `Darwin`.
    fn bare(name: &str, os: &str) -> Rig {
        let r = Rig::new(name);
        let t = r.top.display().to_string();
        if os == "Darwin" {
            r.script(
                "bin/uname",
                "case $1 in -m) echo arm64 ;; *) echo Darwin ;; esac",
            );
        }
        r.host();
        fs::copy(r.data().join("current/skein-fleet"), r.top.join("first")).unwrap();
        fs::remove_dir_all(r.top.join("home/.local")).unwrap();
        fs::remove_dir_all(r.top.join("home/.skein")).unwrap();
        for d in ["apparmor.d", "profiles"] {
            fs::create_dir(r.top.join(d)).unwrap();
        }
        fs::write(r.top.join("restricted"), "1\n").unwrap();
        fs::write(r.top.join("http"), "401").unwrap();
        r.script("passt", "");
        r.script(
            "krun",
            &format!(
                "case $1 in\n\
                 status) [ ! -f {t}/active ] || echo ok state=ready ;;\n\
                 stop) rm -f {t}/active ;;\n\
                 handoff) exec {} \"$@\" ;;\n\
                 esac",
                env!("CARGO_BIN_EXE_skein-krun")
            ),
        );
        // One that runs already is not started again. `<top>/vm` is what the guest does.
        r.script(
            "boot",
            &format!(
                "[ ! -f {t}/active ] || exit 0\n\
                 ! grep -q running {t}/sandbox || touch {t}/both\n\
                 touch {t}/active; [ ! -x {t}/vm ] || exec {t}/vm"
            ),
        );
        r.script("bin/codesign", "");
        r.script("bin/apparmor_parser", "");
        r.script(
            "bin/dpkg-query",
            &format!("[ ! -f {t}/package ] || echo install ok installed"),
        );
        r.script(
            "bin/sudo",
            &format!(
                "case \"$*\" in\n\
                 'loginctl enable-linger '*) touch {t}/linger/$3 ;;\n\
                 'loginctl disable-linger '*) rm -f {t}/linger/$3 ;;\n\
                 'systemctl daemon-reload') find {t}/managers -type f > {t}/managed ;;\n\
                 'apparmor_parser -r '*) cp $3 {t}/profiles ;;\n\
                 'apparmor_parser -R '*) [ -f $3 ] && rm {t}/profiles/${{3##*/}} ;;\n\
                 'apt-get install '*) touch {t}/package ;;\n\
                 'apt-get purge '*) rm -f {t}/package ;;\n\
                 *) exec \"$@\" ;;\n\
                 esac"
            ),
        );
        r.script(
            "bin/systemctl",
            &format!(
                "unit={t}/home/.config/systemd/user/skein-fleet.service\n\
                 case \"$2 $3\" in\n\
                 'daemon-reload ') if [ -f $unit ]; then cp $unit {t}/loaded; else rm -f {t}/loaded; fi ;;\n\
                 'enable '*) touch {t}/enabled ;;\n\
                 'disable '*) rm -f {t}/enabled; case \"$*\" in *--now*) rm -f {t}/active ;; esac ;;\n\
                 'start '*) [ -f {t}/loaded ] && {t}/boot ;;\n\
                 'stop '*) rm -f {t}/active ;;\n\
                 'is-active '*) [ -f {t}/active ] ;;\n\
                 esac"
            ),
        );
        r.script(
            "bin/launchctl",
            &format!(
                "case $1 in\n\
                 bootstrap) [ -f \"$3\" ] && [ ! -f {t}/loaded ] && cp \"$3\" {t}/loaded && {t}/boot ;;\n\
                 kickstart) [ -f {t}/loaded ] && {t}/boot ;;\n\
                 bootout) [ -f {t}/loaded ] && rm -f {t}/loaded {t}/active ;;\n\
                 enable) touch {t}/enabled ;;\n\
                 disable) rm -f {t}/enabled ;;\n\
                 esac"
            ),
        );
        r
    }

    /// The same with release 1 installed and updated to 2, both run, and what the fleet has kept.
    fn with_two(name: &str, os: &str) -> Rig {
        let r = Rig::bare(name, os);
        r.serve("1");
        r.done(&INSTALL);
        r.serve("2");
        r.done(&UPDATE);
        fs::create_dir_all(r.data().join("state/volumes")).unwrap();
        fs::write(r.volume(), "every box's work").unwrap();
        fs::write(r.top.join("home/.skein/kept"), "skein's own").unwrap();
        r
    }

    fn volume(&self) -> PathBuf {
        self.data().join("state/volumes/boxes.img")
    }

    /// The command as the person has it: on their PATH, or the installer's own for an install.
    fn typed(&self, args: &[&str]) -> Option<Command> {
        let at = match args[0] {
            "install" => self.top.join("first"),
            _ => self.top.join("home/.local/bin/skein-fleet"),
        };
        at.exists().then(|| self.asks(&at, args))
    }

    fn done(&self, args: &[&str]) -> String {
        let out = self.typed(args).expect("the command").output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{args:?}: {said}");
        said
    }

    /// Run `args` cut short before and after each of its steps, each time from how the host is now,
    /// and have `then` look at what each cut left. It is given the step. The host is left as `args`
    /// makes it where nothing was cut.
    fn cut_at_each_step(&self, args: &[&str], mut then: impl FnMut(&str)) {
        let cut = self.top.join("cut");
        let _ = fs::remove_file(cut.with_extension("n"));
        put(&self.top, &self.saved());
        for at in 1.. {
            put(&self.saved(), &self.top);
            fs::write(cut.with_extension("at"), at.to_string()).unwrap();
            let mut c = self.typed(args).expect("the command");
            std::os::unix::process::CommandExt::process_group(&mut c, 0);
            let out = c.env("CUT", &cut).output().unwrap();
            let steps = fs::read_to_string(cut.with_extension("n")).unwrap_or_default();
            if steps.lines().count() < at {
                let said = String::from_utf8_lossy(&out.stderr);
                assert!(out.status.success(), "{args:?}: {said}");
                assert!(at > 2, "{args:?} has too few steps for a walk: {said}");
                return;
            }
            assert!(!out.status.success());
            let step = steps.lines().last().unwrap();
            then(&step.replace(&self.top.display().to_string(), ""));
        }
    }

    fn tree(&self) -> Tree {
        fn add(at: &Path, name: String, to: &mut Tree) {
            let Ok(meta) = fs::symlink_metadata(at) else {
                return;
            };
            let is = if meta.is_symlink() {
                format!("-> {}", fs::read_link(at).unwrap().display())
            } else if meta.is_dir() {
                for e in fs::read_dir(at).unwrap() {
                    let e = e.unwrap();
                    add(&e.path(), format!("{name}/{}", e.file_name().display()), to);
                }
                String::new()
            } else if meta.len() > 1 << 20 {
                format!("{} bytes", meta.len())
            } else {
                format!("= {}", String::from_utf8_lossy(&fs::read(at).unwrap()))
            };
            to.insert(name, is);
        }
        let mut all = Tree::new();
        for part in [
            "home",
            "libexec",
            "managers",
            "managed",
            "linger",
            "apparmor.d",
            "profiles",
            "package",
            "loaded",
            "enabled",
            "active",
            "sandbox",
            "sandbox-boxes",
            "aside",
            "inside",
        ] {
            add(&self.top.join(part), part.into(), &mut all);
        }
        // Which backup a move went by, another each time one is written.
        all.remove("home/.skein/moving-out.json");
        all
    }

    /// Cut `args` short at each step, run `again`, and hold the host to what `again` makes of it where
    /// nothing was cut. What went wrong is added to `wrong`.
    fn walk(&self, args: &[&str], again: &[&str], wrong: &mut Vec<String>) {
        put(&self.top, &self.saved());
        self.done(again);
        let want = self.tree();
        put(&self.saved(), &self.top);
        let had = self.data_kept();
        self.cut_at_each_step(args, |step| {
            let mut say = |what: String| wrong.push(format!("{args:?} cut {step}: {what}"));
            let deletes = args.contains(&"--delete-data") || args[0] == "install";
            if !deletes && self.data_kept() != had {
                say("the fleet's data is not as it was".into());
            }
            let Some(mut c) = self.typed(again) else {
                // Once an uninstall has taken the command away there is nothing more to run.
                let left = differences(&without_empty(&want), &without_empty(&self.tree()));
                if args[0] != "uninstall" || !left.is_empty() {
                    say(format!("the command is gone, and {left:?}"));
                }
                return;
            };
            let out = c.output().unwrap();
            if !out.status.success() {
                let said = String::from_utf8_lossy(&out.stderr);
                say(format!("again: {}", said.lines().last().unwrap_or("")));
            }
            let differs = differences(&want, &self.tree());
            if !differs.is_empty() {
                say(format!("{differs:?}"));
            }
        });
    }

    /// The boxes' volume, by its first bytes as a resize makes it longer, skein's own share, and
    /// whether the settings are there.
    fn data_kept(&self) -> (Option<String>, Option<String>, bool) {
        use std::io::Read;
        let volume = fs::File::open(self.volume()).ok().map(|f| {
            let mut text = String::new();
            f.take(16).read_to_string(&mut text).unwrap();
            text
        });
        (
            volume,
            fs::read_to_string(self.top.join("home/.skein/kept")).ok(),
            self.top.join("home/.config/skein-fleet/settings").exists(),
        )
    }

    /// The release a link in the install names, and that it is there.
    fn names(&self, link: &str) -> Option<String> {
        let to = fs::canonicalize(self.data().join(link)).ok()?;
        Some(fs::read_to_string(to.join("VERSION")).unwrap())
    }
}

/// Make `to` a copy of `from`.
fn put(from: &Path, to: &Path) {
    let _ = fs::remove_dir_all(to);
    let copied = Command::new("cp").arg("-a").args([from, to]).status();
    assert!(copied.unwrap().success());
}

fn differences(want: &Tree, got: &Tree) -> Vec<String> {
    let short = |v: &str| v.chars().take(60).collect::<String>();
    let gone = want.iter().filter(|(k, _)| !got.contains_key(*k));
    let gone = gone.map(|(k, _)| format!("no {k}"));
    let other = got.iter().filter_map(|(k, v)| match want.get(k) {
        None => Some(format!("left {k}")),
        Some(w) if w != v => Some(format!("{k} {:?}, not {:?}", short(v), short(w))),
        _ => None,
    });
    gone.chain(other).collect()
}

fn without_empty(tree: &Tree) -> Tree {
    let holds = |dir: &str| {
        let below = format!("{dir}/");
        tree.iter()
            .any(|(k, v)| !v.is_empty() && k.starts_with(&below))
    };
    let kept = tree.iter().filter(|(k, v)| !v.is_empty() || holds(k));
    kept.map(|(k, v)| (k.clone(), v.clone())).collect()
}

const INSTALL: [&str; 3] = ["install", "--release-url", "http://127.0.0.1:8765"];
const UPDATE: [&str; 3] = ["update", "--release-url", "http://127.0.0.1:8765"];

fn nothing_wrong(wrong: &[String]) {
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// **An install cut short at any step is finished by the next**, and what it made outside its own
/// directories is known, so that an uninstall takes all of it away.
///
/// What would make it fail: a thing made on the host before it is written down, which the next
/// install takes for the person's own.
#[test]
fn an_install_cut_short_is_finished_by_the_next() {
    let mut wrong = vec![];
    for os in ["Linux", "Darwin"] {
        let r = Rig::bare(&format!("cutinstall{os}"), os);
        r.serve("1");
        r.walk(&INSTALL, &INSTALL, &mut wrong);
    }
    nothing_wrong(&wrong);
}

/// **An update cut short at any step is finished by the next** (SKEIN-2141, SKEIN-2144): the VM runs
/// the new release by its service, and a rollback goes to the one before. So it is where the update
/// puts a damaged release back.
///
/// What would make it fail: "already on" said over a VM that is stopped; the damaged release moved
/// away before the other is in its place, which takes the command with it.
#[test]
fn an_update_cut_short_is_finished_by_the_next() {
    let mut wrong = vec![];
    for os in ["Linux", "Darwin"] {
        let new = Rig::with_two(&format!("cutupdate{os}"), os);
        new.serve("3");
        new.walk(&UPDATE, &UPDATE, &mut wrong);

        let damaged = Rig::with_two(&format!("cutdamaged{os}"), os);
        fs::write(damaged.data().join("current/last"), "something else").unwrap();
        damaged.walk(&UPDATE, &UPDATE, &mut wrong);
    }
    nothing_wrong(&wrong);
}

/// **After an update that was cut short, a rollback goes only to a release that ran** (SKEIN-2144):
/// one asked for at once goes to the release the update began from, and the update to a release that
/// came out meanwhile leaves that one to go back to.
///
/// What would make it fail: a rollback or an update that starts from what the links name then:
/// `previous` is the release of before the last update, or the one the VM is on, and `current` the
/// one that never ran.
#[test]
fn after_an_update_cut_short_a_rollback_goes_to_a_release_that_ran() {
    let mut wrong = vec![];
    for (os, newer) in [
        ("Linux", false),
        ("Linux", true),
        ("Darwin", false),
        ("Darwin", true),
    ] {
        let r = Rig::with_two(&format!("cutran{newer}{os}"), os);
        r.serve("3");
        r.cut_at_each_step(&UPDATE, |step| {
            let runs = || r.top.join("active").exists();
            let started = r.names("current").as_deref() == Some("3") && runs();
            let begun = r.data().join("updating").exists() || !runs();
            let args = if newer {
                r.serve("4");
                &UPDATE[..]
            } else {
                &["rollback"]
            };
            let out = r.typed(args).unwrap().output().unwrap();
            let (now, before) = (r.names("current"), r.names("previous"));
            let ran = |v: &str| v == "1" || v == "2" || v == "3" && started;
            let right = match (now.as_deref(), before.as_deref()) {
                (Some("4"), Some(to)) => newer && ran(to) && to != "1",
                (Some("2"), Some(to)) => !newer && ran(to) && to != "2",
                (Some("1"), Some(to)) => !newer && !begun && to == "2",
                _ => false,
            };
            if !(right && out.status.success() && runs()) {
                let said = String::from_utf8_lossy(&out.stderr);
                wrong.push(format!(
                    "{args:?} after an update cut {step}: on {now:?}, before it {before:?}: {}",
                    said.lines().last().unwrap_or("")
                ));
            }
        });
    }
    nothing_wrong(&wrong);
}

/// **A rollback cut short at any step is finished by the next**, and an update after it leaves the
/// newest release running, though that is the one the rollback was to leave.
///
/// What would make it fail: both links on one release, so that the next goes nowhere; the next
/// going forward again, as the links had changed places; "already on" said over a VM that is stopped.
#[test]
fn a_rollback_cut_short_is_finished_by_the_next() {
    let mut wrong = vec![];
    for os in ["Linux", "Darwin"] {
        let r = Rig::with_two(&format!("cutrollback{os}"), os);
        r.walk(&["rollback"], &["rollback"], &mut wrong);
        let r = Rig::with_two(&format!("cutforward{os}"), os);
        r.walk(&["rollback"], &UPDATE, &mut wrong);
    }
    nothing_wrong(&wrong);
}

/// **A resize cut short at any step is finished by the next**, and shortens no volume.
///
/// What would make it fail: the size written down and then taken for done before the disks have it.
#[test]
fn a_resize_cut_short_is_finished_by_the_next() {
    let mut wrong = vec![];
    let resize = ["resize", "--cpus", "3", "--memory", "5000", "--disk", "65"];
    for os in ["Linux", "Darwin"] {
        let r = Rig::with_two(&format!("cutresize{os}"), os);
        r.walk(&resize, &resize, &mut wrong);
    }
    nothing_wrong(&wrong);
}

const GIB: u64 = 1 << 30;

/// **A resize shortens no volume, whatever the settings say** (SKEIN-2162): one that is longer than
/// the settings have it stays as it is while the rest changes, and a size below it is refused by the
/// file, with nothing stopped or written down.
///
/// What would make it fail: the size asked for held to the setting; every file given the new length.
#[test]
fn a_resize_never_makes_a_volume_shorter() {
    for os in ["Linux", "Darwin"] {
        let r = Rig::with_two(&format!("shorter{os}"), os);
        let volumes = r.data().join("state/volumes");
        let len = |f: &str| fs::metadata(volumes.join(f)).unwrap().len();
        let sized = |f: &str, len: u64| fs::File::create(volumes.join(f)).unwrap().set_len(len);
        sized("boxes.img", 100 * GIB).unwrap();
        sized("apt.img", GIB).unwrap();
        r.done(&["resize", "--cpus", "4"]);
        assert_eq!(len("boxes.img"), 100 * GIB);
        assert_eq!(len("apt.img"), 64 * GIB);
        assert!(r.settings().contains("CPUS:=4"), "{}", r.settings());

        let said = r.refused(&["resize", "--disk", "99"]);
        assert!(said.contains("boxes.img is 100 GiB"), "{said}");
        assert_eq!(len("boxes.img"), 100 * GIB);

        r.done(&["resize", "--disk", "101"]);
        assert_eq!(len("boxes.img"), 101 * GIB);
        assert_eq!(len("apt.img"), 101 * GIB);
    }
}

/// **A size the VM cannot have is refused before anything is stopped, and is not written down**
/// (SKEIN-2162), by a resize and by an install.
///
/// What would make it fail: the values handed on for `skein-krun up` to refuse at each start.
#[test]
fn a_size_the_vm_cannot_have_is_refused_and_changes_nothing() {
    let r = Rig::with_two("sizes", "Linux");
    let mut bad = vec![
        ("--memory", "8G"),
        ("--memory", "128"),
        ("--memory", "08192"),
        ("--memory", "99999999999999999999"),
        ("--memory", ""),
        ("--cpus", "0"),
        ("--cpus", "-2"),
        ("--cpus", "255"),
        ("--disk", "100G"),
        ("--disk", "0"),
    ];
    // More than this file system takes in one file, where it has such a limit.
    let long = fs::File::create(r.top.join("long")).unwrap();
    if long.set_len(99_999_999 * GIB).is_err() {
        bad.push(("--disk", "99999999"));
    }
    for (what, value) in bad {
        let said = r.refused(&["resize", what, value]);
        assert!(
            said.contains("othing was changed"),
            "{what} {value}: {said}"
        );
    }

    let new = Rig::bare("newsizes", "Linux");
    new.serve("1");
    let mut c = new.typed(&INSTALL).unwrap();
    let out = c.env("SKEIN_FLEET_MEMORY_MIB", "8G").output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("'8G' is not one it can have"), "{said}");
    assert!(!said.contains("curl"), "{said}");
    assert!(!new.top.join("home/.config/skein-fleet").exists());
}

impl Rig {
    fn settings(&self) -> String {
        fs::read_to_string(self.top.join("home/.config/skein-fleet/settings")).unwrap()
    }

    /// Run `args`, which must end in a refusal that leaves the VM running and the settings as they were.
    fn refused(&self, args: &[&str]) -> String {
        let had = self.settings();
        let out = self.typed(args).unwrap().output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {said}");
        assert!(!said.contains(" stop "), "{args:?}: {said}");
        assert!(self.top.join("active").exists(), "{args:?}: {said}");
        assert_eq!(self.settings(), had, "{args:?}: {said}");
        said
    }
}

/// **An install over a running fleet puts the new release in use** (SKEIN-2162): the VM stops and
/// starts again on it, and cut short at any step the next finishes it. One of the release that runs
/// leaves the VM alone.
///
/// What would make it fail: a start asked of a service that runs; the links changed under it.
#[test]
fn an_install_over_a_running_fleet_starts_the_new_release() {
    let mut wrong = vec![];
    for os in ["Linux", "Darwin"] {
        let r = Rig::with_two(&format!("over{os}"), os);
        let ran = r.top.join("ran");
        let data = r.data();
        r.script(
            "vm",
            &format!("cat {}/current/VERSION > {}", data.display(), ran.display()),
        );
        r.serve("3");
        r.walk(&INSTALL, &INSTALL, &mut wrong);
        assert_eq!(fs::read_to_string(&ran).unwrap(), "3", "{os}");
        assert_eq!(r.names("previous").as_deref(), Some("2"), "{os}");

        fs::remove_file(&ran).unwrap();
        r.done(&INSTALL);
        assert!(!ran.exists(), "{os}: the VM was started again for nothing");
    }
    nothing_wrong(&wrong);
}

/// **The wait for the cockpit asks the VM and not the person's proxy** (SKEIN-2162), whose error page
/// is an HTTP answer too. The proxy here is a real one that refuses everything, asked by the real curl.
///
/// What would make it fail: `cockpit_answers` going by `http_proxy`.
#[test]
fn a_proxys_answer_is_not_taken_for_the_cockpits() {
    use std::io::{Read, Write};
    let r = Rig::new("proxy");
    fs::write(r.top.join("active"), "").unwrap();
    fs::remove_file(r.top.join("bin/curl")).unwrap();
    r.script("bin/sleep", "exec /bin/sleep 0.1");
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", proxy.local_addr().unwrap());
    // A port that is closed again, for the cockpit's: a computer may have a real one on its own.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let script = r.data().join("current/skein-fleet");
    let text = fs::read_to_string(&script).unwrap();
    assert!(text.contains("\nport=7878\n"));
    fs::write(
        &script,
        text.replace("\nport=7878\n", &format!("\nport={port}\n")),
    )
    .unwrap();
    std::thread::spawn(move || {
        for c in proxy.incoming() {
            let mut c = c.unwrap();
            let _ = c.read(&mut [0; 4096]);
            let _ = c.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let mut c = r.asks(&script, &["wait", "--timeout", "2"]);
    c.env_remove("no_proxy").env_remove("NO_PROXY");
    let out = c.env("http_proxy", at).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("has not happened in 2 s"), "{said}");
}

/// **An uninstall cut short at any step is finished by the next**: the command is there until all but
/// empty directories has gone, and the fleet's data until its deletion was asked for.
///
/// What would make it fail: the command or the list of what the install made taken away before what
/// they are needed for.
#[test]
fn an_uninstall_cut_short_is_finished_by_the_next() {
    let mut wrong = vec![];
    for os in ["Linux", "Darwin"] {
        for args in [&["uninstall"][..], &["uninstall", "--delete-data"]] {
            let r = Rig::with_two(&format!("cutuninstall{}{os}", args.len()), os);
            r.walk(args, args, &mut wrong);
        }
    }
    nothing_wrong(&wrong);
}

/// **A start or a stop cut short at any step is finished by the next.**
///
/// What would make it fail: a stop that leaves the VM half stopped where the next takes it for done.
#[test]
fn a_start_and_a_stop_cut_short_are_finished_by_the_next() {
    let mut wrong = vec![];
    for os in ["Linux", "Darwin"] {
        let r = Rig::with_two(&format!("cutstop{os}"), os);
        r.walk(&["stop"], &["stop"], &mut wrong);
        r.walk(&["start"], &["start"], &mut wrong);
        r.walk(&["stop"], &["start"], &mut wrong);
        r.walk(&["start"], &["stop"], &mut wrong);
    }
    nothing_wrong(&wrong);
}

/// **A release is not started in another release's jail** (SKEIN-2154). The service starts by itself
/// when the computer does, so also between two steps of an update or a rollback.
///
/// What would make it fail: a start that does not look at the jail; one refused where the two are the
/// same; a refusal without the command that mends it.
#[test]
fn a_restart_after_a_cut_never_starts_a_release_in_anothers_jail() {
    let mut wrong = vec![];
    let r = Rig::with_two("cutjail", "Linux");
    r.serve("3");
    for args in [&UPDATE[..], &["rollback"], &INSTALL] {
        r.cut_at_each_step(args, |step| {
            let read = |at: PathBuf| fs::read_to_string(at).unwrap();
            let now = r.data().join("current");
            let same = ["skein-vmmjail", "skein-passt"].iter().all(|f| {
                read(r.top.join("apparmor.d").join(f)) == read(now.join("apparmor").join(f))
            }) && read(r.top.join("libexec/skein-vmmjail"))
                == read(now.join("skein-vmmjail"));
            for start in [&["run", "--service"][..], &["start"]] {
                let out = r.typed(start).unwrap().output().unwrap();
                let said = String::from_utf8_lossy(&out.stderr);
                let told = ["update", "rollback"]
                    .iter()
                    .all(|c| said.contains(&format!("skein-fleet {c} ")));
                if out.status.success() != same || !same && !told {
                    wrong.push(format!(
                        "{start:?} after {args:?} cut {step}: {same} {said}"
                    ));
                }
            }
        });
    }
    nothing_wrong(&wrong);
}

// ## A move, cut short at every step

const BOXES: &str = "the boxes\ntheir work\n";

impl Rig {
    /// An sbx fleet that owns the volume and runs, and the VM installed beside it. The sandbox's
    /// skein and the VM's hold to what the real ones do (src/fence.rs, src/volume/send.rs and
    /// receive.rs, image/mkosi.extra/usr/lib/skein/skein-cockpit): the volume names its owner; a
    /// backup is made by the owner alone, never over a file, and names itself on the volume once it
    /// is whole; a fleet takes the volume only by the backup named there; and what is half in place
    /// is known by its receipt. Each can be cut off half way through what it writes.
    fn beside_sbx(name: &str, os: &str) -> Rig {
        let r = Rig::bare(name, os);
        let t = r.top.display();
        let share = r.top.join("home/.skein");
        fs::create_dir_all(&share).unwrap();
        fs::write(share.join("owner"), "sbx\n").unwrap();
        fs::write(r.top.join("sandbox-boxes"), BOXES).unwrap();
        r.sandbox("running");
        // The VM ends with what it was doing.
        r.script(
            "bin/half-way",
            &format!(
                "[ -n \"${{CUT:-}}\" ] || exit 0\n\
                 echo \"half way through $*\" >> \"$CUT.n\"\n\
                 [ \"$(wc -l < \"$CUT.n\")\" != \"$(cat \"$CUT.at\")\" ] || {{ rm -f {t}/active; kill -9 0; }}"
            ),
        );
        fs::write(
            r.top.join("skein-is"),
            format!(
                r#"cd {t}/home/.skein
owner() {{ cat owner; }}
fail() {{ echo "$1"; exit 1; }}
named() {{ sed -n 's/.*"backup":"\([^"]*\)".*/\1/p' moving-out.json 2>/dev/null; }}
# send WHO BOXES FILE
send() {{
    [ ! -e "$3" ] || fail "$3 already exists, and a backup never overwrites a file"
    [ "$(owner)" = "$1" ] || fail "the volume belongs to $(owner)"
    grep -q "\"$1\"" moving-out.json 2>/dev/null || echo "{{\"fleet_id\":\"$1\",\"backup\":null}}" > moving-out.json
    echo x >> {t}/sends
    id="backup $(wc -l < {t}/sends)"
    {{ echo "{{\"created\":\"$id\"}}"; head -n 1 "$2"; }} > "$3"
    half-way "the backup"
    {{ tail -n +2 "$2"; echo end; }} >> "$3"
    echo "{{\"fleet_id\":\"$1\",\"backup\":\"$id\"}}" > moving-out.json
}}
# receive WHO BOXES FILE
receive() {{
    [ "$(tail -n 1 "$3")" = end ] || fail "$3 is incomplete"
    id=$(sed -n '1s/.*"created":"\([^"]*\)".*/\1/p' "$3")
    [ "$id" = "$(named)" ] || fail "$3 was not written from this volume"
    if [ "$(cat {t}/receipt-$1 2>/dev/null)" != "$id" ]; then
        [ "$(owner)" != "$1" ] || fail "this fleet owns the volume"
        if [ -e "$2" ]; then mkdir -p {t}/aside; mv "$2" {t}/aside/$1; fi
        echo "$id" > {t}/receipt-$1
    fi
    [ "$(owner)" != "$1" ] || return 0
    sed -n 2p "$3" > "$2"
    half-way "the restore"
    sed '1d;$d' "$3" > "$2"
}}
"#
            ),
        )
        .unwrap();
        r.script(
            "bin/skein",
            &format!(
                ". {t}/skein-is\n\
                 case \"$1 $2\" in\n\
                 'fleet-owner check') [ \"$(owner)\" = sbx ] || exit 3 ;;\n\
                 'migrate send') send sbx {t}/sandbox-boxes \"$3\" ;;\n\
                 'migrate receive') receive sbx {t}/sandbox-boxes \"$3\"; echo 'then: skein fleet-owner claim vm' ;;\n\
                 'fleet-owner claim') [ \"$(cat {t}/receipt-sbx)\" = \"$(named)\" ] && echo sbx > owner ;;\n\
                 esac"
            ),
        );
        r.script(
            "vm",
            &format!(
                ". {t}/skein-is\n\
                 mkdir -p {t}/vm-tmp; m=.skein-move; boxes={}\n\
                 if [ -f $m/back.request ] && [ ! -f $m/back.status ]; then\n\
                 rm -f {t}/vm-tmp/out; rc=0\n\
                 (send vm $boxes {t}/vm-tmp/out) > $m/back.result || rc=1\n\
                 [ $rc != 0 ] || mv {t}/vm-tmp/out $m/back.bundle\n\
                 half-way \"the VM's answer\"\n\
                 echo $rc > $m/back.status\n\
                 fi\n\
                 if [ -f $m/move.bundle ] && [ ! -f $m/status ]; then\n\
                 mkdir -p ${{boxes%/*}}; rc=0\n\
                 (receive vm $boxes $m/move.bundle) > $m/result || rc=1\n\
                 if [ $rc = 0 ]; then echo vm > owner; half-way \"the VM's answer\"; fi\n\
                 echo $rc > $m/status\n\
                 fi",
                r.volume().display()
            ),
        );
        r.serve("1");
        let out = r.typed(&INSTALL).unwrap().output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains("skein-fleet migrate --sandbox"), "{said}");
        assert!(!r.top.join("active").exists());
        r
    }

    /// The fleet that owns the volume, and its boxes.
    fn owned(&self) -> (String, String) {
        let owner = fs::read_to_string(self.top.join("home/.skein/owner")).unwrap();
        let at = match owner.trim() {
            "vm" => self.volume(),
            _ => self.top.join("sandbox-boxes"),
        };
        let boxes = fs::read_to_string(at).unwrap_or_default();
        (owner.trim().into(), boxes)
    }

    /// Cut the move `args` short at each step and run it again. The fleet that owns the volume has
    /// every box whole all the while, the two never run at once, and it ends as if it had not been
    /// cut, once the person has run what it tells them to.
    fn walk_a_move(&self, args: &[&str], wrong: &mut Vec<String>) {
        put(&self.top, &self.saved());
        let (_, had) = self.owned();
        self.done(args);
        let want = self.tree();
        put(&self.saved(), &self.top);
        self.cut_at_each_step(args, |step| {
            let mut say = |what: String| wrong.push(format!("{args:?} cut {step}: {what}"));
            let (owner, boxes) = self.owned();
            if boxes != had {
                say(format!("{owner} owns the volume with {boxes:?}"));
            }
            let out = self.typed(args).unwrap().output().unwrap();
            let said = String::from_utf8_lossy(&out.stderr);
            if !out.status.success() {
                match said.lines().find(|l| l.starts_with("    sbx stop ")) {
                    Some(line) if said.contains("nothing to move back") => {
                        let ran = self.asks(Path::new("-c"), &[line]).status().unwrap();
                        assert!(ran.success(), "{line}");
                    }
                    _ => say(format!("again: {}", said.lines().last().unwrap_or(""))),
                }
            }
            let differs = differences(&want, &self.tree());
            if !differs.is_empty() {
                say(format!("{differs:?}"));
            }
            if self.top.join("both").exists() {
                say("both ran at once".into());
            }
        });
    }

    /// Cut the move `args` short at each step, call it off as skein says to where a box is started
    /// (`fence::ensure_may_start`), work on, and move again: that work is what arrives.
    fn walk_a_move_called_off(&self, args: &[&str], wrong: &mut Vec<String>) {
        let (from, _) = self.owned();
        self.cut_at_each_step(args, |step| {
            let (owner, mut boxes) = self.owned();
            if owner != from {
                return;
            }
            let _ = fs::remove_file(self.top.join("home/.skein/moving-out.json"));
            boxes.push_str("later work\n");
            let at = match owner.as_str() {
                "vm" => self.volume(),
                _ => self.top.join("sandbox-boxes"),
            };
            fs::write(at, &boxes).unwrap();
            let out = self.typed(args).unwrap().output().unwrap();
            let (owner, arrived) = self.owned();
            if !out.status.success() || owner == from || arrived != boxes {
                let said = String::from_utf8_lossy(&out.stderr);
                wrong.push(format!(
                    "{args:?} cut {step}, called off: {owner} owns {arrived:?}: {}",
                    said.lines().last().unwrap_or("")
                ));
            }
        });
    }
}

/// **A move cut short at any step is finished by the next, either way, and no box's work is lost**
/// (SKEIN-2154): the fleet it comes from is whole and can be gone back to until the other has the
/// volume, and what is half copied is never taken for whole.
///
/// What would make it fail: a backup left in the sandbox, which the next move cannot write over; the
/// backup left in the share once it is received; the move back's request deleted before the sandbox
/// is up, with no word of how to start it.
#[test]
fn a_move_cut_short_is_finished_by_the_next() {
    let mut wrong = vec![];
    for os in ["Linux", "Darwin"] {
        let r = Rig::beside_sbx(&format!("cutmove{os}"), os);
        r.walk_a_move(&["migrate"], &mut wrong);
        fs::write(r.volume(), format!("{BOXES}work in the VM\n")).unwrap();
        r.walk_a_move(&["migrate", "--back"], &mut wrong);
    }
    nothing_wrong(&wrong);
}

/// **A move that was cut short and called off takes the work done since when it is made again.**
///
/// What would make it fail: going on with the backup from before that work, which the fleet it is
/// for then refuses.
#[test]
fn a_move_cut_short_and_called_off_takes_the_later_work() {
    let mut wrong = vec![];
    let r = Rig::beside_sbx("cutoff", "Linux");
    r.walk_a_move_called_off(&["migrate"], &mut wrong);
    r.walk_a_move_called_off(&["migrate", "--back"], &mut wrong);
    nothing_wrong(&wrong);
}

/// **An update or a rollback of a VM that is stopped is done in full where something else has the
/// cockpit's port** (SKEIN-2103): it says so, and then that the VM was not started, and why.
///
/// What would make it fail: the start asked for before the old releases are taken away and the
/// update is said, as it ends the command.
#[test]
fn an_update_beside_another_cockpit_is_done_before_the_start_is_refused() {
    let r = Rig::installed("taken", "1");
    r.serve("2");
    let update = ["update", "--release-url", "http://127.0.0.1:8765"];
    let (out, said) = r.run(&update);
    assert!(out.status.success(), "{said}");
    let (_, said) = r.run(&["stop"]);
    assert!(!r.top.join("active").exists(), "{said}");
    r.sandbox("running");

    r.serve("3");
    let refused = "skein-fleet: the VM was not started: the sbx sandbox skein-fleet has";
    for (args, done, now) in [
        (&update[..], "updated from 2 to 3", "3"),
        (&["rollback"], "rolled back from 3 to 2", "2"),
    ] {
        let (out, said) = r.run(args);
        assert_eq!(out.status.code(), Some(1), "{said}");
        let told = said.find(done).unwrap_or_else(|| panic!("{said}"));
        assert!(said[told..].contains(refused), "{said}");
        assert_eq!(r.releases(), ["2", "3"], "{said}");
        assert!(r.unit().contains(&format!("release {now}, written by")));
        assert!(!r.top.join("active").exists(), "{said}");
    }
}

/// **An install ends with a cockpit that answers and a link that signs in, and says the VM's size
/// and what changes it.** A token's file that is a link, or holds something else, is not shown.
///
/// What would make it fail: ending before the cockpit answers; the bare address; the size unsaid.
#[test]
fn an_install_ends_with_a_link_that_signs_in() {
    let r = Rig::installed("link", "1");
    let t = r.top.display();
    let first = r.top.join("first");
    // The shape of the cockpit's: 64 hex digits.
    let token: String = ('0'..='9').chain('a'..='f').cycle().take(64).collect();
    let private = r.top.join("home/.skein/private");
    fs::create_dir_all(&private).unwrap();
    fs::write(private.join("api-token"), &token).unwrap();
    // Nothing answers until it has been asked twice.
    fs::remove_file(r.top.join("http")).unwrap();
    let curl = fs::read_to_string(r.top.join("bin/curl")).unwrap();
    r.script(
        "bin/curl",
        &curl.replace(
            "cat ",
            &format!("echo asked >> {t}/asked; [ $(wc -l < {t}/asked) -lt 3 ] || echo 401 > {t}/http; cat "),
        ),
    );
    // At a terminal, which is where the link is given: a log would keep the token.
    r.script(
        "bin/at-a-terminal",
        "exec python3 -c 'import os, pty, sys\n\
         sys.exit(os.waitstatus_to_exitcode(pty.spawn(sys.argv[1:])))' sh \"$@\"",
    );
    let terminal = r.top.join("bin/at-a-terminal");
    let first = first.to_str().unwrap();
    let install = [first, "install", "--release-url", "http://127.0.0.1:8765"];
    let (out, _) = r.command(&terminal, &install, &[]);
    let said = String::from_utf8_lossy(&out.stdout).replace('\r', "");
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains(&format!("http://127.0.0.1:7878/?t={token}\n")),
        "{said}"
    );
    assert!(r.top.join("http").exists(), "it did not wait: {said}");
    assert!(said.contains("2 CPUs and 4096 MiB of memory"), "{said}");
    assert!(
        said.contains("skein-fleet resize --cpus N --memory MIB --disk GIB"),
        "{said}"
    );
    let (out, said) = r.sh(Path::new(first), &["wait"]);
    assert!(out.status.success(), "{said}");
    assert!(!said.contains(&token), "{said}");

    fs::remove_file(private.join("api-token")).unwrap();
    symlink(r.own(), private.join("api-token")).unwrap();
    fs::write(r.own(), &token).unwrap();
    let (out, _) = r.command(&terminal, &[first, "wait"], &[]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(!said.contains(&token), "{said}");
    assert!(said.contains("private/api-token"), "{said}");
}

/// **The fleet goes on after a logout and has time to power off**: the install has the person's
/// manager linger and lengthens its stop, both undone by the uninstall, and where it cannot make it
/// linger it says so and gives the command.
///
/// What would make it fail: lingering left to the person without a word; lingering that was on
/// before the install turned off by the uninstall.
#[test]
fn an_install_keeps_the_fleet_running_after_a_logout() {
    let me = String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap();
    let me = me.trim();
    let on = format!("loginctl enable-linger {me}\n");
    let off = format!("loginctl disable-linger {me}\n");

    let r = Rig::installed("linger", "1");
    assert!(r.as_root().contains(&on), "{}", r.as_root());
    assert!(
        r.as_root().contains("service.d/zz-skein-fleet.conf\n"),
        "{}",
        r.as_root()
    );
    let (out, said) = r.run(&["uninstall"]);
    assert!(out.status.success(), "{said}");
    assert!(r.as_root().contains(&off), "{}", r.as_root());

    // On already: not the install's to turn on, nor the uninstall's to turn off.
    let r = Rig::installed("lingers", "1");
    fs::remove_file(r.top.join("root")).unwrap();
    fs::write(r.data().join("installed"), "").unwrap();
    fs::write(r.top.join("linger").join(me), "").unwrap();
    let install = ["install", "--release-url", "http://127.0.0.1:8765"];
    let (out, said) = r.sh(&r.top.join("first"), &install);
    assert!(out.status.success(), "{said}");
    let (out, said) = r.run(&["uninstall"]);
    assert!(out.status.success(), "{said}");
    assert!(!r.as_root().contains("-linger "), "{}", r.as_root());

    // Refused: the install goes on, and says what is so and what to run.
    let r = Rig::installed("nolinger", "1");
    r.script("bin/sudo", "[ \"$1\" != loginctl ]");
    let (out, said) = r.sh(&r.top.join("first"), &install);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("will stop when you log out"), "{said}");
    assert!(
        said.contains(&format!("sudo loginctl enable-linger {me}")),
        "{said}"
    );
}

/// **On macOS a failure an earlier start wrote is not read as this start's.** launchd adds to one
/// log, so `run` marks each start in it; its paths come from `uname`, which is a stand-in here.
///
/// What would make it fail: the whole log read for the verdict; no mark from `run`.
#[test]
fn an_earlier_starts_failure_is_not_this_ones() {
    let r = Rig::new("maclog");
    r.script(
        "bin/uname",
        "case $1 in -m) echo arm64 ;; *) echo Darwin ;; esac",
    );
    r.script("bin/launchctl", "");
    r.script("krun", "echo ok state=booting");
    let log = r.top.join("home/Library/Logs/skein-fleet.log");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let start = |console: &str| {
        let (_, said) = r.run(&["run"]);
        let before = fs::read_to_string(&log).unwrap_or_default();
        fs::write(&log, format!("{before}{said}{console}\n")).unwrap();
    };
    start("skein-cockpit: the first install stopped: a full disk");
    let (_, said) = r.run(&["status"]);
    assert!(
        said.contains("the first install stopped: a full disk"),
        "{said}"
    );
    start("booting");
    let (_, said) = r.run(&["status"]);
    assert!(!said.contains("a full disk"), "{said}");
    // The whole of it is still there to read.
    let (out, _) = r.run(&["log"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("a full disk"));
}

/// **On macOS the log is kept to a size while the VM runs**, by its oldest lines, with the start it
/// is of still marked and a short log as it was (SKEIN-2103). The VM here writes 17 MiB as launchd
/// has it do, and waits for the log to be cut.
///
/// What would make it fail: nothing cutting it, or only at a start; the newest lines taken; the mark
/// lost, or the file replaced, so that what the VM writes next is not in it.
#[test]
fn a_macs_log_is_kept_to_a_size_while_the_vm_runs() {
    let r = Rig::new("maclogsize");
    r.script(
        "bin/uname",
        "case $1 in -m) echo arm64 ;; *) echo Darwin ;; esac",
    );
    r.script("bin/sleep", "exec /bin/sleep 0.1");
    let log = r.top.join("home/Library/Logs/skein-fleet.log");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    r.script(
        "krun",
        &format!(
            "[ \"$1\" = up ] || exit 0\n\
             /bin/sleep 1; wc -c < {log} > {t}/short\n\
             echo oldest; yes 'a line of the console' | head -c 17825792; echo; echo newest\n\
             for i in $(seq 100); do [ $(wc -c < {log}) -gt 16777216 ] || break; /bin/sleep 0.1; done\n\
             /bin/sleep 0.5; echo after",
            log = log.display(),
            t = r.top.display()
        ),
    );
    let to = fs::File::options()
        .create(true)
        .append(true)
        .open(&log)
        .unwrap();
    let ran = Command::new("sh")
        .arg(r.data().join("current/skein-fleet"))
        .arg("run")
        .env("HOME", r.top.join("home"))
        .env(
            "PATH",
            format!(
                "{}:{}",
                r.top.join("bin").display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .stdout(to.try_clone().unwrap())
        .stderr(to)
        .status()
        .unwrap();
    assert!(ran.success());
    let short = fs::read_to_string(r.top.join("short")).unwrap();
    assert_ne!(short.trim(), "0", "a short log was cut");
    let kept = fs::read_to_string(&log).unwrap();
    assert!(
        kept.len() < 9 << 20 && kept.len() > 7 << 20,
        "{} bytes",
        kept.len()
    );
    assert!(
        kept.starts_with("skein-fleet: the VM's service starts, "),
        "{:?}",
        &kept[..200]
    );
    assert!(!kept.contains("oldest"));
    assert!(kept.ends_with("newest\nafter\n"));
}

/// **An install that this computer cannot run says so before the long download**: with no /dev/kvm,
/// with one this account cannot open, and with no passt where the install does not bring it.
///
/// What would make it fail: the kvm group given as the answer where there is no /dev/kvm to open;
/// passt looked for only once the release is here.
#[test]
fn an_install_says_what_is_missing_before_it_downloads() {
    let install = ["install", "--release-url", "http://127.0.0.1:8765"];
    let r = Rig::installed("missing", "1");
    let first = r.top.join("first");
    fs::remove_dir_all(r.data()).unwrap();

    let text = fs::read_to_string(&first).unwrap();
    fs::write(&first, text.replace("v passt ", "v no-such-passt ")).unwrap();
    let (out, said) = r.sh(&first, &install);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("passt is the VM's network"), "{said}");
    assert!(!r.data().exists(), "{said}");
    fs::write(&first, text).unwrap();

    fs::remove_file(r.top.join("kvm")).unwrap();
    let (out, said) = r.sh(&first, &install);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("turn virtualisation on"), "{said}");
    assert!(!said.contains("usermod"), "{said}");
    assert!(!r.data().exists(), "{said}");
}

/// **What a person is told to run is there to run**: `status` of a stopped VM says what starts it,
/// and an uninstall that keeps the data names a command that still works once `skein-fleet` has gone,
/// which takes the data away and not a `~/.skein` that was there before.
///
/// What would make it fail: the socket's own error as the last word; `skein-fleet uninstall
/// --delete-data` named by the command that has just removed itself; the directories the first
/// install made forgotten by the uninstall that kept the data.
#[test]
fn a_stopped_vm_and_an_uninstall_say_what_to_run_next() {
    let r = Rig::installed("next", "1");
    // As the real one, which has nothing to ask once the VM has gone.
    r.script(
        "krun",
        &format!("[ -f {}/active ] && echo ok state=ready", r.top.display()),
    );
    let (out, said) = r.run(&["status"]);
    assert!(out.status.success(), "{said}");
    assert!(!said.contains("not running"), "{said}");
    r.run(&["stop"]);
    let (out, said) = r.run(&["status"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("the VM is not running; skein-fleet start starts it"),
        "{said}"
    );

    // Installed where nothing of it was, so its directory is the install's to take away.
    let first = r.top.join("first");
    let install = ["install", "--release-url", "http://127.0.0.1:8765"];
    fs::remove_dir_all(r.data()).unwrap();
    let (out, said) = r.sh(&first, &install);
    assert!(out.status.success(), "{said}");
    fs::create_dir_all(r.data().join("state/volumes")).unwrap();
    let (out, said) = r.run(&["uninstall"]);
    assert!(out.status.success(), "{said}");
    assert!(r.data().join("state/volumes").exists(), "{said}");
    assert!(!r.top.join("home/.local/bin/skein-fleet").exists());
    let line = said
        .lines()
        .find_map(|l| l.strip_prefix("skein-fleet:     rm -rf "))
        .unwrap_or_else(|| panic!("no command: {said}"));
    let gone: Vec<&str> = line.split(' ').collect();
    let home = r.top.join("home");
    let want = [
        home.join(".local/share/skein-fleet"),
        home.join(".config/skein-fleet"),
    ];
    assert_eq!(gone, want.map(|p| p.display().to_string()), "{said}");

    // Installed again on that data, it is still all taken away when that is asked for.
    let (out, said) = r.sh(&first, &install);
    assert!(out.status.success(), "{said}");
    let (out, said) = r.run(&["uninstall", "--delete-data"]);
    assert!(out.status.success(), "{said}");
    assert!(!r.data().exists(), "{said}");
}

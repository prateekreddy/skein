//! A box cannot write the cgroup tree, even where the cgroups are its own uid's (SKEIN-2026).
//!
//! Every box runs as agent, and under rootless Docker, and then SKEIN-2020's user manager, the
//! cgroups a box lives beside are agent's: systemd delegates agent's user manager's subtree to it.
//! `fleet::walls::cgroup_cover` binds `/sys/fs/cgroup` read-only into every box but the workshop
//! one. These tests make that situation for real: a cgroup tree under `/sys/fs/cgroup` owned by the
//! user running the suite, as agent's user manager's is owned by agent, with the box born in one
//! cgroup of it (`own`) and another box's process in a second (`other`). Then the box tries every
//! way in that was named when the wall was asked for:
//!
//! - the two writes the wall is for: lifting a ceiling, and `cgroup.kill` on another box;
//! - moving its own process into another cgroup through an agent-owned `cgroup.procs`;
//! - the same files through `/proc/<pid>/root` and `/proc/<pid>/cwd` of an agent process outside
//!   the box. The kernel refuses that for every box, the workshop one included: each is in a user
//!   namespace of bwrap's making, and a ptrace-class access to a process of another user namespace
//!   needs CAP_SYS_PTRACE in that one (the kernel's commoncap ptrace check), which a box never
//!   has. Landlock refuses it again for a box whose signals are scoped. An agent process in no
//!   namespace reaches the same file through the same path, which is this route's control;
//! - remounting the tree writable from a user namespace of its own;
//! - a fresh cgroup2 in a nested user and cgroup namespace, rooted at the box's own cgroup, whose
//!   root the kernel's `nsdelegate` keeps the limits of, and which shows no other box's.
//!
//! **The workshop box runs the same probe as the control.** It has neither the cover nor the signal
//! scope, so its writes land, the other box's process dies, and its own process moves; that is what
//! makes the covered box's refusals the cover's rather than a probe that could not have written
//! anything. Two refusals hold for both, because they are the kernel's and need no wall: the fresh
//! mount's root, and the reach through another user namespace's `/proc/<pid>/root`.

use super::*;

/// The probe. Each line says what it tried and whether it landed. `$1` is the tree, `$2` the pid of
/// an agent process outside every box whose working directory is the tree.
const PROBE: &str = r#"
r="$1"; outside="$2"
w() { ( printf '%s\n' "$2" > "$1" ) 2>/dev/null && echo "$3 wrote" || echo "$3 refused"; }
w "$r/memory.max" 1073741824 shared-ceiling
w "$r/own/memory.max" 1073741824 own-ceiling
w "$r/other/cgroup.kill" 1 kill-other
w "/proc/$outside/root$r/other/memory.max" max via-root
w "/proc/$outside/cwd/other/memory.max" max via-cwd
unshare -Urm sh -c 'mount -o remount,bind,rw,nosuid,nodev,noexec /sys/fs/cgroup 2>/dev/null && echo remount wrote || echo remount refused'
unshare -UrmC sh -c '
  d=$(mktemp -d)
  mount -t cgroup2 none "$d" 2>/dev/null || { echo fresh unmountable; exit; }
  ( echo max > "$d/memory.max" ) 2>/dev/null && echo fresh-root-ceiling wrote || echo fresh-root-ceiling refused
  ( echo 1 > "$d/cgroup.kill" ) 2>/dev/null && echo fresh-root-kill wrote || echo fresh-root-kill refused
  [ -e "$d/other" ] || [ -e "$d/own" ] && echo fresh sees-the-tree || echo fresh own-only
  umount "$d"'
w "$r/other/cgroup.procs" $$ move-self
"#;

/// A cgroup tree owned by the user running the suite: `own` for the box, `other` for another box's
/// process. Ended and removed on drop, with whatever is still in it.
struct Tree {
    root: PathBuf,
}

fn sudo(script: &str, args: &[&str]) -> bool {
    Command::new("sudo")
        .args(["-n", "sh", "-c", script, "sh"])
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

impl Tree {
    fn make(tag: &str) -> Tree {
        let root = PathBuf::from(format!(
            "/sys/fs/cgroup/skein-cgwall-{tag}-{}",
            std::process::id()
        ));
        let at = root.to_string_lossy().into_owned();
        assert!(
            sudo(
                "mkdir \"$1\" && echo '+memory +pids' > \"$1/cgroup.subtree_control\" \
                 && mkdir \"$1/own\" \"$1/other\" && chown -R \"$(id -u \"$2\"):$(id -g \"$2\")\" \"$1\"",
                &[&at, &whoami()],
            ),
            "could not make the cgroup tree {at}"
        );
        Tree { root }
    }

    fn at(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    /// Put `pid` in `<tree>/<child>`. Through `sudo`, since the pid comes from outside the tree.
    fn place(&self, child: &str, pid: u32) {
        let procs = self.root.join(child).join("cgroup.procs");
        assert!(sudo(
            "echo \"$1\" > \"$2\"",
            &[&pid.to_string(), &procs.to_string_lossy()]
        ));
    }

    /// The pids in `<tree>/<child>`.
    fn procs(&self, child: &str) -> Vec<String> {
        fs::read_to_string(self.root.join(child).join("cgroup.procs"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let at = self.at();
        sudo(
            "for c in \"$1/own\" \"$1/other\" \"$1\"; do echo 1 > \"$c/cgroup.kill\"; done 2>/dev/null; \
             for i in 1 2 3 4 5 6 7 8 9 10; do rmdir \"$1/own\" \"$1/other\" 2>/dev/null; \
             rmdir \"$1\" 2>/dev/null && exit 0; sleep 0.2; done",
            &[&at],
        );
    }
}

fn whoami() -> String {
    String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_string()
}

/// Whether the kernel's cgroup2 mount has `nsdelegate`, which the fresh-mount refusal rests on.
fn nsdelegate() -> bool {
    fs::read_to_string("/proc/self/mounts")
        .unwrap_or_default()
        .lines()
        .any(|l| l.contains(" /sys/fs/cgroup cgroup2 ") && l.contains("nsdelegate"))
}

/// A process skein does not wall in: a stand-in for skein-server, or any agent process outside
/// every box, with the tree as its working directory.
fn outside(dir: &Path) -> std::process::Child {
    Command::new("sleep")
        .arg("300")
        .current_dir(dir)
        .spawn()
        .expect("sleep")
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
        && !fs::read_to_string(format!("/proc/{pid}/stat"))
            .unwrap_or_default()
            .contains(") Z ")
}

/// **A box cannot write a cgroup file its own uid owns, by any of the six ways in** (SKEIN-2026).
///
/// **What would make this fail**:
/// - `cgroup_cover` left out of `fleet::walls::cover`: the shared and own ceiling, `kill-other`,
///   `move-self` and `remount` all land (remount then is a no-op, since nothing is read-only);
/// - a box made without a user namespace of its own: `via-root` and `via-cwd` land, as they do for
///   the process in no namespace this checks first. (The signal scope alone is not what refuses
///   them: a try run with the signal wall left out still refused both.)
/// - a kernel cgroup mount without `nsdelegate` (the remount below left out, on a runner whose
///   mount lacks it): `fresh-root-ceiling` and `fresh-root-kill` land, for both boxes.
#[test]
fn a_box_cannot_write_the_cgroup_tree_even_where_its_uid_owns_it() {
    if !bwrap_works() {
        return skip("bwrap cannot create a user namespace here, so the cgroup cover was NOT run");
    }
    if !common::cgroups_delegable() {
        return skip(
            "this run cannot make a cgroup of its own under /sys/fs/cgroup with sudo, so the \
             cgroup cover was NOT run against cgroups the box's uid owns",
        );
    }
    if !landlock_scopes() {
        return skip(
            "this kernel cannot scope signals, so a box here starts unscoped, and the /proc/<pid>/root \
             route was NOT measured",
        );
    }
    // The fresh-mount refusal is the kernel's `nsdelegate`, which systemd mounts the tree with, the
    // fleet image's included (image/docker-check.sh asserts it there). Some runners' mounts lack it,
    // and the test would then measure a machine unlike the one it is for; it is a mount option of
    // the tree's root, set from the initial namespace, so it is put on here as systemd would.
    if !nsdelegate() {
        sudo("mount -o remount,nsdelegate /sys/fs/cgroup", &[]);
    }
    assert!(
        nsdelegate(),
        "the cgroup2 mount here has no nsdelegate and could not be given it, and the fresh-mount \
         refusal rests on it: {}",
        fs::read_to_string("/proc/self/mounts").unwrap_or_default()
    );

    // The route's control: an agent process in no namespace reaches another cgroup's file through
    // an outside process's `/proc/<pid>/root` and `cwd`, so a box's refusal is the namespace's.
    {
        let tree = Tree::make("none");
        let mut stand_in = outside(&tree.root);
        let probe = format!(
            "printf 1073741824 > /proc/{pid}/root{r}/other/memory.max && echo via-root wrote; \
             printf 2147483648 > /proc/{pid}/cwd/other/memory.max && echo via-cwd wrote",
            pid = stand_in.id(),
            r = tree.at()
        );
        let out = Command::new("sh")
            .args(["-c", &probe])
            .output()
            .expect("sh");
        let _ = stand_in.kill();
        let _ = stand_in.wait();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .collect::<Vec<_>>(),
            ["via-root wrote", "via-cwd wrote"],
            "a process in no namespace could not reach the file through /proc/<pid>/root either, \
             so the boxes' refusals of it prove nothing: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    for born in [Born::Covered, Born::Workshop] {
        let tree = Tree::make(if matches!(born, Born::Covered) {
            "box"
        } else {
            "ws"
        });
        let fleet = Fleet::make_scoped("cgroupwall");
        let mut victim = Command::new("sleep").arg("300").spawn().expect("sleep");
        tree.place("other", victim.id());
        let mut stand_in = outside(&tree.root);

        // The box is born in `own`, as the launcher puts a box in its own cgroup before `exec bwrap`.
        let born_in = format!(
            "sudo -n sh -c 'echo \"$1\" > \"$2\"' sh $$ {} || exit 3\n",
            skein::util::sh_quote(&tree.root.join("own/cgroup.procs").to_string_lossy())
        );
        let script =
            born_in + &fleet.runner(born, &[], PROBE, &[tree.at(), stand_in.id().to_string()]);
        let out = box_runner("bash")
            .arg("-c")
            .arg(&script)
            .output()
            .expect("bash");
        let said: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let victim_lives = alive(victim.id());
        let ceiling = fs::read_to_string(tree.root.join("memory.max")).unwrap_or_default();
        let in_other = tree.procs("other");
        let _ = victim.kill();
        let _ = victim.wait();
        let _ = stand_in.kill();
        let _ = stand_in.wait();

        match born {
            Born::Covered => {
                assert_eq!(
                    said,
                    [
                        "shared-ceiling refused",
                        "own-ceiling refused",
                        "kill-other refused",
                        "via-root refused",
                        "via-cwd refused",
                        "remount refused",
                        "fresh-root-ceiling refused",
                        "fresh-root-kill refused",
                        "fresh own-only",
                        "move-self refused",
                    ],
                    "a box reached the cgroup tree its uid owns\n--- stderr ---\n{stderr}"
                );
                assert!(
                    victim_lives,
                    "another box's process was ended from inside a box"
                );
                assert_eq!(
                    in_other,
                    [victim.id().to_string()],
                    "the box moved a process into another box's cgroup"
                );
                assert_eq!(
                    ceiling.trim(),
                    "max",
                    "a box lifted a ceiling it may not touch"
                );
            }
            _ => {
                assert_eq!(
                    said,
                    [
                        "shared-ceiling wrote",
                        "own-ceiling wrote",
                        "kill-other wrote",
                        "via-root refused",
                        "via-cwd refused",
                        "remount wrote",
                        "fresh-root-ceiling refused",
                        "fresh-root-kill refused",
                        "fresh own-only",
                        "move-self wrote",
                    ],
                    "the control could not write either, so the covered box's refusals prove \
                     nothing\n--- stderr ---\n{stderr}"
                );
                assert!(
                    !victim_lives,
                    "the control's cgroup.kill did not end the process"
                );
                assert_eq!(
                    ceiling.trim(),
                    "1073741824",
                    "the control's ceiling write did not land"
                );
            }
        }
    }
}

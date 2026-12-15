//! A crossing joins its box's cgroup before it runs anything (SKEIN-1902): `Place::enter`'s
//! `nsenter` enters the box's namespaces and not its cgroup, so whatever skein started in a box
//! from outside — a resume agent and its builds, the pane observer, a git hook — used to run beside
//! the box, outside its ceiling, unseen by the in-use scan and missed by a stop's `cgroup.kill`.
//!
//! Two tests, because only one of them can run where a box runs. The first is the write itself,
//! against a cgroup tree this test owns as plain files: it runs wherever `bwrap` does. The second
//! is the kernel's answer, on a real cgroup tree, which needs root to make — a sandbox that hosts a
//! fleet already has one and is skipped rather than written to, so it runs on CI.

use super::*;

/// The cgroup v2 path `/proc/<pid>/cgroup` gives for `pid`, or empty once it has ended.
fn cgroup_of(pid: u32) -> String {
    fs::read_to_string(format!("/proc/{pid}/cgroup"))
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Field 22 of `/proc/<pid>/stat`, the process's start time: with the pid, what identifies it.
fn started(pid: u32) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = &stat[stat.rfind(')')? + 2..];
    after.split(' ').nth(19).map(str::to_string)
}

/// Is the process that was `pid` when it started at `at` still running, after up to `secs`?
fn still_running_after(pid: u32, at: &str, secs: u64) -> bool {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        if started(pid).as_deref() != Some(at) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    started(pid).as_deref() == Some(at)
}

/// Start box `name` under the fixture at `root` and place it, returning the box's anchor and its
/// place. `pins` must already name the fixture.
fn start_and_place(
    root: &Path,
    name: &skein::util::Name,
    home: &Path,
) -> (u32, skein::place::Place) {
    let remote = write_remote(root);
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    skein::fleet::allow_uncovered(name, true).expect("this fixture's box is uncovered on purpose");
    install_launcher(FLEET).expect("install box-session.sh");
    let place = own_sandbox(FLEET);
    place
        .exec(
            &clone_script(name, &remote, "main", "feat/crosscg", ""),
            Duration::from_secs(120),
        )
        .expect("clone");
    let launched = place
        .exec(
            &session_script(name, "skein-agent", "exec sleep 400"),
            Duration::from_secs(60),
        )
        .expect("start the box");
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let generation = fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .unwrap()
        .trim()
        .to_string();
    let ns_start = started(anchor)
        .and_then(|s| s.parse::<u64>().ok())
        .expect("the anchor's start time");
    record_place(
        name.as_str(),
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: home.to_string_lossy().into_owned(),
            tree: format!("{}/tree", box_root(name)),
            sock: box_sock(name),
            generation,
            ns_start,
            ..Default::default()
        },
    )
    .unwrap();
    (anchor, place_of(name).expect("placed"))
}

/// **A crossing writes its own pid — the pid its command then runs as — into its box's leaf
/// cgroup** (SKEIN-1902).
///
/// The tree is plain files this test owns, so the write lands without root and what it wrote can
/// be read back; whether the kernel then moves the process is the next test's question. The
/// crossing's command says its own `$$`: `env`, `nsenter` and the signal scope each `exec`, so that
/// is the pid the crossing's shell wrote, and it must be in the leaf's `cgroup.procs` and nowhere
/// else.
///
/// **What would make this fail**: `Place::enter` without its join (the file stays as the test left
/// it), a join that writes a pid other than the one that becomes the command, or one that writes
/// `<box>` rather than its `box` leaf when the launcher made one.
#[test]
fn a_crossing_writes_itself_into_its_boxs_cgroup_before_it_runs() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux/git, so a crossing's \
             cgroup join was NOT measured",
        );
    }
    const NAME: &str = "crosscg-join";
    let root = scratch_named(NAME);
    let cgroups = root.join("cgroup");
    let own = cgroups.join("skein").join(NAME);
    let leaf = own.join("box");
    fs::create_dir_all(&leaf).unwrap();
    // The box's own cgroup holds no process once it has a leaf, so its `cgroup.procs` is there to
    // be wrongly written, and must not be.
    fs::write(own.join("cgroup.procs"), "").unwrap();
    fs::write(leaf.join("cgroup.procs"), "").unwrap();
    let home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_TEST_CGROUP_ROOT", &cgroups);
    let name = skein::util::Name::new(NAME).unwrap();
    let (anchor, boxed) = start_and_place(&root, &name, &home);

    let said = boxed
        .exec("echo $$", Duration::from_secs(30))
        .expect("a crossing runs in the box");
    let written = fs::read_to_string(leaf.join("cgroup.procs")).unwrap_or_default();
    let wrongly = fs::read_to_string(own.join("cgroup.procs")).unwrap_or_default();

    stop_box(&name).expect("stop the box");
    anchor_gone(anchor);
    forget_place(NAME);

    let pid = said.trim();
    assert!(
        !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()),
        "the crossing did not say its pid: {said:?}"
    );
    assert!(
        wrongly.trim().is_empty(),
        "the crossing wrote into the box's own cgroup.procs ({wrongly:?}) although the launcher \
         made a `box` leaf, where the box's processes live"
    );
    assert_eq!(
        written.trim(),
        pid,
        "the box's leaf cgroup.procs does not hold the crossing's pid, so `Place::enter` did not \
         join the box's cgroup before running its command"
    );
}

/// What the real-cgroup test made, undone whatever happens to it: the box's cgroup killed, the
/// cgroups the launcher made removed (none of them existed before it ran), and the mount gone.
struct RealCgroups {
    mnt: PathBuf,
    name: String,
}

impl Drop for RealCgroups {
    fn drop(&mut self) {
        let skein = self.mnt.join("skein");
        let own = skein.join(&self.name);
        let sudo = |args: &[&str]| {
            let _ = Command::new("sudo")
                .arg("-n")
                .args(args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        };
        if own.exists() {
            sudo(&[
                "sh",
                "-c",
                "echo 1 > \"$1\"",
                "_",
                &own.join("cgroup.kill").to_string_lossy(),
            ]);
        }
        let dirs = [
            own.join("box"),
            own.clone(),
            skein.join("containers"),
            skein,
        ];
        let until = Instant::now() + Duration::from_secs(5);
        while dirs.iter().any(|d| d.exists()) && Instant::now() < until {
            for d in &dirs {
                if d.exists() {
                    sudo(&["rmdir", &d.to_string_lossy()]);
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        sudo(&["umount", &self.mnt.to_string_lossy()]);
    }
}

/// **A process a crossing starts is in its box's cgroup, the in-use scan names it as holding what
/// it holds, and the box's `cgroup.kill` ends it** (SKEIN-1902), on a real cgroup tree.
///
/// The tree is this machine's own cgroup v2 hierarchy, mounted a second time inside the test's
/// scratch so that `util::cgroup_root`'s guard, which refuses the real mount point, is satisfied by
/// a path the test made. It needs `sudo` for that and for the launcher's cgroup writes, and it is
/// skipped — not run — where a `skein` or `docker` cgroup is already at the top of the hierarchy:
/// that is a machine running a fleet or a daemon, and this test writes neither.
///
/// Beside the crossing's process, a control: the same command entered into the box's namespaces
/// the way a crossing was before this change, by a bare `nsenter` with no join. It holds a
/// directory of its own. Each assertion is made of both, so each one says it can tell a process
/// that joined from one that did not — which, with no sudo where this was written, is the evidence
/// that removing the join fails it.
///
/// **What would make this fail**: `Place::enter` without its join, or with one that writes the
/// wrong cgroup — the process is then in the test's cgroup, the scan does not see it, and
/// `cgroup.kill` leaves it running.
#[test]
fn a_process_a_crossing_starts_is_in_its_boxs_cgroup_held_by_the_scan_and_ended_by_the_kill() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") || !have("nsenter") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux/git/nsenter, so a \
             crossing's process in a real cgroup was NOT measured",
        );
    }
    let real = Path::new("/sys/fs/cgroup");
    if !real.join("cgroup.controllers").exists() {
        return skip("no cgroup v2 hierarchy here, so a crossing's real cgroup was NOT measured");
    }
    if real.join("skein").exists() || real.join("docker").exists() {
        return skip(
            "a `skein` or `docker` cgroup is at the top of this machine's hierarchy, so a fleet or \
             a daemon runs here and this test will not write beside it; a crossing's real cgroup \
             was NOT measured",
        );
    }
    let sudo_works = Command::new("sudo")
        .args(["-n", "true"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !sudo_works {
        return skip(
            "sudo needs a password or is refused here, and a real cgroup tree needs root to make, \
             so a crossing's real cgroup was NOT measured",
        );
    }
    const NAME: &str = "crosscg-real";
    let root = scratch_named(NAME);
    let mnt = root.join("cgroup");
    fs::create_dir_all(&mnt).unwrap();
    let mounted = Command::new("sudo")
        .args(["-n", "mount", "-t", "cgroup2", "cgroup2"])
        .arg(&mnt)
        .status()
        .is_ok_and(|s| s.success());
    if !mounted {
        return skip(
            "the cgroup v2 hierarchy could not be mounted a second time, so a crossing's real \
             cgroup was NOT measured",
        );
    }
    let _cgroups = RealCgroups {
        mnt: mnt.clone(),
        name: NAME.into(),
    };
    let home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_TEST_CGROUP_ROOT", &mnt);
    let name = skein::util::Name::new(NAME).unwrap();
    let (anchor, boxed) = start_and_place(&root, &name, &home);
    let leaf = format!("/skein/{NAME}/box");
    let limits =
        fs::read_to_string(format!("{}/limits.state", box_root(&name))).unwrap_or_default();
    assert_eq!(
        cgroup_of(anchor),
        leaf,
        "the box's own session is not in its leaf cgroup ({limits}), so nothing below would be \
         about joining one"
    );

    let tree = PathBuf::from(format!("{}/tree", box_root(&name)));
    let held = tree.join("crosscg-held");
    let control_held = tree.join("crosscg-control");
    fs::create_dir_all(&held).unwrap();
    fs::create_dir_all(&control_held).unwrap();

    // The crossing's process: a sleep in the held directory, left running after the crossing ends.
    let said = boxed
        .exec(
            "cd crosscg-held && { sleep 300 </dev/null >/dev/null 2>&1 & echo $!; }",
            Duration::from_secs(30),
        )
        .expect("a crossing runs in the box");
    let pid: u32 = said
        .trim()
        .parse()
        .expect("the crossing said its sleep's pid");
    let pid_at = started(pid).expect("the crossing's sleep is running");
    // The control: into the same namespaces with no join, as every crossing used to be.
    let mut control = Command::new("nsenter")
        .arg(format!("--user=/proc/{anchor}/ns/user"))
        .arg(format!("--mount=/proc/{anchor}/ns/mnt"))
        .arg("--preserve-credentials")
        .args(["--", "sh", "-c", "cd \"$1\" && exec sleep 300", "control"])
        .arg(&control_held)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("nsenter");
    let control_pid = control.id();
    std::thread::sleep(Duration::from_millis(300));
    let control_at = started(control_pid).expect("the control is running");

    let mut failed = Vec::new();
    // ---- in the box's cgroup ----
    let (cg, control_cg) = (cgroup_of(pid), cgroup_of(control_pid));
    if cg != leaf || control_cg == leaf {
        failed.push(format!(
            "the crossing's process is in {cg:?} and the control in {control_cg:?}; the crossing's \
             should be the box's leaf, {leaf:?}, and the control's not"
        ));
    }
    // ---- named by the in-use scan ----
    let (held_s, control_s) = (
        held.to_string_lossy().into_owned(),
        control_held.to_string_lossy().into_owned(),
    );
    let holders = skein::fleet::box_processes().holders(NAME, &[&held_s, &control_s]);
    let by = holders.by.get(&held_s).cloned().unwrap_or_default();
    if !by.contains(&format!("(pid {pid})")) || holders.by.contains_key(&control_s) {
        failed.push(format!(
            "the in-use scan found {:?}: it should name pid {pid} as holding {held_s}, and \
             nothing as holding the control's {control_s}",
            holders.by
        ));
    }
    // ---- ended by the box's cgroup.kill, alone ----
    // Without the namespace sweep a stop also runs, which would end both.
    let killed = Command::new("bash")
        .args(["-c", &skein::fleet::box_cgroup_kill(NAME)])
        .status()
        .is_ok_and(|s| s.success());
    let survived = still_running_after(pid, &pid_at, 5);
    let control_survived = still_running_after(control_pid, &control_at, 1);
    if !killed || survived || !control_survived {
        failed.push(format!(
            "after the box's cgroup.kill ({}), the crossing's process {} and the control {}; the \
             kill should end the one in the box's cgroup and not the one outside it",
            if killed { "written" } else { "NOT written" },
            if survived { "still runs" } else { "is gone" },
            if control_survived {
                "still runs"
            } else {
                "is gone"
            },
        ));
    }

    // Ours, re-identified by its start time.
    if started(control_pid).as_deref() == Some(control_at.as_str()) {
        control.kill().ok();
    }
    control.wait().ok();
    if started(pid).as_deref() == Some(pid_at.as_str()) {
        // SAFETY: a plain kill(2) of the sleep this test's crossing started, re-identified by its
        // start time just above.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
    let _ = stop_box(&name);
    anchor_gone(anchor);
    forget_place(NAME);

    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

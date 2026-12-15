//! The docker shim a box is given, as the installed launcher builds it from its static body
//! (SKEIN-1518, slice 7).

use super::*;

/// **The `docker` a box runs is the shim, built from the body installed beside the launcher with
/// this box's own name written in front** (SKEIN-1518, slice 7).
///
/// The shim's body moved out of a heredoc in `box-session.sh` into `docker-shim.sh`, which
/// `install_launcher` puts beside the launcher and the launcher reads from its own directory. The
/// unit tests in `fleet::containers` run that body directly, with three lines of their own in
/// front; this is the one that runs what a real box start writes, under real bwrap, through the
/// installed copies. Asked of an unfiltered `docker system prune`, which the shim refuses before
/// it reaches the daemon, so no daemon is needed or touched; the refusal names the box, which is
/// the launcher's value.
///
/// What would make it fail: the launcher not writing the body after its three lines (the shim is
/// then three assignments, runs nothing and exits 0), reading it from anywhere the install does not
/// put it (the start fails), or writing another name for `skein_box`.
#[test]
fn the_docker_a_box_runs_is_the_shim_built_from_the_installed_body() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so it cannot host a box",
        );
    }
    if !have("docker") {
        return skip("this machine has no `docker`, so the launcher gives a box no docker shim");
    }
    let name = "dockershim-main";
    let root = scratch_named("dockershim");
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");
    let box_name = skein::util::Name::new(name).unwrap();
    fs::create_dir_all(box_root(&box_name)).unwrap();

    let agent = "{ docker system prune -f; echo \"exit $?\"; } > /tmp/dockershim.tmp 2>&1 \
                 && mv /tmp/dockershim.tmp /tmp/dockershim.report; exec sleep 300";
    let launched = own_sandbox(FLEET)
        .exec(
            &session_script(&box_name, "skein-agent", agent),
            Duration::from_secs(60),
        )
        .expect("start the box");
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");

    let report_path = PathBuf::from(format!("{}/tmp/dockershim.report", box_root(&box_name)));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !report_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let report = fs::read_to_string(&report_path).unwrap_or_default();
    // Ended before asserting, so a failure leaves no box running.
    let _ = Command::new("tmux")
        .args(["-S", &box_sock(&box_name), "kill-server"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    anchor_gone(anchor);

    assert!(
        !report.is_empty(),
        "the box's agent never wrote its report, so nothing below would be about a box"
    );
    assert!(
        report.contains(&format!(
            "skein: not run, because `docker system prune` reaches every box's Docker, not only \
             this box's ({name})."
        )) && report.contains(&format!(
            "docker container prune --filter label=skein.box={name}"
        )) && report.lines().any(|l| l == "exit 1"),
        "the box's `docker` is not the shim with this box's name in it: {report}"
    );
}

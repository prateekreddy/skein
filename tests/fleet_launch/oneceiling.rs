//! A box in the fleet image: started by the installed launcher as skein starts one, using the
//! image's rootless Docker from inside, with the box and its containers under one ceiling
//! (SKEIN-2020).
//!
//! `image/docker-check.sh` boots the built root under `systemd-nspawn --boot`, binds this checkout
//! in at the same path, and runs this test's binary there with `--ignored`, as agent, in a unit of
//! agent's user manager: where skein-server has to run for the launcher to move a box into
//! agent's cgroups. Nothing else can: it needs the image's user manager, its `skein-boxes.service`,
//! its rootless dockerd and a cgroup2 mount with `nsdelegate`. `#[ignore]` rather than a skip, so a
//! `$SKEIN_TESTS_NO_SKIP` run elsewhere is not asked for it.

use super::realbox::{said_for, RealFleet};
use super::*;

/// The fleet's one ceiling for this test: more than the box or its container holds alone, less
/// than the two together.
const CEILING_MIB: u64 = 192;
/// What each of them holds, in bytes: one `dd` block of this size, read from `/dev/zero` (so every
/// page is touched) and held while its write blocks on a pipe nobody reads yet. The box's reader
/// drains it after its sleep, so a `dd` that was not killed exits 0.
const HOLD: u64 = 100 * 1024 * 1024;

fn user_systemctl(args: &[&str]) -> String {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .expect("systemctl --user");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// **A box skein starts in the image uses Docker end to end, and the box and its container share
/// one ceiling.**
///
/// Where the boxes go is `fleet::boxes_tree_at`'s answer from what this VM really has (its mount
/// table, its cgroup tree and this process's cgroup), and that answer must be agent's user
/// manager; the launch is `fleet::session_script`'s, through the installed launcher and real bwrap,
/// handed that answer and the real cgroup mount in place of the test's pinned ones. Inside, the box
/// runs `docker run` through its shim. Then, under a 192 MiB ceiling on `skein.slice` with no swap,
/// the box holds 100 MiB alone (nothing is killed), its container holds 100 MiB alone (nothing is
/// killed), and the box holds 100 MiB again beside the container's: the kernel must kill under
/// `skein.slice`'s ceiling, which its `memory.events` counts. Each phase reads that count from
/// inside the box, which sees the tree read-only.
///
/// **What makes it fail**: the box's Docker unreachable from inside (no socket bound back,
/// `walls::rootless_docker`, or no shim), the box not under `skein.slice` (the launcher placing it
/// in root's `/sys/fs/cgroup/skein` whatever skein says, so the box's 100 MiB is outside the
/// ceiling and nothing is killed), or `boxes_tree_at` refusing this VM.
#[test]
#[ignore = "needs the fleet image booted by image/docker-check.sh: run there with --ignored"]
fn a_box_in_the_image_runs_docker_under_the_fleets_one_ceiling() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    let fleet = RealFleet::realbox("oneceiling");
    let mut pins = env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");

    let tree = skein::fleet::boxes_tree_at(
        true,
        "/sys/fs/cgroup",
        &fs::read_to_string("/proc/self/mounts").unwrap(),
        &fs::read_to_string("/proc/self/cgroup").unwrap(),
    );
    assert_eq!(
        tree,
        skein::fleet::BoxesTree::UserManager,
        "skein keeps this VM's boxes out of agent's user manager"
    );
    let boxes = skein::fleet::boxes_cgroup_rel_for(&tree);
    let slice = format!(
        "/sys/fs/cgroup/{}/{}",
        skein::fleet::user_manager_cgroup_rel(),
        skein::fleet::FLEET_SLICE
    );
    assert!(
        fs::read_to_string("/proc/self/cgroup")
            .unwrap_or_default()
            .contains(&format!("/{}/", skein::fleet::user_manager_cgroup_rel())),
        "this test is not running under agent's user manager, as skein-server must"
    );

    const NAME: &str = "oneceiling-main";
    let probe = format!(
        "kills() {{ sed -n 's/^oom_kill //p' {slice}/memory.events; }}
         hold() {{ dd if=/dev/zero bs={HOLD} count=1 2>/dev/null | {{ sleep \"$1\"; cat >/dev/null; }}; }}
         docker run --rm alpine echo ran-in-a-container > /tmp/ran 2>&1
         echo \"docker $(cat /tmp/ran)\"
         echo \"cgroup $(sed -n 's/^0:://p' /proc/self/cgroup)\"
         docker run -d --name skein-hold alpine sleep 300 >/dev/null 2>&1
         : > /tmp/ready
         for _ in $(seq 120); do [ -e /tmp/go ] && break; sleep 0.5; done
         echo \"kills-before $(kills)\"
         ( set -o pipefail; hold 3 ); echo \"box-alone $?\"
         echo \"kills-box-alone $(kills)\"
         docker exec -d skein-hold sh -c 'dd if=/dev/zero bs={HOLD} count=1 2>/dev/null | sleep 30'
         sleep 4
         echo \"kills-container-alone $(kills)\"
         ( set -o pipefail; hold 3 ); echo \"box-beside $?\"
         sleep 1
         echo \"kills-together $(kills)\"
         docker rm -f skein-hold >/dev/null 2>&1
         echo done"
    );
    let root = "/sys/fs/cgroup".to_string();
    let running = fleet.start(
        NAME,
        None,
        &[
            ("SKEIN_CGROUP_ROOT", root.as_str()),
            ("SKEIN_BOXES_CGROUP", boxes.as_str()),
        ],
        &probe,
    );
    let tmp = fleet.box_root(NAME).join("tmp");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !tmp.join("ready").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    // Read here, where the daemon's pids are this process's: the box has a pid namespace of its own.
    let container = Command::new("sh")
        .args([
            "-c",
            "sed -n 's/^0:://p' /proc/$(docker inspect -f '{{.State.Pid}}' skein-hold)/cgroup",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    // What the start wrote on the two slices, from the fleet's plan, before this test replaces it:
    // a ceiling on each (SKEIN-1518's `fleet::boxcgroup` writes a slice's without root's cgroup of
    // that name, which this VM does not have, and the launcher it replaced never wrote them).
    let planned: Vec<(&str, String)> = [skein::fleet::FLEET_SLICE, skein::fleet::CONTAINER_SLICE]
        .into_iter()
        .map(|unit| {
            (
                unit,
                user_systemctl(&["show", unit, "-p", "MemoryMax", "--value"])
                    .trim()
                    .to_string(),
            )
        })
        .collect();
    // The ceiling after the start, which writes the fleet's own planned one on the same slice.
    let set = user_systemctl(&[
        "set-property",
        "--runtime",
        skein::fleet::FLEET_SLICE,
        &format!("MemoryMax={CEILING_MIB}M"),
        "MemoryHigh=infinity",
        "MemorySwapMax=0",
    ]);
    fs::write(tmp.join("go"), "").unwrap();
    let said = fleet.report(NAME);
    let _ = user_systemctl(&[
        "set-property",
        "--runtime",
        skein::fleet::FLEET_SLICE,
        "MemoryMax=infinity",
        "MemorySwapMax=infinity",
    ]);
    let launched = running.launched().to_string();
    running.end();
    let own = format!("/sys/fs/cgroup/{boxes}/{NAME}");
    let _ = fs::remove_dir(format!("{own}/box"));
    let _ = fs::remove_dir(&own);

    for (unit, max) in &planned {
        assert!(
            !max.is_empty() && max != "infinity",
            "the box's start left {unit} without the fleet's ceiling: MemoryMax={max:?}"
        );
    }
    assert_eq!(
        said_for(&said, "docker"),
        "ran-in-a-container",
        "the box's docker run failed.\nprobe said:\n{said}\nlaunch said:\n{launched}"
    );
    assert!(
        set.trim().is_empty(),
        "the test's ceiling was refused: {set}"
    );
    let kills = |key: &str| -> u64 {
        said_for(&said, key)
            .parse()
            .unwrap_or_else(|_| panic!("no {key} in what the probe said:\n{said}"))
    };
    let before = kills("kills-before");
    assert_eq!(
        (said_for(&said, "box-alone"), kills("kills-box-alone")),
        ("0".to_string(), before),
        "the box alone did not hold {HOLD} bytes under the {CEILING_MIB} MiB ceiling, so the \
         phase below proves nothing.\nprobe said:\n{said}"
    );
    assert_eq!(
        kills("kills-container-alone"),
        before,
        "the container alone did not hold {HOLD} bytes under the ceiling.\nprobe said:\n{said}"
    );
    assert!(
        kills("kills-together") > before,
        "the box and its container each held {HOLD} bytes and nothing was killed under {slice}'s \
         {CEILING_MIB} MiB ceiling, so they are not under the same one.\nprobe said:\n{said}"
    );
    let cgroup = said_for(&said, "cgroup");
    assert!(
        cgroup.starts_with(&format!("/{boxes}/{NAME}/")),
        "the box is at {cgroup}, not under /{boxes}/{NAME}.\nprobe said:\n{said}"
    );
    assert!(
        container.starts_with(&format!(
            "/{}/",
            skein::fleet::box_container_cgroup_for(true, NAME)
                .strip_prefix(&format!("{}/", common::NO_CGROUP))
                .expect("rooted at the pinned root")
        )),
        "the box's container is at {container}.\nprobe said:\n{said}"
    );
}

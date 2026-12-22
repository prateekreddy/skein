//! The fleet image's rootless Docker puts a box's containers where skein accounts for them, through
//! the docker shim exactly as a box runs it (SKEIN-2016).
//!
//! `image/docker-check.sh` boots the built root under `systemd-nspawn --boot` and runs this with
//! `--ignored`, naming the machine in `$SKEIN_TEST_IMAGE_MACHINE`. Nothing else can: it needs the
//! image's own user manager running rootless dockerd, which no ordinary checkout has, and it is
//! `#[ignore]` rather than a skip so `$SKEIN_TESTS_NO_SKIP` runs elsewhere are not asked for it.
//!
//! Both strings it compares are skein's: the shim is `fleet::docker_shim` over `src/docker-shim.sh`,
//! with the box's `--cgroup-parent` it bakes in, and where the container must land is
//! `fleet::box_container_cgroup`. So the test fails if either drifts from what the daemon does.

mod common;

use std::io::Write;
use std::process::{Command, Stdio};

const BOX: &str = "web-main";
const SHIM_BODY: &str = include_str!("../src/docker-shim.sh");
/// Where `box_container_cgroup` is asked to root its answer; stripped again, since the comparison
/// is with the path below the cgroup mount that `/proc/<pid>/cgroup` prints.
const CGROUP_ROOT: &str = "/skein-image-docker-cgroup";

/// `sh -c <script>` in the booted image as agent, with `stdin`: whether it exited 0, and its output.
fn as_agent(script: &str, stdin: &[u8]) -> (bool, String) {
    let machine = std::env::var("SKEIN_TEST_IMAGE_MACHINE")
        .expect("$SKEIN_TEST_IMAGE_MACHINE names the booted image (image/docker-check.sh sets it)");
    let mut child = Command::new("sudo")
        .args([
            "-n",
            "systemd-run",
            &format!("--machine={machine}"),
            "--uid=agent",
            "--pipe",
            "--wait",
            "--quiet",
            "--collect",
            "-E",
            "XDG_RUNTIME_DIR=/run/user/1000",
            "-E",
            "HOME=/home/agent",
            "-E",
            "PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
            "/bin/sh",
            "-c",
            script,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sudo systemd-run");
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let out = child.wait_with_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), said)
}

/// The box's shim as the launcher writes it, with its real `docker` the image's: a box binds the
/// real one at `<root>/bin/docker.real`, and here there is no box root.
fn shim() -> String {
    let text = skein::fleet::binds::docker_shim(BOX, "/no-box-root", "/boxes", SHIM_BODY);
    let real = "skein_docker=/no-box-root/bin/docker.real";
    assert!(
        text.contains(real),
        "the shim names its docker otherwise:\n{text}"
    );
    text.replace(real, "skein_docker=/usr/bin/docker")
}

/// The box's slice below the cgroup mount, as `box_container_cgroup` says.
fn slice() -> String {
    // agent's, not this process's: the test runs as the runner's user, the container as agent.
    let ours = skein::fleet::user_manager_cgroup_rel();
    let at = skein::fleet::box_container_cgroup(BOX)
        .strip_prefix(CGROUP_ROOT)
        .expect("rooted where it was asked")
        .to_string();
    at.replace(&ours, "user.slice/user-1000.slice/user@1000.service")
}

/// The cgroup line of a running container's first process.
fn cgroup_of(container: &str) -> String {
    let (ok, said) = as_agent(
        &format!("cat /proc/$(docker inspect -f '{{{{.State.Pid}}}}' {container})/cgroup"),
        b"",
    );
    assert!(ok, "could not read {container}'s cgroup: {said}");
    said.trim().to_string()
}

/// The **concrete change that makes this fail**: the shim stamping `/skein/containers/<box>` under
/// a rootless daemon (refused by the systemd driver, so the run fails), a slice name with the box's
/// `-` unescaped (the container lands in `skein-containers-web.slice/skein-containers-web-main.slice`,
/// not the path `box_container_cgroup` gives), or a delegation that leaves the slice root's (agent's
/// write to `cgroup.kill` is refused).
#[test]
#[ignore = "needs the fleet image booted by image/docker-check.sh: run there with --ignored"]
fn a_box_container_lands_in_its_slice_through_the_shim_and_agent_can_end_it() {
    let _env = common::env_lock();
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    pins.set("SKEIN_TEST_CGROUP_ROOT", CGROUP_ROOT);
    let shim = shim();
    let slice = slice();
    let (ok, said) = as_agent("cat > /tmp/skein-docker-shim", shim.as_bytes());
    assert!(ok, "{said}");

    let (ok, said) = as_agent(
        "sh /tmp/skein-docker-shim run -d --name skein-shim-run alpine sleep 300",
        b"",
    );
    assert!(ok, "the shim's docker run failed: {said}");
    let line = cgroup_of("skein-shim-run");
    assert!(
        line.starts_with(&format!("0::{slice}/docker-")) && line.ends_with(".scope"),
        "the box's container is at {line}, not in {slice}"
    );

    // compose, which the shim stamps with one more compose file rather than a flag.
    let (ok, said) = as_agent(
        "set -e; d=$(mktemp -d); cd $d
         printf 'services:\\n  one:\\n    image: alpine\\n    command: sleep 300\\n' > compose.yaml
         sh /tmp/skein-docker-shim compose -p skeinshim up -d --quiet-pull >/dev/null 2>&1
         docker compose -p skeinshim ps -q",
        b"",
    );
    assert!(ok, "the shim's docker compose up failed: {said}");
    // Only `ps -q` prints: compose's own progress went to /dev/null above.
    let id = said.trim().to_string();
    assert!(
        !id.is_empty() && !id.contains(char::is_whitespace),
        "compose named no one container: {said}"
    );
    let line = cgroup_of(&id);
    assert!(
        line.starts_with(&format!("0::{slice}/docker-")),
        "the box's compose container is at {line}, not in {slice}"
    );

    // The backstop: the box's whole slice ended by agent's own write, with no sudo.
    let (ok, said) = as_agent(
        &format!("echo 1 > '/sys/fs/cgroup{slice}/cgroup.kill'"),
        b"",
    );
    assert!(ok, "agent could not write its box's cgroup.kill: {said}");
    for container in ["skein-shim-run", &id] {
        let mut running = String::new();
        for _ in 0..15 {
            running = as_agent(
                &format!("docker inspect -f '{{{{.State.Running}}}}' {container}"),
                b"",
            )
            .1;
            if running.trim() == "false" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        assert_eq!(
            running.trim(),
            "false",
            "{container} outlived its box's cgroup.kill"
        );
    }
}

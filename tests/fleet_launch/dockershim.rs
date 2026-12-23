//! The docker shim a box is given, as a real start builds it from its static body
//! (SKEIN-1518, slice 7).
//!
//! **No box here has the machine's docker**, which on a fleet is the live daemon's: a start puts
//! what `$SKEIN_BOX_DOCKER` names behind the shim, and these name a stub (SKEIN-2055).

use super::realbox::{said_for, RealFleet};
use super::*;

/// A docker with no daemon: it writes what reached it to the box's `/tmp/docker.log`, and knows two
/// containers, `made` of box `@OWNER@` and `other` of box `inner-main`.
const STUB: &str = r#"#!/bin/sh
case "$1 $2" in
  "container inspect")
    for c in "$@"; do
      case "$c" in
        made) echo '/made|@OWNER@|' ;;
        other) echo '/other|inner-main|' ;;
      esac
    done ;;
  *) printf '%s\n' "$*" >> /tmp/docker.log ;;
esac
"#;

/// Each `docker` command a box runs, as `<key> <exit code>:<what reached the stub>`, and what each
/// refusal said on stderr as `<key>-said`.
const PROBE: &str = r#"
# Were the box given another docker all the same, it would find no daemon.
export DOCKER_HOST=unix:///dev/null/docker.sock
ask() {
  key=$1; shift
  : > /tmp/docker.log
  docker "$@" > /dev/null 2> /tmp/docker.err
  echo "$key $?:$(cat /tmp/docker.log)"
  echo "$key-said $(tr '\n' ' ' < /tmp/docker.err)"
}
ask run run -d no-such-image
ask own stop made
ask other stop other
ask prune system prune -f
echo "holds ${SKEIN_BOX_DOCKER-nothing}"
"#;

fn can_host_a_box_with_docker() -> bool {
    bwrap_works() && have("tmux") && have("docker")
}

const CANNOT: &str = "this machine cannot make a bwrap namespace, or lacks tmux, or lacks a \
                      `docker` for a box's shim to be bound over";

/// What a box whose containers are `owner`'s did with each command of [`PROBE`].
fn judge(said: &str, owner: &str) {
    assert_eq!(
        said_for(said, "run"),
        format!(
            "0:run --label skein.box={owner} --cgroup-parent /skein/containers/{owner} -d \
             no-such-image"
        ),
        "{said}"
    );
    assert_eq!(said_for(said, "own"), "0:stop made", "{said}");
    assert_eq!(said_for(said, "other"), "1:", "{said}");
    assert!(
        said_for(said, "other-said").contains("other (box inner-main)"),
        "{said}"
    );
    assert_eq!(said_for(said, "prune"), "1:", "{said}");
    let refusal = said_for(said, "prune-said");
    assert!(
        refusal.contains(&format!(
            "skein: not run, because `docker system prune` reaches every box's Docker, not only \
             this box's ({owner})."
        )) && refusal.contains(&format!(
            "docker container prune --filter label=skein.box={owner}"
        )),
        "{said}"
    );
    assert_eq!(said_for(said, "holds"), "nothing", "{said}");
}

/// **The `docker` a box runs is the shim, built from the static body `skein` carries with this
/// box's own name written in front** (SKEIN-1518, slice 7), **and a box started inside a box has
/// the outer box's name there.**
///
/// The body is `docker-shim.sh`, which `skein box-start --bwrap` writes after the box's own values
/// (`fleet::boxstart::command_binds`). The unit tests in `fleet::containers` run that body directly;
/// this is the one that runs what a real box start writes, under real bwrap. The second box is
/// started where the docker is already the shim of a box `outer-main`, and has the name of the box
/// whose container it must not touch.
///
/// What would make it fail: the start not writing the body after its own lines (the shim is then
/// assignments, runs nothing and exits 0), not binding it over `docker`, or writing another name
/// for `skein_box`; the shim put over the outer box's; a refusal dropped.
#[test]
fn the_docker_a_box_runs_is_the_shim_built_from_its_static_body() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host_a_box_with_docker() {
        return skip(CANNOT);
    }
    let fleet = RealFleet::realbox("dockershim");
    let stub = |at: &Path, owner: &str| {
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        common::write_executable(at, STUB.replace("@OWNER@", owner));
    };

    let own = fleet.root.join("own/docker");
    stub(&own, "dockershim-main");
    let named = [("SKEIN_BOX_DOCKER", own.to_str().unwrap())];
    judge(
        &fleet.run("dockershim-main", None, &named, PROBE),
        "dockershim-main",
    );

    let outer = fleet.root.join("outer-main");
    stub(&outer.join("bin/docker.real"), "outer-main");
    let shim = outer.join("bin/docker");
    common::write_executable(
        &shim,
        skein::fleet::binds::docker_shim(
            "outer-main",
            outer.to_str().unwrap(),
            "/no-such-fleet",
            include_str!("../../src/docker-shim.sh"),
        ),
    );
    let named = [("SKEIN_BOX_DOCKER", shim.to_str().unwrap())];
    judge(&fleet.run("inner-main", None, &named, PROBE), "outer-main");
}

/// **A box a test starts without naming a docker has none**: its shim runs nothing, where the
/// machine's own docker would have answered.
///
/// Asked for a version, which no daemon answers, so a box that does have the machine's docker
/// changes nothing with it.
///
/// What would make it fail: `$SKEIN_BOX_DOCKER` gone from `.cargo/config.toml`, not reaching
/// `skein box-start`, or a name with nothing at it read as no name.
#[test]
fn a_box_a_test_starts_has_no_docker_until_the_test_names_one() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host_a_box_with_docker() {
        return skip(CANNOT);
    }
    let fleet = RealFleet::realbox("nodocker");
    let said = fleet.run(
        "nodocker-main",
        None,
        &[],
        r#"echo "shim $(grep -c '^skein_box=' "$(command -v docker)")"
docker --version > /tmp/version 2>/dev/null
echo "version $?:$(cat /tmp/version)""#,
    );
    assert_eq!(said_for(&said, "shim"), "1", "{said}");
    assert_eq!(said_for(&said, "version"), "126:", "{said}");
}

//! **The fleet sandbox is created with skein's volume root among its mounts, and `skein doctor`
//! checks that one** (SKEIN-678).
//!
//! `bootstrap.sh` finds the volume by a mount point ending in `/.skein` and refuses to install
//! when there is none, and sbx fixes a sandbox's mounts at create, so a create line short of the
//! volume root makes a fleet that can be neither installed into nor repaired. `skein doctor`'s
//! mount rows are the report a person has when the cockpit is what is broken, so they must cover
//! the same set the create line hands over, the volume root in it.
//!
//! Both are run here as a person meets them: the line [`skein::fleet::create_line`] prints, and
//! the `skein doctor` binary's output. That a box's cover is derived from the same set, the
//! volume root in it, is `tests/isolation_bwrap/homewalls.rs`, against real bwrap.

mod common;

use common::{env_lock, env_pins, Scratch};
use skein::fleet::MountSeen;

/// A fixture volume root, named `.skein` as `bootstrap.sh`'s scan requires, with the fleet root
/// beside it. Canonical, because the mount set names it that way.
fn volume(scratch: &Scratch) -> (String, std::path::PathBuf) {
    let home = scratch.path().join(".skein");
    std::fs::create_dir_all(&home).expect("a fixture volume root");
    let home = std::fs::canonicalize(&home).expect("a canonical fixture volume root");
    (home.display().to_string(), scratch.path().join("boxes"))
}

/// **The create line a person is given mounts the volume root.**
///
/// What would make it fail: `create_line` handing `create_argv` the set without the volume root
/// (`fleet_mounts()`, the SKEIN-678 bug).
#[test]
fn the_create_line_mounts_the_volume_root() {
    let _env = env_lock();
    let scratch = Scratch::temp("skein-createmounts-it");
    let (home, fleet) = volume(&scratch);
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", &home)
        .set("SKEIN_FLEET_ROOT", &fleet);

    let line = skein::fleet::create_line("skein-fleet").unwrap();
    let words: Vec<&str> = line
        .split_whitespace()
        .map(|w| w.trim_matches('\''))
        .collect();
    assert!(
        words.contains(&home.as_str()),
        "the create line does not mount the volume root {home}, so bootstrap.sh finds no mount \
         ending in `/.skein` and refuses to install, and sbx cannot add it afterwards:\n{line}"
    );
}

/// **`skein doctor` has a row for the volume root, and calls it hollow when only what is beneath
/// it is mounted** — the shape a create line short of it leaves, and the one an install refuses.
///
/// What would make it fail: the doctor's rows going back to the set without the volume root
/// (`fleet_mounts()`), which reported every mount present while the one the install needs was
/// missing; or the hollow volume root judged by whether its directory is there, which it always is.
#[test]
fn skein_doctor_has_a_row_for_the_volume_root_and_sees_it_hollow() {
    let _env = env_lock();
    let scratch = Scratch::temp("skein-doctormounts-it");
    let (home, fleet) = volume(&scratch);
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", &home)
        .set("SKEIN_FLEET_ROOT", &fleet);

    let row = |mountinfo: &str| {
        skein::fleet::mount_rows(mountinfo, |_| true)
            .unwrap()
            .into_iter()
            .find(|(path, _)| *path == home)
            .map(|(_, seen)| seen)
    };
    assert_eq!(
        row(&format!("/\n{home}\n")),
        Some(MountSeen::Mounted),
        "skein doctor has no row for the volume root {home}, the one mount whose absence stops \
         the install"
    );
    assert_eq!(
        row(&format!("/\n{home}/repos\n{home}/boxes\n")),
        Some(MountSeen::Hollow),
        "a volume root with only its directories bound beneath it is not called hollow"
    );
}

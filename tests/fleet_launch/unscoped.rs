//! A box that starts outside the signal wall is a visible fact (SKEIN-1901): the start reads the
//! `signals.state` the launcher leaves in the box's host state, keeps it in the box's placement
//! record, and the board and `skein doctor` say it. The workshop box, outside the wall by design, is said as that.

use super::*;

/// `skein doctor`'s `signals` line, with its colour codes taken out, and the lines under it.
fn doctor_signals() -> String {
    let out = Command::new("timeout")
        .args(["120", env!("CARGO_BIN_EXE_skein"), "doctor"])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run skein doctor");
    let text = String::from_utf8_lossy(&out.stdout);
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            chars.by_ref().find(|c| *c == 'm');
        } else {
            plain.push(c);
        }
    }
    let lines: Vec<&str> = plain.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.split_whitespace().nth(1) == Some("signals"))
        .unwrap_or_else(|| {
            panic!(
                "skein doctor printed no signals line ({}): {plain}",
                out.status
            )
        });
    lines[at..]
        .iter()
        .take_while(|l| *l == &lines[at] || l.starts_with("  "))
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}

/// Start a box in a fixture fleet and hand back its name, its record, its board row and what
/// `skein doctor` said of signals; the box is destroyed before this returns.
///
/// The unscoped box is a visiting box, the shortest whole start there is, with no skein in the
/// fleet's `.skein`. The workshop box cannot be a visiting one (the launcher never makes a visiting
/// box the workshop box), so it is a box of a repository, started with `start_box`, with this
/// build's skein where the launcher looks: `workshop` is then the launcher's choice and not a
/// missing helper read another way.
fn start_and_read(
    what: &str,
    workshop: bool,
) -> (String, PlaceRecord, skein::board::BoxView, String) {
    let root = scratch_named(what);
    let mut pins = env_pins();
    pins.set("SKEIN_WARDEN", "127.0.0.1:1");
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    plant_claude_rollout();
    let sandbox_home = sandbox_home_with_agent(&root);
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_LS_CMD", format!("echo '[{{\"name\":\"{FLEET}\"}}]'"));
    let mut config = load_config();
    config.fleet_sandbox = FLEET.into();
    config.holds_repos = workshop;
    save_config(&config).expect("turn the fleet on");

    // The liveness gate warmed before the start, as `start.rs` warms it: the gate serves its last
    // answer while it refreshes, so the row read below says the box is running only if the start
    // settled it. Cold, the first read would sweep and hide a start that did not.
    let _ = fleet_liveness();
    let (name, started) = if workshop {
        let name = skein::util::Name::new("signals-shop").unwrap();
        let remote = write_remote(&root);
        let store = root.join("store");
        fs::create_dir_all(&store).unwrap();
        ensure_store(&store).expect("seed the store");
        ensure_probe_in(&store).expect("seed the store's scripts");
        let repo = Repo {
            id: "signals".into(),
            source: remote,
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        };
        save_repos(std::slice::from_ref(&repo)).expect("register the repo");
        skein::fleet::set_box_privileged(&name, true).expect("make it the workshop box");
        install_launcher(FLEET).expect("install box-session.sh");
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_skein"), root.join("boxes/.skein/skein"))
            .expect("install skein in the fixture's fleet");
        let started = start_box(
            &name,
            &repo,
            "feat/shop",
            "exec sleep 300",
            skein::place::Purpose::Manual,
        )
        .map(drop);
        (name, started)
    } else {
        let v = skein::repos::visiting::ensure(
            &root.join("skein"),
            "f1ee7abc-0000",
            "m3-max",
            "synapse",
            "synapse-amber",
        )
        .expect("a visiting record");
        let name = skein::util::Name::new(v.box_name.as_str()).unwrap();
        (name, skein::fleet::start_visiting_box(&v))
    };
    let read = started.map(|_| {
        let placed = shared_record(name.as_str()).expect("the box is placed");
        let row = skein::board::load_views()
            .into_iter()
            .find(|r| r.name == name.as_str())
            .expect("the box has a row on the board");
        (placed, row, doctor_signals())
    });
    let _ = destroy_box(&name);
    let (placed, row, doctor) = read.expect("start the box");
    (name.to_string(), placed, row, doctor)
}

/// **A box started with no skein where the launcher looks for it says so on the board and in
/// `skein doctor`** — kept in its placement record, from the launcher's `unscoped no-skein` in
/// `signals.state`.
///
/// **What would make it fail**: the launcher not writing the file, or writing it under the box's
/// root (the record says nothing), the start not keeping it (`signals_said` dropped from the
/// record), the board not carrying it, or doctor not reading it or reading it as fine.
#[test]
fn a_box_started_without_skein_is_unscoped_on_the_board_and_in_doctor() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("python3") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux/python3");
    }
    let (name, placed, row, doctor) = start_and_read("unscoped", false);
    assert_eq!(
        placed.signals.as_deref(),
        Some("unscoped no-skein"),
        "the box's record does not keep that it started outside the signal wall"
    );
    assert_eq!(
        row.signals, "unscoped no-skein",
        "the board's row for the box does not say it is outside the signal wall"
    );
    assert!(
        doctor.starts_with("✗ signals")
            && doctor.contains(&name)
            && doctor.contains("can signal skein and every other box")
            && doctor.contains("no skein in the fleet's .skein folder"),
        "skein doctor does not name the box outside the signal wall as a fault, with why: \
         {doctor}"
    );
}

/// **The workshop box is outside the wall by design, and said as that** — `workshop` on its record
/// and row, and a satisfied doctor line that names it, even with skein installed where the launcher
/// looks.
///
/// **What would make it fail**: the launcher scoping the workshop box or saying nothing for it, or
/// doctor counting it as a fault.
#[test]
fn the_workshop_box_is_outside_the_wall_without_alarm() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("python3") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux/python3");
    }
    let (name, placed, row, doctor) = start_and_read("workshop-signals", true);
    assert_eq!(placed.signals.as_deref(), Some("workshop"));
    assert_eq!(row.signals, "workshop");
    assert!(
        doctor.starts_with("✓ signals")
            && doctor.contains(&format!(
                "developer box {name}, which is outside it by design"
            )),
        "skein doctor does not name the workshop box as outside the wall by design: {doctor}"
    );
}

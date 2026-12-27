//! The fence: two fleets on one volume, against fixture roots and the real `skein` binary. Each
//! test names the change that fails it.

mod common;

use common::{env_lock, env_pins, have, skip, Scratch};
use skein::fence::{self, read_owner, FlipError, Owner, Step};
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Barrier};

const KILL_AT: &str = "SKEIN_TEST_FENCE_KILL_AT";
const KILL_HOME: &str = "SKEIN_TEST_FENCE_HOME";
const KILL_FROM: &str = "SKEIN_TEST_FENCE_FROM";

struct Volume {
    _scratch: Scratch,
    base: PathBuf,
    home: PathBuf,
}

/// A volume with no owner record, as every install before the fence has.
fn volume(tag: &str) -> Volume {
    let scratch = Scratch::temp(&format!("skein-migrate-fence-{tag}"));
    let base = scratch.path().to_path_buf();
    let home = base.join("volume");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("VERSION"), "1\n").unwrap();
    Volume {
        _scratch: scratch,
        base,
        home,
    }
}

impl Volume {
    /// A fleet root of its own, as a sandbox has.
    fn fleet(&self, name: &str) -> PathBuf {
        let root = self.base.join(name);
        fs::create_dir_all(root.join(".skein")).unwrap();
        root
    }

    fn skein(&self, root: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_skein"))
            .args(args)
            .env("SKEIN_HOME", &self.home)
            .env("SKEIN_FLEET_ROOT", root)
            .env_remove("SKEIN_BOX")
            .current_dir(&self.base)
            .output()
            .unwrap()
    }

    fn owner(&self) -> Owner {
        read_owner(&self.home).unwrap().expect("an owner")
    }
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn id_of(root: &Path) -> String {
    fs::read_to_string(root.join(".skein/fleet-id"))
        .unwrap()
        .trim()
        .to_string()
}

fn passes(volume: &Volume, root: &Path) -> bool {
    let out = volume.skein(root, &["fleet-owner", "check"]);
    match out.status.code() {
        Some(0) => true,
        Some(fence::FENCED_EXIT) => false,
        other => panic!("check ended {other:?}: {}", said(&out)),
    }
}

fn repo(home: &Path) -> skein::repos::Repo {
    skein::repos::Repo {
        id: "thing".to_string(),
        source: "https://example.invalid/o/thing.git".to_string(),
        store: home.join("repos/thing/store/data").display().to_string(),
        ..Default::default()
    }
}

/// Fails if `start_box` loses its owner check, or if the check refuses the owner.
#[test]
fn only_the_owner_can_start_a_box() {
    let _guard = env_lock();
    let v = volume("start");
    let (a, b) = (v.fleet("fleet-a"), v.fleet("fleet-b"));
    assert!(passes(&v, &a), "the first fleet adopts");
    assert!(!passes(&v, &b), "the second fleet is fenced");

    let crossings = v.base.join("crossings");
    let log = crossings.clone();
    let _seam = skein::place::seam::install(Box::new(move |argv: &[String]| {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        writeln!(f, "{}", argv.join(" ")).unwrap();
        Some(vec!["false".to_string()])
    }));
    let mut env = env_pins();
    env.set("SKEIN_HOME", &v.home);
    env.unset("SKEIN_BOX");

    env.set("SKEIN_FLEET_ROOT", &b);
    let why = skein::fleet::start_box(
        &skein::util::Name::new("thing-x").unwrap(),
        &repo(&v.home),
        "main",
        "true",
        skein::place::Purpose::Manual,
    )
    .expect_err("a fleet that is not the owner starts nothing");
    assert!(why.contains("does not own"), "{why}");
    assert!(why.contains(&id_of(&a)), "names the owner: {why}");
    assert!(!crossings.exists(), "the fenced start reached the fleet");
    assert!(
        !v.home.join("starts").exists(),
        "the fenced start wrote to the volume"
    );

    env.set("SKEIN_FLEET_ROOT", &a);
    let why = skein::fleet::start_box(
        &skein::util::Name::new("thing-x").unwrap(),
        &repo(&v.home),
        "main",
        "true",
        skein::place::Purpose::Manual,
    )
    .expect_err("the stand-in fails every command");
    assert!(!why.contains("does not own"), "{why}");
    // Written only past the gate, by the start that went on to fail at the stand-in.
    assert!(
        v.home.join("starts/thing-x.err").exists(),
        "the owner's start did not get past the fence: {why}"
    );
}

/// Fails if `start_box` starts a box on a fleet that is giving its volume back (SKEIN-1936), or
/// if starts stay held once the rollback has released them.
#[test]
fn a_fleet_giving_its_volume_back_starts_no_box() {
    let _guard = env_lock();
    let v = volume("rolling-back");
    let a = v.fleet("fleet-a");
    assert!(passes(&v, &a), "the fleet adopts");

    let crossings = v.base.join("crossings");
    let log = crossings.clone();
    let _seam = skein::place::seam::install(Box::new(move |argv: &[String]| {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        writeln!(f, "{}", argv.join(" ")).unwrap();
        Some(vec!["false".to_string()])
    }));
    let mut env = env_pins();
    env.set("SKEIN_HOME", &v.home);
    env.set("SKEIN_FLEET_ROOT", &a);
    env.unset("SKEIN_BOX");
    let start = || {
        skein::fleet::start_box(
            &skein::util::Name::new("thing-x").unwrap(),
            &repo(&v.home),
            "main",
            "true",
            skein::place::Purpose::Manual,
        )
    };

    fence::hold_starts("fleet-old").unwrap();
    let why = start().expect_err("a fleet giving its volume back starts nothing");
    assert!(
        why.contains("giving its volume back to fleet fleet-old")
            && why.contains("skein migrate rollback fleet-old"),
        "{why}"
    );
    assert!(!crossings.exists(), "the held start reached the fleet");
    assert!(
        !v.home.join("starts").exists(),
        "the held start wrote to the volume"
    );

    fence::release_starts();
    let why = start().expect_err("the stand-in fails every command");
    assert!(!why.contains("giving its volume back"), "{why}");
    assert!(
        v.home.join("starts/thing-x.err").exists(),
        "a released start did not get past the hold: {why}"
    );
}

/// Fails if `start_box` starts a box on a fleet that stopped its boxes for a move (SKEIN-1946), or
/// if starts stay held once the volume has moved on and come back, as a rollback brings it.
#[test]
fn a_fleet_stopped_for_a_move_starts_no_box_until_the_volume_comes_back() {
    let _guard = env_lock();
    let v = volume("moving-out");
    let a = v.fleet("fleet-a");
    assert!(passes(&v, &a), "the fleet adopts");

    let crossings = v.base.join("crossings");
    let log = crossings.clone();
    let _seam = skein::place::seam::install(Box::new(move |argv: &[String]| {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        writeln!(f, "{}", argv.join(" ")).unwrap();
        Some(vec!["false".to_string()])
    }));
    let mut env = env_pins();
    env.set("SKEIN_HOME", &v.home);
    env.set("SKEIN_FLEET_ROOT", &a);
    env.unset("SKEIN_BOX");
    let start = || {
        skein::fleet::start_box(
            &skein::util::Name::new("thing-x").unwrap(),
            &repo(&v.home),
            "main",
            "true",
            skein::place::Purpose::Manual,
        )
    };

    fence::hold_for_move(&v.home).unwrap();
    let why = start().expect_err("a fleet stopped for a move starts nothing");
    assert!(
        why.contains("this fleet stopped its boxes for a move")
            && why.contains(&fence::moving_out_path(&v.home).display().to_string()),
        "{why}"
    );
    assert!(!crossings.exists(), "the held start reached the fleet");
    assert!(
        !v.home.join("starts").exists(),
        "the held start wrote to the volume"
    );

    // The move, then its rollback: the volume is this fleet's again, at a later epoch.
    let was = v.owner();
    let moved = fence::flip(&v.home, Some(&was), "fleet-new", "mac").unwrap();
    fence::flip(&v.home, Some(&moved), &id_of(&a), "mac").unwrap();
    let why = start().expect_err("the stand-in fails every command");
    assert!(!why.contains("stopped its boxes for a move"), "{why}");
    assert!(
        v.home.join("starts/thing-x.err").exists(),
        "a start after the rollback did not get past the hold: {why}"
    );
}

/// Opening a box's terminal, or `skein attach`, on a fleet that stopped its boxes for a move starts
/// nothing and says why in the fence's words, with a checkout and without one; a box that is up
/// still opens (SKEIN-2073).
///
/// Fails if `ensure_box_session_telling` does not ask the fence, if it asks after ending a session
/// or saying it starts the box, or if it asks before it has seen that the box is up.
#[test]
fn opening_a_box_on_a_fleet_stopped_for_a_move_starts_nothing() {
    const ORPHAN: &str = "thing-orphan";
    let _guard = env_lock();
    let v = volume("open-moving-out");
    let a = v.fleet("fleet-a");
    assert!(passes(&v, &a), "the fleet adopts");
    let mut env = env_pins();
    env.set("SKEIN_HOME", &v.home)
        .set("SKEIN_FLEET_ROOT", &a)
        .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
        .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup")
        .unset("SKEIN_BOX");
    // Stamped by another boot, so what is asked of each is its session and not a pid of this machine.
    let place = |name: &str| {
        let root = a.join(name);
        skein::place::record_place(
            name,
            &skein::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 4250,
                home: "/home/agent".into(),
                tree: root.join("tree").display().to_string(),
                sock: root.join("session.sock").display().to_string(),
                generation: "boot-b".into(),
                ns_start: 900,
                ..Default::default()
            },
        )
        .unwrap();
        // Of no repository, so without this it is that which refuses them.
        skein::fleet::allow_uncovered(&skein::util::Name::new(name).unwrap(), true).unwrap();
    };
    for name in ["thing-stopped", "thing-bare", "thing-up", ORPHAN] {
        place(name);
    }

    let crossed = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = crossed.clone();
    let _seam = skein::place::seam::install(Box::new(move |argv: &[String]| {
        let all = argv.join(" ");
        let answer = match all.contains("tree=0; sess=0") {
            true if all.contains("thing-stopped") => "echo 10",
            true if all.contains("thing-bare") => "echo 00",
            true => "echo 11",
            false if all.contains("/proc/4250/stat") => {
                // The orphan's anchor is gone, and the box that is up has the one on record.
                match seen.lock().unwrap().last() {
                    Some(probe) if probe.contains(ORPHAN) => ":",
                    _ => "echo boot-b 900",
                }
            }
            false => {
                seen.lock().unwrap().push(all);
                return skein::place::seam::nothing(
                    argv,
                    &[
                        common::crossings::FLEET,
                        common::crossings::INSTALL,
                        common::crossings::STOP,
                        common::crossings::START,
                        common::crossings::READINGS,
                    ],
                );
            }
        };
        seen.lock().unwrap().push(all);
        Some(vec![
            "sh".into(),
            "-c".into(),
            format!("cat >/dev/null; {answer}"),
        ])
    }));
    let open = |name: &str| {
        let mut told = Vec::new();
        let opened = skein::fleet::ensure_box_session_telling(
            &skein::util::Name::new(name).unwrap(),
            &mut |s| told.push(s.to_string()),
        );
        (opened, told, std::mem::take(&mut *crossed.lock().unwrap()))
    };

    fence::hold_for_move(&v.home).unwrap();
    for name in ["thing-stopped", "thing-bare", ORPHAN] {
        let (opened, told, crossed) = open(name);
        let why = opened.expect_err("a fleet stopped for a move starts nothing");
        assert!(
            why.contains("this fleet stopped its boxes for a move")
                && why.contains(&fence::moving_out_path(&v.home).display().to_string()),
            "{name}: {why}"
        );
        assert_eq!(told, Vec::<String>::new(), "{name}");
        assert!(
            !crossed.is_empty()
                && crossed
                    .iter()
                    .all(|c| c.contains("tree=0; sess=0") || c.contains("/proc/4250/stat")),
            "{name}: more than a look at the box crossed: {crossed:?}"
        );
    }
    let (opened, _, _) = open("thing-up");
    assert_eq!(
        opened,
        Ok(skein::fleet::Opened::AsItWas),
        "a box that is up opens"
    );

    fs::remove_file(fence::moving_out_path(&v.home)).unwrap();
    let (opened, _, crossed) = open("thing-stopped");
    assert!(
        crossed.iter().any(|c| c.contains("SKEIN_FLEET_LIMITS")),
        "the move called off, opening the box launches it: {opened:?} {crossed:?}"
    );
}

/// Fails if a fleet in receive mode takes the volume from a fleet that did not stop its boxes for
/// the move (SKEIN-1946), or if `--source-gone` cannot take it from one that will never run again.
#[test]
fn a_cutover_from_a_source_that_did_not_stop_is_refused_unless_it_is_gone() {
    let v = volume("cutover");
    let (a, b) = (v.fleet("fleet-a"), v.fleet("fleet-b"));
    assert!(passes(&v, &a));
    fs::write(b.join(".skein/receive-mode"), "").unwrap();
    let from = id_of(&a);

    let out = v.skein(&b, &["fleet-owner", "claim", &from]);
    let text = said(&out);
    assert!(
        !out.status.success()
            && text.contains(&format!(
                "fleet {from} did not stop its boxes for this move"
            ))
            && text.contains(&format!("skein fleet-owner claim {from} --source-gone")),
        "{text}"
    );
    assert_eq!(
        v.owner().fleet_id,
        from,
        "a refused cutover moved the volume"
    );

    let out = v.skein(&b, &["fleet-owner", "claim", &from, "--source-gone"]);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(v.owner().fleet_id, id_of(&b));
}

/// **A machine named while its fleet is stopped for a move stays stopped, and the move still lands**
/// (SKEIN-2170). Fails if `name_machine` leaves the move's record at the epoch before its claim: a
/// box starts again, and the cutover says the boxes were not stopped.
#[test]
fn a_machine_named_during_a_move_stays_stopped_and_the_move_lands() {
    let _guard = env_lock();
    let v = volume("named-moving");
    let (a, b) = (v.fleet("fleet-a"), v.fleet("fleet-b"));
    assert!(passes(&v, &a));
    let mut env = env_pins();
    env.set("SKEIN_HOME", &v.home);
    env.set("SKEIN_FLEET_ROOT", &a);
    env.unset("SKEIN_BOX");
    fence::hold_for_move(&v.home).unwrap();
    fence::record_move_backup(&v.home, "backup-1").unwrap();
    fence::name_machine(&v.home, "mac-studio").expect("a is named");
    let why = fence::ensure_may_start(&v.home).expect_err("the name let boxes start again");
    assert!(why.contains("stopped its boxes for a move"), "{why}");

    fs::write(b.join(".skein/receive-mode"), "").unwrap();
    fs::write(b.join(".skein/arrived-from"), "backup-1").unwrap();
    let out = v.skein(&b, &["fleet-owner", "claim", &id_of(&a)]);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(v.owner().fleet_id, id_of(&b));
}

/// Fails if the CLI's gate is removed: the second fleet would list the first fleet's volume.
#[test]
fn a_cli_on_a_fenced_fleet_refuses_and_says_what_to_do() {
    let v = volume("cli");
    let (a, b) = (v.fleet("fleet-a"), v.fleet("fleet-b"));
    assert!(passes(&v, &a));
    let before = manifest(&v.home);
    let out = v.skein(&b, &["ls"]);
    assert_eq!(
        manifest(&v.home),
        before,
        "a refused CLI wrote to the volume"
    );
    assert!(!out.status.success(), "{}", said(&out));
    let text = said(&out);
    assert!(text.contains(&id_of(&a)), "names the owner: {text}");
    assert!(
        text.contains(&format!("fleet-owner claim {}", id_of(&a))),
        "says what to do: {text}"
    );
}

/// The child half of the kill test: flip, and SIGKILL itself at the named step.
#[test]
fn flip_child() {
    let Ok(at) = std::env::var(KILL_AT) else {
        return;
    };
    let home = PathBuf::from(std::env::var(KILL_HOME).unwrap());
    let expected = std::env::var(KILL_FROM)
        .ok()
        .map(|_| read_owner(&home).unwrap().unwrap());
    let at: usize = at.parse().unwrap();
    let _ = fence::flip_observed(&home, expected.as_ref(), "fleet-b", "mac", &mut |step| {
        if step == Step::ALL[at] {
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
    });
    unreachable!("the flip should have been killed");
}

fn killed_flip(home: &Path, at: usize, from_owner: bool) {
    // A copy, because another lane's build can replace or delete this binary's name in the shared
    // build folder while the test runs (SKEIN-1979).
    let me = common::private_copy_of_this_test(home.with_extension("this-test"));
    let mut child = Command::new(me);
    child
        .args(["--exact", "flip_child", "--nocapture"])
        .env(KILL_AT, at.to_string())
        .env(KILL_HOME, home);
    if from_owner {
        child.env(KILL_FROM, "1");
    }
    let status = child.output().unwrap().status;
    assert_eq!(
        status.signal(),
        Some(libc::SIGKILL),
        "step {at}: {status:?}"
    );
}

/// Fails if the record is written before the claim, or if a reader trusts the record over a claim:
/// the step after the claim would then answer with the old fleet.
#[test]
fn a_kill_at_every_step_of_a_flip_leaves_exactly_one_owner() {
    for (at, step) in Step::ALL.iter().enumerate() {
        let v = volume(&format!("kill-{at}"));
        let (a, b) = (v.fleet("fleet-a"), v.fleet("fleet-b"));
        assert!(passes(&v, &a));
        fs::write(b.join(".skein/fleet-id"), "fleet-b\n").unwrap();
        let before = v.owner();

        killed_flip(&v.home, at, true);

        let after = v.owner();
        let (pass_a, pass_b) = (passes(&v, &a), passes(&v, &b));
        assert_ne!(pass_a, pass_b, "{step:?}: exactly one fleet may run");
        if *step == Step::BeforeClaim {
            assert_eq!(after, before, "nothing was claimed yet");
            assert!(pass_a, "{step:?}: the old fleet still owns it");
        } else {
            assert_eq!(after.fleet_id, "fleet-b", "{step:?}");
            assert_eq!(after.epoch, before.epoch + 1, "{step:?}");
            assert!(pass_b, "{step:?}: the new fleet owns it");
        }

        // Rerunning the same flip finishes it, from either side of the commit.
        let done = fence::flip(&v.home, Some(&after), "fleet-b", "mac").unwrap();
        assert_eq!(done.fleet_id, "fleet-b", "{step:?}");
        let record: Owner =
            serde_json::from_slice(&fs::read(v.home.join("fleet-owner")).unwrap()).unwrap();
        assert_eq!(record, done, "{step:?}: the record catches up");
    }
}

/// Fails if adoption can leave a state no fleet can start from.
#[test]
fn a_kill_during_adoption_leaves_the_volume_usable() {
    for (at, step) in Step::ALL.iter().enumerate() {
        let v = volume(&format!("adopt-{at}"));
        let b = v.fleet("fleet-b");
        fs::write(b.join(".skein/fleet-id"), "fleet-b\n").unwrap();
        killed_flip(&v.home, at, false);
        assert!(passes(&v, &b), "{step:?}: the adopter starts");
        assert_eq!(v.owner().fleet_id, "fleet-b", "{step:?}");
    }
}

/// Fails if a claim stops being exclusive, for example if it is written by rename.
#[test]
fn a_racing_adoption_has_one_winner() {
    for round in 0..40 {
        let v = volume(&format!("race-{round}"));
        let home = Arc::new(v.home.clone());
        let gate = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let (home, gate) = (home.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    let id = format!("fleet-{n}");
                    (id.clone(), fence::flip(&home, None, &id, "mac"))
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let owner = v.owner();
        assert_eq!(owner.epoch, 1);
        let winners: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        assert_eq!(winners[0].0, owner.fleet_id);
        for (_, result) in &results {
            if let Err(e) = result {
                assert_eq!(*e, FlipError::Lost(Some(owner.clone())));
            }
        }
    }
}

/// The same race through real processes and real first starts.
/// Fails if minting the id or adopting stops being atomic across processes.
#[test]
fn racing_first_starts_of_two_sandboxes_have_one_winner() {
    for round in 0..30 {
        let v = volume(&format!("procs-{round}"));
        let roots: Vec<_> = (0..6).map(|n| v.fleet(&format!("fleet-{n}"))).collect();
        // Each spins until `go` exists, so all six reach the volume together.
        let go = v.base.join("go");
        let children: Vec<_> = roots
            .iter()
            .map(|root| {
                Command::new("sh")
                    .arg("-c")
                    .arg("while [ ! -e \"$1\" ]; do :; done; exec \"$2\" fleet-owner check")
                    .args(["sh", go.to_str().unwrap(), env!("CARGO_BIN_EXE_skein")])
                    .env("SKEIN_HOME", &v.home)
                    .env("SKEIN_FLEET_ROOT", root)
                    .env_remove("SKEIN_BOX")
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        fs::write(&go, "").unwrap();
        let codes: Vec<_> = children
            .into_iter()
            .map(|c| c.wait_with_output().unwrap().status.code())
            .collect();
        assert_eq!(
            codes.iter().filter(|c| **c == Some(0)).count(),
            1,
            "{codes:?}"
        );
        assert_eq!(
            codes
                .iter()
                .filter(|c| **c == Some(fence::FENCED_EXIT))
                .count(),
            5,
            "{codes:?}"
        );
    }
}

/// Fails if the fence refuses a volume that has no record, which would lock out every upgrade.
#[test]
fn a_volume_with_no_record_keeps_working_and_is_adopted_once() {
    let v = volume("upgrade");
    let a = v.fleet("fleet-a");
    assert!(read_owner(&v.home).unwrap().is_none());
    let out = v.skein(&a, &["repos"]);
    assert!(out.status.success(), "{}", said(&out));
    let first = v.owner();
    assert_eq!(first.fleet_id, id_of(&a));
    assert_eq!(first.epoch, 1);
    assert!(v.skein(&a, &["repos"]).status.success());
    assert_eq!(v.owner(), first, "a restart does not move the epoch");
}

/// Fails if a fleet that cannot record its id is refused instead of carrying on unowned.
#[test]
fn a_fleet_that_cannot_write_its_id_is_not_locked_out() {
    let v = volume("readonly");
    let a = v.fleet("fleet-a");
    // A directory where the id belongs: the id can be neither read nor linked into place.
    fs::create_dir(a.join(".skein/fleet-id")).unwrap();
    let out = v.skein(&a, &["repos"]);
    assert!(out.status.success(), "{}", said(&out));
    assert!(read_owner(&v.home).unwrap().is_none());
}

/// Fails if an id that is there and cannot be read is taken for no id: the owner is then told that
/// another fleet has its volume, and offered a take-over from itself.
#[test]
fn an_owner_that_cannot_read_its_id_is_not_another_fleet() {
    let v = volume("unread-id");
    let a = v.fleet("fleet-a");
    assert!(v.skein(&a, &["repos"]).status.success());
    let owner = v.owner();
    let id = a.join(".skein/fleet-id");
    let was = fs::read(&id).unwrap();
    // Not text, so it is there and no read of it is an id.
    fs::write(&id, [0xff, 0xfe]).unwrap();
    let out = v.skein(&a, &["repos"]);
    assert!(!out.status.success(), "{}", said(&out));
    assert!(said(&out).contains("own id at"), "{}", said(&out));
    assert!(!said(&out).contains("claim"), "{}", said(&out));
    assert!(!v
        .skein(&a, &["fleet-owner", "claim", &owner.fleet_id])
        .status
        .success());
    assert_eq!(v.owner(), owner);
    fs::write(&id, was).unwrap();
    assert!(v.skein(&a, &["repos"]).status.success());
}

/// Fails if a box can adopt: what it sees at `$SKEIN_HOME` is its own cover, not the volume.
#[test]
fn a_box_never_adopts() {
    let v = volume("box");
    let a = v.fleet("fleet-a");
    let out = Command::new(env!("CARGO_BIN_EXE_skein"))
        .arg("repos")
        .env("SKEIN_HOME", &v.home)
        .env("SKEIN_FLEET_ROOT", &a)
        .env("SKEIN_BOX", "thing-x")
        .current_dir(&v.base)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", said(&out));
    assert!(read_owner(&v.home).unwrap().is_none());
    assert!(!a.join(".skein/fleet-id").exists());
}

/// Fails if `doctor`, `repoint`, `migrate` or `fleet-owner` go back behind the gate.
#[test]
fn a_fenced_fleet_can_still_run_the_repair_commands() {
    let v = volume("repair");
    let (a, b) = (v.fleet("fleet-a"), v.fleet("fleet-b"));
    assert!(passes(&v, &a));
    let refused = said(&v.skein(&b, &["repos"]));
    assert!(refused.contains("does not own"), "control: {refused}");
    // Before `repoint` below, which writes by design.
    let before = manifest(&v.home);
    let doctor = said(&v.skein(&b, &["doctor"]));
    assert_eq!(
        manifest(&v.home),
        before,
        "a fenced doctor wrote to the volume"
    );

    for args in [
        &["doctor"][..],
        &["repoint"],
        &["migrate", "plan"],
        &["fleet-owner"],
    ] {
        let text = said(&v.skein(&b, args));
        assert!(
            !text.contains("does not own"),
            "{args:?} was refused: {text}"
        );
    }
    assert!(doctor.contains("FENCED"), "{doctor}");
    assert!(doctor.contains(&id_of(&a)), "{doctor}");
}

/// **`skein doctor` names each health check it prints by the label the cockpit shows for it**, so
/// the word a person reads in the banner is the word they find in doctor.
///
/// This runs doctor on a fleet that owns its volume and reads its lines. Fails if doctor leaves out
/// a check the report has, or prints a name of its own instead of the report's.
#[test]
fn doctor_names_its_health_checks_by_the_reports_labels() {
    let v = volume("doctor-labels");
    let a = v.fleet("fleet-a");
    assert!(passes(&v, &a));
    let out = Command::new(env!("CARGO_BIN_EXE_skein"))
        .arg("doctor")
        .env("SKEIN_HOME", &v.home)
        .env("SKEIN_FLEET_ROOT", &a)
        .env("SKEIN_WARDEN", common::NO_WARDEN)
        .env("SKEIN_GITHUB_API", common::NO_GITHUB)
        .env("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .env("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .env_remove("SKEIN_BOX")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .current_dir(&v.base)
        .output()
        .unwrap();
    let text = said(&out);
    // The colour codes out, so a line reads as it does on a terminal: a mark, then the name.
    let plain = text
        .split('\x1b')
        .enumerate()
        .map(|(i, part)| match i {
            0 => part,
            _ => part.split_once('m').map_or(part, |(_, rest)| rest),
        })
        .collect::<String>();
    let names: Vec<&str> = plain
        .lines()
        .filter_map(|l| {
            let mut words = l.splitn(2, ' ');
            let mark = words.next()?;
            ["✓", "✗", "!"].contains(&mark).then_some(words.next()?)
        })
        .collect();
    for skein::health::Answer { key, label, .. } in skein::health::all_checks() {
        assert!(
            names
                .iter()
                .any(|n| n.starts_with(&format!("{label:<13} "))),
            "doctor printed no line named {label:?}, the report's label for {key}: {plain}"
        );
    }
}

/// **A host with no GitHub token of its own is stated, not warned about** (owner, 2026-12-21).
/// That token feeds reports only — the token-expiry check the identities page shows — and boxes
/// push with their identity's App or tokens either way, so doctor's `github token` line carries the
/// informational `·`, says what the token is for, and sends nobody to `gh auth login`. The fleet
/// here has no token anywhere: none exported, none stored, and a `gh` with no login.
///
/// Fails if the line goes back on the `!` or the `✓` mark, or its advice to log `gh` in comes back.
#[test]
fn doctor_states_a_host_with_no_github_token_as_information() {
    let v = volume("doctor-no-token");
    let a = v.fleet("fleet-a");
    assert!(passes(&v, &a));
    let bin = v.base.join("bin");
    fs::create_dir_all(&bin).unwrap();
    common::write_executable(bin.join("gh"), "#!/bin/sh\nexit 1\n");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new(env!("CARGO_BIN_EXE_skein"))
        .arg("doctor")
        .env("PATH", path)
        .env("SKEIN_HOME", &v.home)
        .env("SKEIN_FLEET_ROOT", &a)
        .env("SKEIN_WARDEN", common::NO_WARDEN)
        .env("SKEIN_GITHUB_API", common::NO_GITHUB)
        .env("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .env("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .env_remove("SKEIN_BOX")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .current_dir(&v.base)
        .output()
        .unwrap();
    let plain = said(&out)
        .split('\x1b')
        .enumerate()
        .map(|(i, part)| match i {
            0 => part,
            _ => part.split_once('m').map_or(part, |(_, rest)| rest),
        })
        .collect::<String>();
    let line = plain
        .lines()
        .find(|l| l.split_whitespace().nth(1) == Some("github") && l.contains("github token"))
        .unwrap_or_else(|| panic!("doctor printed no github token line: {plain}"));
    assert!(line.starts_with("· github token  none"), "{line}");
    assert!(line.contains("only feeds reports"), "{line}");
    assert!(line.contains("token-expiry check"), "{line}");
    assert!(!plain.contains("gh auth login"), "{plain}");
}

/// Fails if a lost id strands the owner, or if the claim is not checked against the real owner.
#[test]
fn a_fleet_that_lost_its_id_recovers_with_the_line_it_is_given() {
    let v = volume("rebuild");
    let old = v.fleet("old");
    assert!(passes(&v, &old));
    let gone = id_of(&old);
    let rebuilt = v.fleet("rebuilt");

    let text = said(&v.skein(&rebuilt, &["repos"]));
    assert!(
        text.contains(&format!("fleet-owner claim {gone}")),
        "{text}"
    );

    let wrong = v.skein(&rebuilt, &["fleet-owner", "claim", "fleet-wrong"]);
    assert!(!wrong.status.success(), "{}", said(&wrong));
    assert_eq!(v.owner().fleet_id, gone, "a wrong id changes nothing");

    let out = v.skein(&rebuilt, &["fleet-owner", "claim", &gone]);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(v.owner().fleet_id, id_of(&rebuilt));
    assert_eq!(v.owner().epoch, 2);
    assert!(passes(&v, &rebuilt));
    assert!(
        !passes(&v, &old),
        "the old fleet is fenced if it comes back"
    );
}

/// Fails if a receive-mode sandbox can adopt: it would take a live fleet's volume from it.
#[test]
fn a_sandbox_in_receive_mode_never_adopts_and_runs_once_it_is_the_owner() {
    let v = volume("receive");
    let new = v.fleet("new");
    fs::write(new.join(".skein/receive-mode"), "").unwrap();
    fs::write(new.join(".skein/fleet-id"), "fleet-new\n").unwrap();

    assert!(!passes(&v, &new));
    assert!(read_owner(&v.home).unwrap().is_none(), "it adopted");

    fence::flip(&v.home, None, "fleet-new", "mac").unwrap();
    assert!(passes(&v, &new));
    assert!(!new.join(".skein/receive-mode").exists());
}

/// What `bootstrap.sh` needs beyond the machine's own tools: a build that installs the real CLI.
fn bootstrap_stubs(v: &Volume, root: &Path) -> (PathBuf, PathBuf) {
    let bin = v.base.join("stubs");
    let log = v.base.join("stubs.log");
    fs::create_dir_all(&bin).unwrap();
    let release = root.join(".skein/src/target/release");
    let stubs = [
        (
            "git",
            "case \"$*\" in *rev-parse*) echo deadbee ;; esac\nexit 0".to_string(),
        ),
        (
            "cargo",
            format!(
                "case \"$*\" in *--version*) exit 0 ;; esac\nmkdir -p {r}\ncat {real} > {r}/skein\n\
                 chmod 755 {r}/skein\nprintf 'ELF' > {r}/skein-server\nmkdir -p {s}\n\
                 cat {doorway} > {s}/server-doorway.py\nexit 0",
                r = release.display(),
                s = root.join(".skein/src/src").display(),
                doorway = concat!(env!("CARGO_MANIFEST_DIR"), "/src/server-doorway.py"),
                real = env!("CARGO_BIN_EXE_skein"),
            ),
        ),
        ("tmux", "exit 1".to_string()),
        ("nproc", "echo 2".to_string()),
    ];
    for (name, body) in stubs {
        let at = bin.join(name);
        crate::common::write_executable(
            &at,
            format!(
                "#!/bin/sh\nprintf '{name} %s\\n' \"$*\" >> {}\n{body}\n",
                log.display()
            ),
        );
    }
    (bin, log)
}

fn bootstrap(v: &Volume, root: &Path, bin: &Path, receive: bool) -> Output {
    let meminfo = v.base.join("meminfo");
    fs::write(&meminfo, "MemTotal:        4194304 kB\n").unwrap();
    let cpuinfo = v.base.join("cpuinfo");
    fs::write(&cpuinfo, "processor\t: 0\nprocessor\t: 1\n").unwrap();
    let mut command = Command::new("bash");
    command
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/bootstrap.sh"))
        .current_dir(&v.base)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env_remove("BASH_ENV")
        .env_remove("SKEIN_BOX")
        .env_remove("SKEIN_BOOTSTRAP_STOP_AFTER")
        .env("SKEIN_MEMINFO", &meminfo)
        .env("SKEIN_CPUINFO", &cpuinfo)
        .env("SKEIN_FLEET_MEMORY", "4g")
        .env("SKEIN_FLEET_CPUS", "2")
        .env("SKEIN_HOME", &v.home)
        .env("SKEIN_FLEET_ROOT", root);
    if receive {
        command.env("SKEIN_BOOTSTRAP_RECEIVE", "1");
    }
    command.output().unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Fails if the receive check moves after the door, or if the install writes to the volume.
#[test]
fn a_receive_install_leaves_the_volume_alone_and_opens_no_door() {
    let v = volume("bootstrap-receive");
    let root = v.base.join("new");
    fs::create_dir_all(&root).unwrap();
    let (bin, log) = bootstrap_stubs(&v, &root);
    let before = listing(&v.home);

    let out = bootstrap(&v, &root, &bin, true);
    assert!(out.status.success(), "{}", said(&out));
    let ran = fs::read_to_string(&log).unwrap();
    assert!(ran.contains("cargo build"), "the build ran: {ran}");
    assert!(root.join(".skein/skein").exists(), "the CLI is installed");
    assert_eq!(listing(&v.home), before, "the volume was written");
    assert!(!root.join(".skein/start-door.sh").exists());
    assert!(!ran.contains("tmux"), "the door was approached: {ran}");

    // A plain run of the same file afterwards is still a receive install.
    let again = bootstrap(&v, &root, &bin, false);
    assert!(again.status.success(), "{}", said(&again));
    assert_eq!(listing(&v.home), before, "the second run wrote the volume");
    assert!(!root.join(".skein/start-door.sh").exists());
}

/// Fails if a fenced install writes the fleet kit, or stops short of the door again.
#[test]
fn a_fenced_install_goes_on_to_the_door_and_leaves_the_volume_alone() {
    let v = volume("bootstrap-fenced");
    let old = v.fleet("old");
    assert!(passes(&v, &old));
    let root = v.base.join("rebuilt");
    fs::create_dir_all(&root).unwrap();
    let (bin, log) = bootstrap_stubs(&v, &root);
    let before = manifest(&v.home);

    let out = bootstrap(&v, &root, &bin, false);
    let text = said(&out);
    assert!(
        text.contains(&format!("fleet-owner claim {}", id_of(&old))),
        "{text}"
    );
    let ran = fs::read_to_string(&log).unwrap();
    assert!(ran.contains("tmux"), "the door was not opened: {ran}");
    assert!(root.join(".skein/start-door.sh").exists());
    assert!(root.join(".skein/private/fenced").exists(), "log not held");
    assert_eq!(manifest(&v.home), before, "the install wrote to the volume");
}

/// Every path under `dir` with its type, size, mtime and content.
fn manifest(dir: &Path) -> Vec<String> {
    use std::hash::{Hash, Hasher};
    use std::os::unix::fs::MetadataExt;
    fn walk(dir: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap().map(|e| e.unwrap()) {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let body = if meta.is_file() {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                fs::read(&path).unwrap().hash(&mut hasher);
                hasher.finish().to_string()
            } else if meta.is_symlink() {
                fs::read_link(&path).unwrap().display().to_string()
            } else {
                String::new()
            };
            out.push(format!(
                "{} {:o} {} {}.{} {body}",
                path.display(),
                meta.mode(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec()
            ));
            if meta.is_dir() {
                walk(&path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

const TOKEN: &str = "skein-test-fence-token";

/// A real doorway holding a port, with the real server behind it.
struct Door {
    child: std::process::Child,
    port: u16,
    root: PathBuf,
}

impl Drop for Door {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = Command::new("tmux")
            .arg("-S")
            .arg(self.root.join(".skein/private/server.tmux"))
            .arg("kill-server")
            .stderr(std::process::Stdio::null())
            .status();
    }
}

fn door(v: &Volume, root: &Path) -> Door {
    let dot = root.join(".skein");
    let doorway = dot.join("server-doorway.py");
    fs::write(
        &doorway,
        fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/server-doorway.py"
        ))
        .unwrap(),
    )
    .unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let port_arg = port.to_string();
    let child = common::skein_server_behind("python3", [doorway.as_os_str(), port_arg.as_ref()])
        .arg(dot.join("server.door"))
        .env("SKEIN_HOME", &v.home)
        .env("SKEIN_FLEET_ROOT", root)
        .env("SKEIN_SERVER_PORT", port.to_string())
        .env("SKEIN_GITHUB_API", "http://127.0.0.1:1")
        .env("GH_TOKEN", "skein-test-fence-gh")
        .env("TMUX_TMPDIR", &v.base)
        .env_remove("GITHUB_TOKEN")
        .env_remove("SKEIN_BOX")
        .env_remove("SKEIN_IN_BOX")
        .env_remove("SKEIN_LISTEN_INHERITED_ONLY")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .current_dir(&v.base)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let door = Door {
        child,
        port,
        root: root.to_path_buf(),
    };
    for _ in 0..200 {
        // A 503 is a server that is still starting (SKEIN-2120).
        let (status, _) = http(door.port, "GET", "/api/fleet/owner", Some(TOKEN), "");
        if status != 0 && status != 503 {
            return door;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the server never answered");
}

/// One plain HTTP request. Status 0 means the connection failed.
fn http(port: u16, method: &str, path: &str, token: Option<&str>, body: &str) -> (u16, String) {
    use std::io::{Read, Write};
    let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
        return (0, String::new());
    };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let auth = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{auth}\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return (0, String::new());
    }
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_string();
    (status, body)
}

/// A volume owned by one fleet, with the files a real one holds, and a second fleet beside it.
fn fenced_fixture(tag: &str, with_token: bool) -> (Volume, PathBuf, PathBuf) {
    let v = volume(tag);
    fs::write(v.home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    fs::write(v.home.join("repos.json"), "[]").unwrap();
    if with_token {
        fs::create_dir_all(v.home.join("private")).unwrap();
        fs::write(v.home.join("private/api-token"), TOKEN).unwrap();
    }
    let (a, b) = (v.fleet("fleet-a"), v.fleet("fleet-b"));
    assert!(passes(&v, &a));
    (v, a, b)
}

fn offer(owner: &Owner) -> String {
    format!(
        r#"{{"fleet_id":"{}","epoch":{}}}"#,
        owner.fleet_id, owner.epoch
    )
}

/// Fails if a fenced server runs any of the normal startup or ticks, or serves a normal route.
#[test]
fn a_fenced_server_shows_the_owner_and_writes_nothing_to_the_volume() {
    if !have("python3") {
        skip("the take-over tests run the real doorway, which is python3");
        return;
    }
    let (v, a, b) = fenced_fixture("server-quiet", true);
    let before = manifest(&v.home);
    let owner = v.owner();
    let d = door(&v, &b);

    let (status, body) = http(d.port, "GET", "/api/fleet/owner", Some(TOKEN), "");
    assert_eq!(status, 200, "{body}");
    let seen: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(seen["fenced"], true, "{body}");
    assert_eq!(seen["owner"]["fleet_id"], id_of(&a), "{body}");
    assert_eq!(seen["owner"]["machine"], owner.machine, "{body}");
    assert_eq!(seen["owner"]["epoch"], owner.epoch, "{body}");
    assert!(seen["claim"]
        .as_str()
        .unwrap()
        .contains("fleet-owner claim"));

    for page in ["/", "/vendor/fence.js"] {
        assert_eq!(http(d.port, "GET", page, Some(TOKEN), "").0, 200, "{page}");
    }
    let (status, body) = http(d.port, "GET", "/api/health", Some(TOKEN), "");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"fenced\":true"), "{body}");
    for (method, path) in [
        ("GET", "/api/boxes"),
        ("GET", "/api/usage"),
        ("GET", "/api/settings"),
        ("POST", "/api/settings"),
        ("POST", "/api/boxes/thing-x/create"),
        ("POST", "/api/boxes/thing-x/restart"),
        ("POST", "/api/repos"),
    ] {
        let (status, body) = http(d.port, method, path, Some(TOKEN), "{}");
        assert_eq!(status, 409, "{method} {path}: {body}");
    }
    // Past five seconds, the shortest background tick a normal server has run.
    std::thread::sleep(std::time::Duration::from_secs(7));
    assert_eq!(
        manifest(&v.home),
        before,
        "a fenced server wrote to the volume"
    );
    assert_eq!(v.owner(), owner, "nothing took the volume over by itself");
}

/// Fails if a fenced server mints a token on a volume that has none.
#[test]
fn a_fenced_server_never_mints_a_token_on_the_volume() {
    if !have("python3") {
        skip("the take-over tests run the real doorway, which is python3");
        return;
    }
    let (v, _a, b) = fenced_fixture("server-token", false);
    let before = manifest(&v.home);
    let d = door(&v, &b);
    let (status, _) = http(
        d.port,
        "GET",
        "/api/fleet/owner",
        Some("skein-test-wrong"),
        "",
    );
    drop(d);
    assert_eq!(status, 401);
    assert_eq!(
        manifest(&v.home),
        before,
        "a token was written to the volume"
    );
}

/// Fails if the take-over route loses the token gate.
#[test]
fn a_take_over_without_the_token_is_refused() {
    if !have("python3") {
        skip("the take-over tests run the real doorway, which is python3");
        return;
    }
    let (v, _a, b) = fenced_fixture("server-auth", true);
    let owner = v.owner();
    let d = door(&v, &b);
    let (status, _) = http(d.port, "POST", "/api/fleet/take-over", None, &offer(&owner));
    assert_eq!(status, 401);
    let (status, _) = http(
        d.port,
        "POST",
        "/api/fleet/take-over",
        Some("skein-test-wrong"),
        &offer(&owner),
    );
    assert_eq!(status, 401);
    assert_eq!(v.owner(), owner);
}

/// Fails if the route stops comparing the owner the page was shown with the owner now.
#[test]
fn a_take_over_from_a_stale_page_is_refused() {
    if !have("python3") {
        skip("the take-over tests run the real doorway, which is python3");
        return;
    }
    let (v, _a, b) = fenced_fixture("server-stale", true);
    let shown = v.owner();
    let d = door(&v, &b);
    let newer = fence::flip(&v.home, Some(&shown), "fleet-newer", "mac").unwrap();

    let (status, body) = http(
        d.port,
        "POST",
        "/api/fleet/take-over",
        Some(TOKEN),
        &offer(&shown),
    );
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("\"code\":\"stale\""), "{body}");
    assert!(body.contains("fleet-newer"), "names the new owner: {body}");
    assert_eq!(v.owner(), newer, "a stale page took the volume");
}

/// Fails if a take-over does not flip, or the server does not come back as a normal one.
#[test]
fn a_take_over_leaves_one_owner_and_boxes_can_start() {
    if !have("python3") {
        skip("the take-over tests run the real doorway, which is python3");
        return;
    }
    let _guard = env_lock();
    let (v, a, b) = fenced_fixture("server-take", true);
    let shown = v.owner();
    let d = door(&v, &b);
    let (status, body) = http(
        d.port,
        "POST",
        "/api/fleet/take-over",
        Some(TOKEN),
        &offer(&shown),
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"restarting\":true"), "{body}");

    let mut normal = false;
    for _ in 0..200 {
        let (status, body) = http(d.port, "GET", "/api/health", Some(TOKEN), "");
        if status == 200 && !body.contains("\"fenced\":true") {
            normal = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(normal, "the cockpit did not come back as a normal server");
    let (_, body) = http(d.port, "GET", "/api/fleet/owner", Some(TOKEN), "");
    assert!(body.contains("\"fenced\":false"), "{body}");
    assert_eq!(v.owner().fleet_id, id_of(&b));
    assert_eq!(v.owner().epoch, shown.epoch + 1);
    assert!(passes(&v, &b));
    assert!(!passes(&v, &a), "the old fleet is refused");
    assert!(
        !b.join(".skein/private/fenced").exists(),
        "the log is still held"
    );
    drop(d);

    let _seam =
        skein::place::seam::install(Box::new(|_: &[String]| Some(vec!["false".to_string()])));
    let mut env = env_pins();
    env.set("SKEIN_HOME", &v.home);
    env.set("SKEIN_FLEET_ROOT", &b);
    env.unset("SKEIN_BOX");
    let why = skein::fleet::start_box(
        &skein::util::Name::new("thing-x").unwrap(),
        &repo(&v.home),
        "main",
        "true",
        skein::place::Purpose::Manual,
    )
    .expect_err("the stand-in fails every command");
    assert!(!why.contains("does not own"), "{why}");
    assert!(v.home.join("starts/thing-x.err").exists(), "{why}");
}

/// The owner record's neighbour, read the way the take-over page reads it.
fn seen(home: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&fs::read(home.join("fleet-owner.seen")).ok()?).ok()
}

/// Poll `f` every 100 ms for up to `secs`; how long it took, or `None`.
fn within(secs: u64, mut f: impl FnMut() -> bool) -> Option<std::time::Duration> {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(secs) {
        if f() {
            return Some(start.elapsed());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    None
}

fn owner_page(port: u16) -> serde_json::Value {
    let (status, body) = http(port, "GET", "/api/fleet/owner", Some(TOKEN), "");
    assert_eq!(status, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

/// **A running owner that is taken over stops within seconds, and then writes nothing**
/// (SKEIN-1624). Ownership used to be asked only at a start, so a server taken over kept running
/// and writing until somebody restarted it.
///
/// The take-over is the CLI's, run as the other fleet, which is the same `flip` the button does; the
/// running server takes nothing, it only notices. Its beat is asserted present first, so the
/// volume standing still afterwards is the server having stopped, not one that never wrote.
///
/// Fails if the running server stops checking (it never comes back fenced), checks without stopping
/// (the beat goes on changing the volume), or stops without saying on its own page that it did.
#[test]
fn a_running_owner_that_is_taken_over_stops_within_seconds() {
    if !have("python3") {
        skip("the take-over tests run the real doorway, which is python3");
        return;
    }
    let (v, a, b) = fenced_fixture("running-taken", true);
    let was = v.owner();
    let d = door(&v, &a);
    assert!(
        within(10, || seen(&v.home).is_some_and(|s| s["fleet_id"]
            == id_of(&a)
            && s["epoch"] == was.epoch))
        .is_some(),
        "the running owner never said it was there: {:?}",
        seen(&v.home)
    );

    let out = v.skein(&b, &["fleet-owner", "claim", &id_of(&a)]);
    assert!(out.status.success(), "{}", said(&out));
    let took = within(20, || {
        let (status, body) = http(d.port, "GET", "/api/health", Some(TOKEN), "");
        status == 200 && body.contains("\"fenced\":true")
    });
    let took = took.expect("the server that was taken over went on running as the owner");
    assert!(
        took <= std::time::Duration::from_secs(15),
        "it stopped, but only after {took:?}"
    );

    let before = manifest(&v.home);
    std::thread::sleep(std::time::Duration::from_secs(7));
    assert_eq!(
        manifest(&v.home),
        before,
        "the server that was taken over still writes to the volume"
    );
    let page = owner_page(d.port);
    assert_eq!(page["owner"]["fleet_id"], id_of(&b), "{page}");
    assert!(
        page["stepped_back_at"].as_u64().is_some(),
        "its page does not say this machine stopped by itself: {page}"
    );
    assert!(
        page["heard_secs_ago"].is_null(),
        "the new owner never ran, so it has never been heard from: {page}"
    );
    assert_eq!(v.owner().fleet_id, id_of(&b), "nothing took it back");
}

/// **The take-over page says when the owner was last heard from** (SKEIN-1624), from the beat a
/// running owner writes and nothing else.
///
/// Fails if the page's age is not the beat's (a running owner must read as seconds, a beat ten
/// minutes old as ten minutes), or if a beat is read for an ownership it was not written under: a
/// server taken over may write one last beat in the moment after, and that must not make the new
/// owner look alive.
#[test]
fn the_take_over_page_says_when_the_owner_was_last_heard_from() {
    if !have("python3") {
        skip("the take-over tests run the real doorway, which is python3");
        return;
    }
    let (v, a, b) = fenced_fixture("last-heard", true);
    let owner = v.owner();
    let running = door(&v, &a);
    let fenced = door(&v, &b);
    assert!(
        within(10, || owner_page(fenced.port)["heard_secs_ago"]
            .as_u64()
            .is_some_and(|secs| secs <= 10))
        .is_some(),
        "a running owner is not heard from: {}",
        owner_page(fenced.port)
    );
    assert!(owner_page(fenced.port)["stepped_back_at"].is_null());
    drop(running);

    let old = |secs_ago: u64, epoch: u64| {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - secs_ago;
        fs::write(
            v.home.join("fleet-owner.seen"),
            format!(
                r#"{{"fleet_id":"{}","epoch":{epoch},"at":{at}}}"#,
                owner.fleet_id
            ),
        )
        .unwrap();
    };
    old(600, owner.epoch);
    let heard = owner_page(fenced.port)["heard_secs_ago"].as_u64();
    assert!(
        heard.is_some_and(|secs| (600..=605).contains(&secs)),
        "a beat ten minutes old read as {heard:?} seconds"
    );

    let newer = fence::flip(&v.home, Some(&owner), "fleet-newer", "mac").unwrap();
    old(1, owner.epoch);
    let page = owner_page(fenced.port);
    assert_eq!(page["owner"]["fleet_id"], newer.fleet_id, "{page}");
    assert!(
        page["heard_secs_ago"].is_null(),
        "the old owner's beat was read as the new owner's: {page}"
    );
}

/// Fails if receive mode starts serving: its door stays closed.
#[test]
fn a_server_in_receive_mode_does_not_serve() {
    let (v, _a, b) = fenced_fixture("server-receive", true);
    fs::write(b.join(".skein/receive-mode"), "").unwrap();
    let before = manifest(&v.home);
    let mut server = common::skein_server()
        .env("SKEIN_HOME", &v.home)
        .env("SKEIN_FLEET_ROOT", &b)
        .env("SKEIN_ADDR", "127.0.0.1:0")
        .env_remove("SKEIN_BOX")
        .env_remove("SKEIN_LISTEN_INHERITED_ONLY")
        .current_dir(&v.base)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut ended = None;
    for _ in 0..100 {
        ended = server.try_wait().unwrap();
        if ended.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if ended.is_none() {
        let _ = server.kill();
        let _ = server.wait();
    }
    assert!(
        ended.is_some_and(|status| !status.success()),
        "it went on to serve"
    );
    assert_eq!(manifest(&v.home), before);
}

/// Fails if the log reader keeps writing to the volume while the hold exists.
#[test]
fn the_server_log_is_not_written_while_it_is_held() {
    let v = volume("log-hold");
    let hold = v.base.join("fenced");
    let log = v.home.join("server.log");
    let script = format!(
        "{}\nSKEIN_LOG_HOLD='{}' skein_logged '{}' 1000 sh -c 'echo line'; sleep 0.2",
        include_str!("../src/door.sh"),
        hold.display(),
        log.display()
    );
    fs::write(&hold, "").unwrap();
    assert!(Command::new("bash")
        .arg("-c")
        .arg(&script)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!log.exists(), "the held log was written");
    fs::remove_file(&hold).unwrap();
    assert!(Command::new("bash")
        .arg("-c")
        .arg(&script)
        .output()
        .unwrap()
        .status
        .success());
    assert!(fs::read_to_string(&log).unwrap().contains("line"));
}

/// **The name a person gives a machine is the name another machine's take-over page shows**
/// (SKEIN-1714). The owner record used to carry the sandbox's hostname, which is the sandbox's name
/// and not the Mac's.
///
/// What fails it: `machine_name` not reading `machine-name` — fleet b's claim says the sandbox's
/// hostname, not `mini-01`; `name_machine` not claiming again when it owns the volume — the owner
/// still says the hostname a adopted with; `name_machine` claiming when fenced — fleet b's naming
/// takes the volume from a; a name with a space let through — the owner record would carry what
/// a claim cannot parse.
#[test]
fn a_named_machine_is_the_name_another_fleet_is_shown() {
    let _guard = env_lock();
    let v = volume("named");
    let (a, b) = (v.fleet("fleet-a"), v.fleet("fleet-b"));
    assert!(passes(&v, &a));
    let adopted = v.owner();
    assert_ne!(
        adopted.machine, "mac-studio",
        "the fixture's hostname is the name"
    );
    let mut env = env_pins();
    env.set("SKEIN_HOME", &v.home);
    env.unset("SKEIN_BOX");

    env.set("SKEIN_FLEET_ROOT", &a);
    let why = fence::name_machine(&v.home, "Mac Studio").expect_err("a space is refused");
    assert!(why.contains("no spaces"), "{why}");
    assert_eq!(v.owner(), adopted, "a refused name changed the owner");
    let now = fence::name_machine(&v.home, "mac-studio").expect("a is named");
    let owner = v.owner();
    assert_eq!(now.as_ref(), Some(&owner));
    assert_eq!(
        (owner.fleet_id.as_str(), owner.epoch, owner.machine.as_str()),
        (adopted.fleet_id.as_str(), adopted.epoch + 1, "mac-studio"),
    );
    assert_eq!(fence::machine_here().name.as_deref(), Some("mac-studio"));
    assert!(
        passes(&v, &a),
        "the owner is still the owner under its new name"
    );
    let out = v.skein(&b, &["fleet-owner"]);
    assert!(said(&out).contains("on mac-studio"), "{}", said(&out));

    env.set("SKEIN_FLEET_ROOT", &b);
    fence::name_machine(&v.home, "mini-01").expect("b is named");
    assert_eq!(v.owner(), owner, "naming a fenced fleet took the volume");
    let out = v.skein(&b, &["fleet-owner", "claim", &owner.fleet_id]);
    assert!(out.status.success(), "{}", said(&out));
    let taken = v.owner();
    assert_eq!(
        (taken.fleet_id.as_str(), taken.machine.as_str()),
        (id_of(&b).as_str(), "mini-01")
    );
    let out = v.skein(&a, &["fleet-owner"]);
    assert!(said(&out).contains("on mini-01"), "{}", said(&out));
}

/// **A machine is named over the cockpit's route, and a fenced fleet's page then shows that name**
/// (SKEIN-1714): `POST /api/fleet/machine` on the owner, `GET /api/fleet/owner` on the other.
///
/// What fails it: the route not registered — the POST is a 404; the refusal not a 400 — a name
/// with a space reads as saved; `GET /api/fleet/machine` not reading what was stored — its `name`
/// is null; the claim not made again — fleet b's banner names the hostname.
#[test]
fn a_machine_named_over_http_is_the_name_a_fenced_page_shows() {
    if !have("python3") {
        skip("the take-over tests run the real doorway, which is python3");
        return;
    }
    let _guard = env_lock();
    let (v, a, b) = fenced_fixture("server-named", true);
    let d = door(&v, &a);
    let (status, body) = http(d.port, "GET", "/api/fleet/machine", Some(TOKEN), "");
    assert_eq!(status, 200, "{body}");
    let seen: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(seen["name"].is_null(), "{body}");
    assert!(seen["hostname"].is_string(), "{body}");

    let (status, body) = http(
        d.port,
        "POST",
        "/api/fleet/machine",
        Some(TOKEN),
        r#"{"name":"Mac Studio"}"#,
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("no spaces"), "{body}");
    let (status, body) = http(
        d.port,
        "POST",
        "/api/fleet/machine",
        Some(TOKEN),
        r#"{"name":"mac-studio"}"#,
    );
    assert_eq!(status, 200, "{body}");
    let (_, body) = http(d.port, "GET", "/api/fleet/machine", Some(TOKEN), "");
    let seen: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(seen["name"], "mac-studio", "{body}");
    assert_eq!(v.owner().machine, "mac-studio");
    drop(d);

    let d = door(&v, &b);
    let (status, body) = http(d.port, "GET", "/api/fleet/owner", Some(TOKEN), "");
    assert_eq!(status, 200, "{body}");
    let seen: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(seen["fenced"], true, "{body}");
    assert_eq!(seen["owner"]["machine"], "mac-studio", "{body}");
}

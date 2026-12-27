//! Saving every box's work to the host is its own act, and the properties that make it one.
//!
//! `fleet::archive_box` — the byte copy that is the whole of "your work is safe" — existed for a
//! long time as phase 1 of a resize, which then destroys the fleet. That is the only reason a
//! person could not simply save their work, and SKEIN-680 is the door: same copy, no destroy.
//!
//! **So these tests are about what a save does NOT do**, as much as what it does. The strong one
//! below asserts that the archive is really on the host, that it holds the box's work, and that the
//! box is *still running* afterwards — not that a message was printed. A save somebody presses
//! while agents are working must leave those agents working.
//!
//! Its own binary because it drives skein through process-wide environment and needs the fleet's
//! execution seam stood in for.
//!
//! **What a fleet-scope command runs is stood in for through `place::seam`, not through `$PATH`**
//! (SKEIN-592). There is no `sbx` hop in-fleet: the script runs on this machine, so a fake on
//! `$PATH` is bypassed and the real command runs against the real fleet. The stand-in here does not
//! fake the copy — it runs the actual `archive_script` against a fixture fleet root, with `sudo`
//! stood in for by a shim that execs its arguments, so what is asserted is a tar file that `tar`
//! itself wrote.

mod common;

use common::{env_lock, Scratch};
use std::path::{Path, PathBuf};

const FLEET: &str = "save-fleet";

/// A process standing in for a box's anchor — killed on every way out, including a panic.
///
/// A `sleep` is a faithful enough stand-in for the property under test: the question a save has to
/// answer is whether the thing holding the box is still there when the copy finishes, and the
/// cheapest honest way to ask it is to hold something and look afterwards. The `Drop` is not
/// tidiness — a test that panics between the spawn and the kill is exactly how this repository
/// accumulated processes that outlived their fixtures by hours (SKEIN-645).
struct Anchor(std::process::Child);

impl Anchor {
    fn spawn() -> Anchor {
        Anchor(
            std::process::Command::new("sleep")
                .arg("120")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("a stand-in anchor process"),
        )
    }
    /// Alive means **running**, not merely present, and the difference is what this check is for.
    ///
    /// It was `kill -0` first, and that could not fail: a child this process killed and has not
    /// reaped is a zombie, the pid still exists, and `kill -0` succeeds. Proved by writing the
    /// sabotage this test names — a save that kills the box's anchor before copying it — and
    /// watching the assertion pass. `/proc/<pid>/stat`'s state field is what tells the two apart.
    fn alive(&self) -> bool {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{}/stat", self.0.id())) else {
            return false;
        };
        // The comm field is parenthesised and may itself contain spaces and brackets, so the state
        // is the first field after the LAST `)`.
        stat.rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .is_some_and(|state| state != "Z")
    }
}

impl Drop for Anchor {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// **The stand-in for every fleet-scope command, and it really runs them.**
///
/// `archive_script` is the thing under test, so faking its output would leave nothing to assert:
/// the exclusions, the `rm -f` before the create and the `tar -C <box root>` are the difference
/// between an archive that holds the box and one that holds nothing. What is substituted is only
/// what a fixture cannot have — root — by putting a `sudo` that execs its arguments ahead of the
/// fixed PATH the real shell would use.
///
/// Every script is logged, including ones this fixture did not expect, because a command that
/// slipped past the stand-in would run for real and be invisible.
fn stand_in_for_fleet_commands(bin: &Path, log: PathBuf) -> skein::place::seam::Installed {
    let sudo = bin.join("sudo");
    std::fs::create_dir_all(bin).unwrap();
    crate::common::write_executable(&sudo, "#!/bin/sh\n[ \"$1\" != -n ] || shift\nexec \"$@\"\n");
    let bin = bin.to_path_buf();
    skein::place::seam::install(Box::new(move |argv: &[String]| {
        let script = argv.last().cloned().unwrap_or_default();
        Some(vec![
            "sh".to_string(),
            "-c".into(),
            format!(
                "printf 'ran %s\\n' {quoted} >> {log}\nPATH={bin}:$PATH\n{script}",
                quoted = shell_quote(&script),
                log = log.display(),
                bin = shell_quote(&bin.to_string_lossy()),
            ),
        ])
    }))
}

/// Single-quoted for `sh`, with embedded quotes closed and reopened — the scripts carry them.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A fleet with `boxes` in it: a checkout each, a placement record each, and a configured sandbox.
fn stage(what: &str, boxes: &[&str]) -> (Scratch, PathBuf, skein::place::seam::Installed) {
    let root = Scratch::boxes(&format!("skein-save-it-{what}"));
    let log = root.join("ran.log");
    std::env::set_var("SKEIN_HOME", root.join("skein"));
    std::env::set_var("SKEIN_FLEET_ROOT", root.join("boxes"));
    // The state root has to exist before the save runs, or `room_to_copy_out`'s `df` has nothing to
    // measure and it takes its "could not measure; continuing" arm — which would quietly skip the
    // real space check in every test in this file.
    std::fs::create_dir_all(root.join("skein").join("boxes")).unwrap();
    let stood_in = stand_in_for_fleet_commands(&root.join("bin"), log.clone());
    let mut config = skein::config::load_config();
    config.fleet_sandbox = FLEET.into();
    skein::config::save_config(&config).expect("configure the fleet");
    for name in boxes {
        let box_root = root.join("boxes").join(name);
        std::fs::create_dir_all(box_root.join("tree")).unwrap();
        std::fs::write(box_root.join("tree").join("work.txt"), b"unpushed\n").unwrap();
        skein::place::record_place(
            name,
            &skein::place::PlaceRecord {
                sandbox: FLEET.into(),
                ns_pid: std::process::id(),
                home: box_root.join("home").to_string_lossy().into_owned(),
                tree: box_root.join("tree").to_string_lossy().into_owned(),
                sock: box_root.join("session.sock").to_string_lossy().into_owned(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .expect("place the box");
    }
    (root, log, stood_in)
}

fn unstage() {
    std::env::remove_var("SKEIN_HOME");
    std::env::remove_var("SKEIN_FLEET_ROOT");
}

/// What `tar` says is inside an archive.
fn members(archive: &str) -> String {
    let out = std::process::Command::new("tar")
        .args(["-tf", archive])
        .output()
        .expect("list the archive");
    assert!(
        out.status.success(),
        "tar could not read {archive}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// **The strong one: the work is on the host and the box is still running.**
///
/// Both halves are the act. A save that copies nothing is a lie about where somebody's work is; a
/// save that stops a box to copy it is a checkpoint inside a lifecycle operation, which is the
/// shape the owner declined twice (SKEIN-680). Asserted against the archive `tar` actually wrote
/// and against the process still holding the box, never against a message.
///
/// **What would make this fail**, and each was made and watched:
///   * making the save copy nothing — replacing the `archive_box` call with `Ok(box_archive(…))`,
///     so the report names a path with no file at it. Fired "the archive is not on the host".
///   * making the save stop the box — killing the anchor before the copy. Fired "the box was
///     stopped by a save".
#[test]
fn saving_every_box_puts_its_work_on_the_host_and_leaves_the_boxes_running() {
    let _env = env_lock();
    let (root, log, _stood_in) = stage("all", &["web-main", "api-worker"]);
    // A box is running: something holds it, and its pid is in the box root the way a live box's is.
    let anchor = Anchor::spawn();
    std::fs::write(
        root.join("boxes").join("web-main").join("anchor.pid"),
        format!("{}\n", anchor.0.id()),
    )
    .unwrap();

    let saved = skein::fleet::save_boxes(&[]).expect("a save with a readable census and room");
    let ran = std::fs::read_to_string(&log).unwrap_or_default();
    unstage();

    assert_eq!(
        saved.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        vec!["api-worker", "web-main"],
        "a save reports every box in the census, in the order the census gives them"
    );
    for one in &saved {
        assert!(
            one.error.is_empty(),
            "{} was not copied out: {}",
            one.name,
            one.error
        );
        assert!(
            Path::new(&one.archive).is_file(),
            "the archive is not on the host — {} names {} and there is no file there",
            one.name,
            one.archive
        );
        // Not merely a file: the box's uncommitted work has to be inside it, or the save has
        // produced something the size of nothing and reported a path.
        let inside = members(&one.archive);
        assert!(
            inside.contains("./tree/work.txt"),
            "{}'s archive does not hold its checkout:\n{inside}",
            one.name
        );
        // The one exclusion that matters: `anchor.pid` names a process in a sandbox that will not
        // exist, and a box restored claiming an anchor that was never there is worse than one that
        // knows it has none.
        assert!(
            !inside.contains("anchor.pid"),
            "{}'s archive carries the anchor pid:\n{inside}",
            one.name
        );
        // Where it went, and how to bring it back — the second is what makes the copy a two-way
        // street rather than a one-way one.
        assert!(
            one.restore.contains(&one.archive)
                && one.restore.contains(&format!("/boxes/{}", one.name)),
            "{}'s restore line names neither the archive nor the box root: {}",
            one.name,
            one.restore
        );
    }

    // **Nothing was stopped.** The box's anchor is still the process it was.
    assert!(
        anchor.alive(),
        "the box was stopped by a save — a save must be pressable while agents are working"
    );
    // **Nothing was destroyed.** The checkout is still in the sandbox, which is what makes this a
    // copy: the archive is a second place the work lives, not the only one.
    let still = root
        .join("boxes")
        .join("web-main")
        .join("tree")
        .join("work.txt");
    assert_eq!(
        std::fs::read_to_string(&still).unwrap_or_default(),
        "unpushed\n",
        "a save moved the work instead of copying it: {}",
        still.display()
    );
    // And it asked the sandbox for nothing destructive. The transcript is every fleet-scope script
    // that ran, including any this fixture did not expect.
    for forbidden in ["rm -rf", "sbx rm", "kill", "tmux kill"] {
        assert!(
            !ran.contains(forbidden),
            "a save ran something that stops or destroys ({forbidden}):\n{ran}"
        );
    }
}

/// **One box failing does not lose the report, and does not lose the other boxes** (SKEIN-680).
///
/// This is where a save differs from a resize. A resize aborts on the first box it cannot read,
/// because what follows is a destroy and a partial copy is lost work. Nothing is destroyed here, so
/// stopping would leave every remaining box uncopied for no gain — and the box that failed has to
/// be named, because it is the one whose work is still only inside the sandbox.
///
/// The failure is arranged the way a real one arrives: the archive's own state directory cannot be
/// made, so `archive_script` aborts at its first line under `set -e`.
///
/// **What would make this fail**: reporting in aggregate, or aborting the run at the first failure.
/// Proved by turning the per-box `Err` arm into an early `return Err(why)`, which fired "a save
/// that lost one box lost the report for all of them".
#[test]
fn a_save_that_loses_one_box_still_saves_the_rest_and_names_the_one_it_lost() {
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("partial", &["web-main", "api-worker"]);
    // `box_state` for this box cannot be a directory, so `mkdir -p` fails and the copy stops there.
    std::fs::create_dir_all(root.join("skein").join("boxes")).unwrap();
    std::fs::write(root.join("skein").join("boxes").join("api-worker"), b"x").unwrap();

    let saved = skein::fleet::save_boxes(&[])
        .expect("a save that lost one box lost the report for all of them");
    unstage();

    let lost = saved
        .iter()
        .find(|s| s.name == "api-worker")
        .expect("the box that failed is still in the report");
    assert!(
        !lost.error.is_empty() && lost.archive.is_empty(),
        "a box that was not copied out is reported as though it was: {lost:?}"
    );
    assert!(
        lost.error.contains("api-worker"),
        "the failure does not name the box whose work is still in the sandbox: {}",
        lost.error
    );
    let kept = saved
        .iter()
        .find(|s| s.name == "web-main")
        .expect("the boxes that succeeded are still in the report");
    assert!(
        kept.error.is_empty() && Path::new(&kept.archive).is_file(),
        "one box's failure took a box that had already been copied out with it: {kept:?}"
    );
}

/// A `tar` that writes what the real one writes, then exits `code` as the real one does for it.
fn tar_that_exits(root: &Path, code: i32) {
    let real = std::process::Command::new("sh")
        .args(["-c", "command -v tar"])
        .output()
        .expect("find tar");
    let real = String::from_utf8(real.stdout).unwrap().trim().to_string();
    assert!(!real.is_empty(), "there is no tar here");
    common::write_executable(
        root.join("bin").join("tar"),
        format!(
            "#!/bin/sh\n{} \"$@\" || exit $?\n[ \"$1\" != --version ] || exit 0\n\
             echo 'tar: ./tree/work.txt: file changed as we read it' >&2\nexit {code}\n",
            shell_quote(&real)
        ),
    );
}

/// **A file that changes while the box is copied does not lose the save, and a copy that failed
/// leaves nothing behind.** `tar` exits 1 for the first, with the archive whole, and 2 for the
/// second, with what it had written still at the archive's path.
///
/// What would make it fail: 1 taken for a failure, when the working box is reported not saved; 1
/// taken for nothing at all, when the person is not told; or a failed copy's archive left there.
#[test]
fn a_file_that_changes_meanwhile_is_a_warning_and_a_failed_copy_leaves_no_archive() {
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("changing", &["web-main"]);
    let archives = |root: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(root.join("skein/boxes/web-main"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "tar"))
            .collect()
    };

    tar_that_exits(&root, 2);
    let failed = skein::fleet::save_boxes(&[]).expect("the save reports per box");
    let left = archives(&root);
    tar_that_exits(&root, 1);
    let changed = skein::fleet::save_boxes(&[]).expect("the save reports per box");
    unstage();

    assert!(!failed[0].error.is_empty(), "{failed:?}");
    assert!(failed[0].error.contains("file changed"), "{failed:?}");
    assert_eq!(
        left,
        Vec::<PathBuf>::new(),
        "a failed save left its archive"
    );
    assert_eq!(changed[0].error, "", "a changing file lost the save");
    assert!(changed[0].warning.contains("changed while"), "{changed:?}");
    assert!(members(&changed[0].archive).contains("./tree/work.txt"));
}

/// **A fleet root that cannot be listed refuses**, because a save that skipped what it could not
/// see would hand somebody a report that looks complete.
///
/// **What would make this fail**: reading a listing error as "no boxes".
#[test]
fn a_fleet_root_that_cannot_be_listed_refuses_rather_than_saving_nothing() {
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("census", &["web-main"]);
    let boxes = root.join("boxes");
    std::fs::remove_dir_all(&boxes).unwrap();
    std::fs::write(&boxes, b"not a directory").unwrap();

    let refused = skein::fleet::save_boxes(&[])
        .expect_err("a save that could not list the boxes must refuse");
    std::fs::remove_file(&boxes).unwrap();
    unstage();

    assert!(
        refused.contains("nothing was copied out"),
        "a refusal that does not say what it did leaves somebody guessing: {refused}"
    );
    assert!(
        refused.contains("skein save <box>"),
        "the refusal names no way through for somebody who knows which box they want: {refused}"
    );
}

/// **A save carries every checkout on disk, recorded or not, and a record with no checkout does not
/// stop it.** Both shapes are on the real fleet, and either one used to refuse the whole save.
///
/// **What would make this fail**: taking the list from the placement records again, which misses
/// `stray` and sends `gone` to a copy that fails.
#[test]
fn a_save_carries_an_unrecorded_checkout_and_ignores_a_record_with_no_checkout() {
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("shapes", &["web-main", "gone"]);
    std::fs::remove_dir_all(root.join("boxes").join("gone")).unwrap();
    let stray = root.join("boxes").join("stray").join("tree");
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(stray.join("work.txt"), b"unpushed\n").unwrap();

    let saved = skein::fleet::save_boxes(&[]).expect("the save runs");
    unstage();

    let names: Vec<&str> = saved.iter().map(|one| one.name.as_str()).collect();
    assert_eq!(names, ["stray", "web-main"], "the saved boxes: {saved:?}");
    for one in &saved {
        assert!(
            one.error.is_empty(),
            "{} was not saved: {}",
            one.name,
            one.error
        );
        assert!(
            members(&one.archive).contains("work.txt"),
            "{}'s archive does not hold its work",
            one.name
        );
    }
}

/// **A name that is not a box refuses before a byte is written.**
///
/// The dangerous half is not the name that matches nothing — `tar` refuses a root that is not
/// there, loudly. It is the name that matches a **directory with no checkout in it**: `tar` writes
/// that one happily, and an empty archive comes back through the report as a save that worked. A
/// save reported about work it does not contain is the one failure a person cannot detect by
/// reading the report, because the report is a success.
///
/// **What would make this fail**: dropping the on-disk check and trusting the name. Proved by
/// removing it, which let the empty directory through and left the second assertion looking at a
/// `.tar` that existed. (The first version of this check asked only whether the directory was
/// there, which the same sabotage showed was weaker than it read: it is a *checkout* that makes a
/// box, which is `census_placed_boxes`'s own test.)
#[test]
fn a_box_that_is_not_there_is_refused_rather_than_archived_empty() {
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("typo", &["web-main"]);
    // A directory under the fleet root with no `tree` in it: a box half-removed by hand, or a
    // mistyped name that happens to collide with one. Invisible to the census, which is why the
    // name has to be checked here as well.
    std::fs::create_dir_all(root.join("boxes").join("web-mian")).unwrap();

    let refused = skein::fleet::save_boxes(&["web-mian".to_string()])
        .expect_err("a save of a name with no checkout behind it must refuse");
    unstage();

    assert!(
        refused.contains("web-mian") && refused.contains("Nothing was copied out"),
        "the refusal does not say which name it could not find, or what it did: {refused}"
    );
    let state = root.join("skein").join("boxes");
    let wrote: Vec<String> = std::fs::read_dir(&state)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        wrote.is_empty(),
        "a refused save wrote something anyway: {wrote:?}"
    );
}

/// **Saving one box needs room for that box, not for the fleet** (SKEIN-715).
///
/// The room check measured the whole fleet root, so on a host with space for the box being saved
/// but not for every box, `skein save <box>` refused for the size of boxes it was never going to
/// copy. Here the fleet holds an 8 MiB box beside a small one, and `df` (stood in, because the
/// host's real free space is not the fixture's to choose) says 4 MiB are free: the fleet does not
/// fit, the small box does, and saving the small box goes through.
///
/// The refusal arm is asserted first, saving the big box, so the `df` stand-in is shown to be the
/// one the check read — without it, a check that never ran would pass the second half as well.
///
/// **What would make this fail**: measuring `fleet_root()` again in `room_to_copy_out`. Made and
/// watched: the small box's save was refused with "needs about 10 MiB".
#[test]
fn saving_one_box_that_fits_is_not_refused_for_the_size_of_the_whole_fleet() {
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("room", &["big-box", "small-box"]);
    // Real bytes rather than a sparse file: `du` counts blocks, and a sparse 8 MiB is 0 MiB to it.
    std::fs::write(
        root.join("boxes")
            .join("big-box")
            .join("tree")
            .join("big.bin"),
        vec![0x5a_u8; 8 * 1024 * 1024],
    )
    .unwrap();
    let df = root.join("bin").join("df");
    crate::common::write_executable(
        &df,
        "#!/bin/sh\necho 'Filesystem 1048576-blocks Used Available Capacity Mounted on'\n\
         echo 'fixture 100 96 4 96% /'\n",
    );

    let big = skein::fleet::save_boxes(&["big-box".to_string()]);
    let small = skein::fleet::save_boxes(&["small-box".to_string()]);
    unstage();

    let refused = big.expect_err("an 8 MiB box with 4 MiB free must be refused");
    assert!(
        refused.contains("4 MiB free"),
        "the room check did not read the stood-in df, so this test proves nothing: {refused}"
    );
    let saved = small.unwrap_or_else(|why| {
        panic!("saving the small box was refused for the size of the whole fleet: {why}")
    });
    assert_eq!(
        saved.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        vec!["small-box"]
    );
    assert!(
        saved[0].error.is_empty() && Path::new(&saved[0].archive).is_file(),
        "the small box was let through but not copied out: {:?}",
        saved[0].error
    );
}

/// Everything under `root`, each by its path with what a copy has to keep of it: what it is, its
/// mode, when it was last written, how many names it has, and what it holds or points at.
fn everything_under(root: &Path) -> std::collections::BTreeMap<PathBuf, String> {
    use std::os::unix::fs::MetadataExt;
    let mut found = std::collections::BTreeMap::new();
    let mut left = vec![root.to_path_buf()];
    while let Some(path) = left.pop() {
        let is = std::fs::symlink_metadata(&path).expect("what is there");
        let holds = if is.is_dir() {
            left.extend(
                std::fs::read_dir(&path)
                    .expect("a folder of the box")
                    .map(|e| e.expect("an entry").path()),
            );
            "a folder".to_string()
        } else if is.is_symlink() {
            format!("a link to {:?}", std::fs::read_link(&path).unwrap())
        } else {
            format!(
                "{} names, holding {:?}",
                is.nlink(),
                std::fs::read(&path).unwrap()
            )
        };
        let line = format!("{:o}, written {}, {holds}", is.mode(), is.mtime());
        found.insert(path.strip_prefix(root).unwrap().to_path_buf(), line);
    }
    found
}

/// Run a saved box's restore line as a person pastes it into the rebuilt sandbox, and say whether
/// it succeeded. The `sudo` is the fixture's, so `tar` is told `-p`, which it takes as given when root
/// runs it: the modes it recorded, rather than what the umask leaves of them.
fn paste(root: &Path, restore: &str) -> bool {
    std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "TAR_OPTIONS=-p; export TAR_OPTIONS; PATH={}:$PATH; {restore}",
            shell_quote(&root.join("bin").to_string_lossy())
        ))
        .status()
        .expect("a shell")
        .success()
}

/// **A saved box put back into a rebuilt fleet is the box that was saved, and its copy is deleted
/// only then**: the script deletes the one copy of somebody's work, and is run here as it is.
///
/// What would make it fail: the copy extracted anywhere but the box's root, or losing a mode, a
/// time, a link or an odd name on the way; the copy deleted before it is extracted, or after an
/// extraction that failed (the `set -e` gone); or kept once the box is back.
#[test]
fn a_saved_box_is_put_back_as_it_was_and_its_copy_is_deleted_only_then() {
    use std::os::unix::fs::PermissionsExt;
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("back", &["web-main"]);
    let boxes = root.join("boxes");
    let its = boxes.join("web-main");
    let tree = its.join("tree");
    let write = |path: PathBuf, holds: &str, mode: u32| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, holds).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        std::fs::File::options()
            .read(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000))
            .unwrap();
    };
    write(tree.join("run.sh"), "#!/bin/sh\n", 0o755);
    write(
        tree.join("-a name 'with' \"quotes\"\nand a line"),
        "odd\n",
        0o644,
    );
    write(its.join("home/.config/secret"), "private\n", 0o600);
    write(tree.join("large"), &"x".repeat(200_000), 0o644);
    std::fs::create_dir(tree.join("empty")).unwrap();
    std::fs::set_permissions(tree.join("empty"), std::fs::Permissions::from_mode(0o2770)).unwrap();
    std::fs::hard_link(tree.join("run.sh"), tree.join("same.sh")).unwrap();
    std::os::unix::fs::symlink("gone/nowhere", tree.join("dangling")).unwrap();
    std::fs::write(its.join("anchor.pid"), "4242\n").unwrap();
    // The anchor names a process of the sandbox that went, so it alone is not to come back.
    let mut before = everything_under(&its);
    before.remove(Path::new("anchor.pid")).unwrap();

    let saved = skein::fleet::save_boxes(&[]).expect("the save");
    unstage();
    assert_eq!(saved[0].error, "", "the box was not saved");
    let archive = PathBuf::from(&saved[0].archive);
    let whole = std::fs::read(&archive).expect("the copy");

    // The sandbox is rebuilt: nothing of the fleet is there. A copy that ends inside a file
    // comes back as a failure, and is still there to try again with.
    std::fs::remove_dir_all(&boxes).unwrap();
    std::fs::write(&archive, &whole[..100_000]).unwrap();
    assert!(
        !paste(&root, &saved[0].restore),
        "a copy cut short was put back as though it were whole"
    );
    assert!(
        archive.exists(),
        "a box that did not come back lost its only copy"
    );

    let _ = std::fs::remove_dir_all(&boxes);
    std::fs::write(&archive, &whole).unwrap();
    assert!(paste(&root, &saved[0].restore), "the box was not put back");
    let after = everything_under(&its);
    for path in before.keys().chain(after.keys()) {
        assert!(
            before.get(path) == after.get(path),
            "{path:?} was saved as {:.200?} and came back as {:.200?}",
            before.get(path),
            after.get(path)
        );
    }
    assert!(!archive.exists(), "the box is back and its copy was kept");
}

/// **A box is saved, and put back, where sudo admits none of it**, as on skein's own VM: in a user
/// namespace. The `unshare` here only takes its options off, since a user namespace with other uids in
/// it needs more than every machine has; the test below makes a real one.
///
/// What would make it fail: a `sudo` on the way that the VM refuses; a refusal, which leaves an empty
/// archive, reported as a save.
#[test]
fn a_box_is_saved_and_put_back_where_sudo_refuses() {
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("nosudo", &["web-main"]);
    let refuses = "#!/bin/sh\necho 'sudo: a password is required' >&2\nexit 1\n";
    common::write_executable(root.join("bin").join("sudo"), refuses);
    let unshare = root.join("bin").join("unshare");
    common::write_executable(&unshare, "#!/bin/sh\necho 'unshare: refused' >&2\nexit 1\n");
    let refused = skein::fleet::save_boxes(&[]).expect("the save reports per box");
    common::write_executable(
        &unshare,
        "#!/bin/sh\nwhile :; do case $1 in --*) shift ;; *) exec \"$@\" ;; esac; done\n",
    );
    let saved = skein::fleet::save_boxes(&[]).expect("the save reports per box");
    unstage();

    assert!(refused[0].error.contains("unshare: refused"), "{refused:?}");
    assert_eq!(saved[0].error, "", "the box was not saved");
    assert_eq!(saved[0].warning, "");
    let its = root.join("boxes/web-main");
    let before = everything_under(&its);
    std::fs::remove_dir_all(&its).unwrap();
    assert!(paste(&root, &saved[0].restore), "the box was not put back");
    assert_eq!(before, everything_under(&its));
}

/// **`agent` saves a box and puts it back in the fleet image**, by the image's own sudo rules and
/// subordinate uids: a file nobody may read and one a rootless container left come back as they were.
///
/// What would make it fail: a `sudo` the image does not admit; the copy read as `agent` alone; the
/// owners lost on the way back.
#[test]
#[ignore = "needs the fleet image booted by image/docker-check.sh: run there with --ignored"]
fn a_box_in_the_image_is_saved_and_put_back_with_its_owners() {
    let _env = env_lock();
    let (root, _log, _stood_in) = stage("image", &["web-main"]);
    std::fs::remove_file(root.join("bin").join("sudo")).unwrap();
    let its = root.join("boxes/web-main");
    let sh = |script: &str| {
        let out = std::process::Command::new("unshare")
            .args([
                "--user",
                "--map-root-user",
                "--map-auto",
                "sh",
                "-ec",
                script,
                "_",
            ])
            .arg(&its)
            .output()
            .expect("unshare");
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{script}: {said}");
        String::from_utf8(out.stdout).unwrap()
    };
    sh("cd \"$1/tree\"; echo theirs > theirs; chmod 600 theirs; chown 70:71 theirs; chmod 000 work.txt");
    let all =
        "cd \"$1\"; find . -exec stat -c '%n %u:%g %a %Y' {} \\; -type f -exec sha256sum {} \\;";
    let before = sh(all);
    assert!(before.contains("70:71 600"), "{before}");
    assert!(std::fs::read(its.join("tree/work.txt")).is_err());

    let saved = skein::fleet::save_boxes(&[]).expect("the save reports per box");
    unstage();
    assert_eq!(saved[0].error, "", "the box was not saved");
    sh("rm -rf \"$1\"");
    assert!(paste(&root, &saved[0].restore), "the box was not put back");
    assert_eq!(before, sh(all));
    sh("rm -rf \"$1\"");
}

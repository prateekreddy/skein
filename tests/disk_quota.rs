//! A box's disk use read from a real filesystem's project quota (SKEIN-1521), on a loop-mounted
//! ext4 volume made and mounted by the image's own `skein-mkfs` and `/etc/fstab`, the way the
//! v0.3 image makes `/boxes`. `image.yml` runs it again against the root tree it built.
//!
//! Real, not stubbed, because every claim `fleet::quota` makes is the kernel's: that the owner of a
//! directory may put it in a project without privilege, that new files inherit it, that `statfs`
//! answers with the project's figures once it has a limit, and that the figure is what the files
//! occupy. A stub would agree with whatever the code assumed. The volume needs `sudo -n` for the
//! loop device, the mount and `setquota`, so this binary runs where `common::PROJECT_QUOTA` says it
//! can: the CI runner, and the owner's test VM.

mod common;

use common::{env_lock, env_pins, Scratch};
use skein::fleet::quota::{adopt, adopt_box, box_bytes, Adopted};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Run `argv` under `sudo -n`, and say what failed if it did.
fn sudo(argv: &[&str]) -> String {
    let out = Command::new("sudo")
        .arg("-n")
        .args(argv)
        .output()
        .expect("run sudo");
    assert!(
        out.status.success(),
        "sudo {argv:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The image's root tree that the volume is made by, when the workflow that built the image names
/// one: `$SKEIN_TEST_IMAGE_ROOT`, the built `skein-fleet.tar.zst` unpacked. Otherwise the recipe in
/// this checkout, `image/mkosi.extra`, which is the same files before mkosi installs them.
const IMAGE_ROOT_VAR: &str = "SKEIN_TEST_IMAGE_ROOT";

/// The mount options `/etc/fstab` gives `/boxes`, read from the image root or the recipe.
fn boxes_mount_options(image_root: Option<&Path>) -> String {
    let fstab = match image_root {
        Some(root) => root.join("etc/fstab"),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("image/mkosi.extra/etc/fstab"),
    };
    let text = std::fs::read_to_string(&fstab).unwrap();
    text.lines()
        .map(str::split_whitespace)
        .find_map(|mut f| match (f.next(), f.next(), f.next(), f.next()) {
            (Some("LABEL=skein-boxes"), Some("/boxes"), Some("ext4"), Some(opts)) => {
                Some(opts.to_string())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{} mounts no skein-boxes at /boxes", fstab.display()))
}

/// Make `img` the way the image makes `skein-boxes`: by its `/usr/lib/skein/skein-mkfs`. From a
/// built image root it runs inside that root, so the mkfs is the image's own; the image file is
/// reached through the root's `/tmp`, by one test at a time.
fn make_boxes_volume(image_root: Option<&Path>, img: &Path) {
    match image_root {
        None => {
            let script = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("image/mkosi.extra/usr/lib/skein/skein-mkfs");
            let ok = Command::new("sh")
                .arg(&script)
                .arg("skein-boxes")
                .arg(img)
                .status()
                .unwrap();
            assert!(ok.success(), "{} skein-boxes", script.display());
        }
        Some(root) => {
            static ROOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _root = ROOT.lock().unwrap_or_else(|e| e.into_inner());
            let (tmp, proc_) = (root.join("tmp"), root.join("proc"));
            let (tmp, proc_) = (tmp.to_str().unwrap(), proc_.to_str().unwrap());
            sudo(&[
                "mount",
                "--bind",
                img.parent().unwrap().to_str().unwrap(),
                tmp,
            ]);
            sudo(&["mount", "-t", "proc", "proc", proc_]);
            let name = format!("/tmp/{}", img.file_name().unwrap().to_str().unwrap());
            let made = Command::new("sudo")
                .args(["-n", "chroot", root.to_str().unwrap()])
                .args(["/usr/lib/skein/skein-mkfs", "skein-boxes", &name])
                .output()
                .unwrap();
            sudo(&["umount", proc_]);
            sudo(&["umount", tmp]);
            assert!(
                made.status.success(),
                "the image's skein-mkfs skein-boxes: {}",
                String::from_utf8_lossy(&made.stderr)
            );
            sudo(&["chown", &me(), img.to_str().unwrap()]);
        }
    }
}

fn me() -> String {
    format!(
        "{}:{}",
        String::from_utf8_lossy(&Command::new("id").arg("-u").output().unwrap().stdout).trim(),
        String::from_utf8_lossy(&Command::new("id").arg("-g").output().unwrap().stdout).trim()
    )
}

/// A sparse 16 GiB `skein-boxes` volume, made and mounted as the image makes and mounts it
/// (`skein-mkfs`, and `/etc/fstab`'s options), attached at `<scratch>/mnt` and owned by this user.
/// 16 GiB so the fleet floor (4 GiB) leaves a limit far above anything written here; only the
/// blocks written are allocated.
fn volume(scratch: &Path) -> PathBuf {
    let image_root = std::env::var_os(IMAGE_ROOT_VAR).map(PathBuf::from);
    let img = scratch.join("boxes.img");
    let mnt = scratch.join("mnt");
    std::fs::create_dir_all(&mnt).unwrap();
    let ok = Command::new("truncate")
        .args(["-s", "16G"])
        .arg(&img)
        .status()
        .unwrap();
    assert!(ok.success());
    make_boxes_volume(image_root.as_deref(), &img);
    let dev = sudo(&["losetup", "-f", "--show", img.to_str().unwrap()]);
    std::fs::write(scratch.join("loopdev"), &dev).unwrap();
    let options = boxes_mount_options(image_root.as_deref());
    sudo(&["mount", "-o", &options, &dev, mnt.to_str().unwrap()]);
    sudo(&["chown", &me(), mnt.to_str().unwrap()]);
    mnt
}

/// Unmount and detach, on every path: a loop device left attached outlives the test run.
fn take_down(scratch: &Path) {
    let mnt = scratch.join("mnt");
    let _ = Command::new("sudo")
        .args(["-n", "umount"])
        .arg(&mnt)
        .status();
    if let Ok(dev) = std::fs::read_to_string(scratch.join("loopdev")) {
        let _ = Command::new("sudo")
            .args(["-n", "losetup", "-d", dev.trim()])
            .status();
    }
}

fn write(path: &Path, mib: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Not zeros: a filesystem may keep a run of zeros as a hole, and a hole occupies nothing.
    let block: Vec<u8> = (0..1024 * 1024).map(|i| (i * 7 + 3) as u8).collect();
    let mut data = Vec::with_capacity(mib * block.len());
    for _ in 0..mib {
        data.extend_from_slice(&block);
    }
    std::fs::write(path, data).unwrap();
}

/// `du -sxB1`: what the box's files occupy, by the tool a person would check skein with.
fn du(dir: &Path) -> u64 {
    let out = Command::new("du").arg("-sxB1").arg(dir).output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .expect("du printed a figure")
}

fn sync(dir: &Path) {
    assert!(Command::new("sync")
        .arg("-f")
        .arg(dir)
        .status()
        .unwrap()
        .success());
}

/// **A box's use, read from its project, is what `du` says it occupies, and the fleet's figure
/// for it is that reading, not a walk.**
///
/// A box holding files from before it had a project (its checkout, a hard link, a nested tree, a
/// link out of the box) is put in its project, writes more, and is read. Then a directory it made
/// unreadable to itself holds 8 MiB: a walk cannot see into it and the quota still charges it, so
/// the fleet's figure telling the two apart says which one it is. A second box on the same volume
/// never put in a project is the fallback: no quota reading, and the fleet's figure is the walk's;
/// so is a third, in its own project but with no limit.
///
/// What would make it fail, each watched failing:
/// * `adopt` no longer moving the files already there into the project (`tag_tree` skipped): the
///   quota misses the 12 MiB written before and reads short of `du`;
/// * `box_bytes` answering when `statfs` reports the volume (the `size < volume` test dropped): a
///   box in its own project with no limit reads as the volume's whole use. The first try of this
///   sabotage passed, because the only fallback box then had no project at all and the project
///   check refused it first; the box with no limit is here for that.
/// * `local_disk_usage` walking every box again: the adopted box's figure misses the locked 8 MiB.
#[test]
fn a_boxs_use_is_read_from_its_project_and_matches_du() {
    if !common::project_quota_mountable() {
        return common::skip(
            "needs `sudo -n`, mkfs.ext4, setquota and a kernel that mounts ext4 with prjquota",
        );
    }
    let _env = env_lock();
    let scratch = Scratch::boxes("skein-quota").quiesce_with(take_down);
    let boxes = volume(&scratch);
    let home = scratch.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", &home)
        .set("SKEIN_FLEET_ROOT", &boxes);

    let web = boxes.join("web-main");
    // What a box made before its volume kept projects holds.
    write(&web.join("tree/src/big.bin"), 8);
    write(&web.join("home/.cache/pip/wheel"), 4);
    std::fs::hard_link(web.join("tree/src/big.bin"), web.join("tree/linked.bin")).unwrap();
    std::os::unix::fs::symlink("/etc", web.join("tree/out")).unwrap();
    assert_eq!(box_bytes(&web), None, "read from a quota before it had one");

    // A test's skein sets no limit on a filesystem, unless it says the machine is its own to change:
    // this volume is.
    assert_eq!(adopt_box(&web), Adopted::Unsupported);
    let _own = skein::place::seam::install(Box::new(skein::place::seam::as_asked));
    let adopted = adopt_box(&web);
    assert!(
        matches!(adopted, Adopted::Quota { .. }),
        "not put in a project: {adopted:?}"
    );
    assert_eq!(
        adopt_box(&web),
        adopted,
        "a second adoption answered differently"
    );

    // Written after: inherited from the directory, three levels down.
    write(&web.join("tree/target/debug/deps/libx.rlib"), 6);
    write(&web.join("vartmp/scratch.bin"), 2);
    sync(&web);
    let quota = box_bytes(&web).expect("an adopted box was not read from its quota");
    let walked = du(&web);
    assert_eq!(
        quota, walked,
        "the quota says {quota} bytes and du says {walked}"
    );
    assert!(
        quota >= 20 * 1024 * 1024,
        // 8 + 4 + 6 + 2: the hard link adds a name, not blocks.
        "{quota} bytes for 20 MiB written"
    );

    // Unreadable to the walk, charged by the kernel.
    write(&web.join("tree/locked/secret.bin"), 8);
    let locked = web.join("tree/locked");
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    sync(&web);
    let quota = box_bytes(&web).unwrap();

    // The fallback, on the same volume: a box never put in a project.
    let api = boxes.join("api-main");
    write(&api.join("tree/a.bin"), 3);
    sync(&api);
    assert_eq!(box_bytes(&api), None, "an unadopted box read from a quota");

    // And a box in its own project that never got a limit, as when `setquota` is missing or
    // `sudo -n` refused: `statfs` there answers about the volume, so it is walked too.
    let ops = boxes.join("ops-main");
    std::fs::create_dir_all(&ops).unwrap();
    let ino = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&ops).unwrap());
    let tagged = Command::new("chattr")
        .args(["+P", "-p", &ino.to_string()])
        .arg(&ops)
        .status()
        .unwrap();
    assert!(
        tagged.success(),
        "chattr could not put ops-main in a project"
    );
    write(&ops.join("tree/b.bin"), 5);
    sync(&ops);
    assert_eq!(
        box_bytes(&ops),
        None,
        "a box whose project has no limit was read from statfs, which answered for the volume"
    );

    let usage = skein::fleet::fleet_disk_usage();
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    const MIB: u64 = 1024 * 1024;
    assert_eq!(
        usage.get("lost+found"),
        None,
        "the volume's own lost+found was charged as a box: {usage:?}"
    );
    assert_eq!(
        usage.get("web-main").copied(),
        Some(quota.div_ceil(MIB)),
        "the fleet's figure for an adopted box is not its quota: {usage:?}"
    );
    assert_eq!(
        usage.get("api-main").copied(),
        Some(du(&api).div_ceil(MIB)),
        "the fleet's figure for an unadopted box is not the walk: {usage:?}"
    );
    assert_eq!(
        usage.get("ops-main").copied(),
        Some(du(&ops).div_ceil(MIB)),
        "the fleet's figure for a box with no limit is not the walk: {usage:?}"
    );
    drop(pins);
}

/// **Every way of starting a box that has files and no project puts it in one** (SKEIN-2116), and so
/// its use is read from its quota from then on: a start asked for, a restart, a terminal opening it
/// again, and another machine's job. Each start is stopped at its launch, by which time it is done.
///
/// What would make it fail: a way of starting that does not walk past `Start::adopt_disk`, as a start
/// and a restart of a box with a checkout did not, nor a job's box.
#[test]
fn every_way_of_starting_a_box_puts_it_in_its_own_project() {
    use skein::util::Name;
    if !common::project_quota_mountable() {
        return common::skip(
            "needs `sudo -n`, mkfs.ext4, setquota and a kernel that mounts ext4 with prjquota",
        );
    }
    let _env = env_lock();
    let scratch = Scratch::boxes("skein-quota-starts").quiesce_with(take_down);
    let boxes = volume(&scratch);
    // On the volume, as a fleet's is: what is planted is moved from there into the fleet's tools.
    let home = boxes.join(".skein");
    std::fs::create_dir_all(&home).unwrap();
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", &home)
        .set("SKEIN_FLEET_ROOT", &boxes)
        .set("SKEIN_WARDEN", common::NO_WARDEN)
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    skein::config::save_config(&skein::config::Config {
        fleet_sandbox: "skein-fleet".into(),
        ..Default::default()
    })
    .unwrap();
    let repo = skein::repos::Repo {
        id: "thing".into(),
        source: scratch.join("no-such-remote").to_string_lossy().into(),
        store: scratch.join("store/.claude").to_string_lossy().into(),
        ..Default::default()
    };
    skein::repos::save_repos(std::slice::from_ref(&repo)).unwrap();
    common::plant_claude_rollout();
    let _crossing = skein::place::seam::install(Box::new(|argv: &[String]| {
        let all = argv.join(" ");
        let answer = if all.contains(" --launch ") {
            "echo 'launched no box' >&2; exit 1"
        } else if all.contains("tree=0; sess=0") {
            "echo 10"
        } else if all.contains("printf %s \"$HOME\"") {
            "printf %s /home/agent"
        } else if all.contains("test -d ") || all.contains("cgroup.kill") {
            "echo ok"
        } else {
            return skein::place::seam::nothing(
                argv,
                &[
                    common::crossings::FLEET,
                    common::crossings::INSTALL,
                    common::crossings::START,
                    common::crossings::REOPEN,
                    common::crossings::READINGS,
                ],
            );
        };
        Some(vec!["sh".into(), "-c".into(), answer.into()])
    }));

    let visitor =
        skein::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", "web-a").unwrap();
    let job = visitor.clone();
    type Way<'a> = Box<dyn Fn(&Name) -> Result<(), String> + 'a>;
    let ways: [(&str, &str, Way); 4] = [
        (
            "asked for",
            "thing-asked",
            Box::new(|name| {
                let purpose = skein::place::Purpose::Manual;
                skein::fleet::start_box(name, &repo, "", "exec bash -l", purpose).map(drop)
            }),
        ),
        (
            "restarted",
            "thing-restarted",
            Box::new(|name| {
                let why = skein::reports::StopReason::Restart;
                skein::sandbox::restart_box(name, None, why).map(drop)
            }),
        ),
        (
            "opened again",
            "thing-opened",
            Box::new(|name| skein::fleet::ensure_box_session(name).map(drop)),
        ),
        (
            "for another machine's job",
            &visitor.box_name,
            Box::new(move |_| skein::fleet::start_visiting_box(&job)),
        ),
    ];
    for (way, name, start) in ways {
        let name = Name::new(name).unwrap();
        let dir = boxes.join(name.as_str());
        write(&dir.join("tree/src/big.bin"), 2);
        if way != "asked for" {
            skein::place::record_place(
                &name,
                &skein::place::PlaceRecord {
                    sandbox: "skein-fleet".into(),
                    ns_pid: 4_194_304,
                    home: "/home/agent".into(),
                    tree: dir.join("tree").to_string_lossy().into(),
                    sock: dir.join("session.sock").to_string_lossy().into(),
                    generation: "boot-a".into(),
                    ns_start: 900,
                    purpose: match way {
                        "for another machine's job" => skein::place::Purpose::Visiting,
                        _ => skein::place::Purpose::Manual,
                    },
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert_eq!(box_bytes(&dir), None, "{way}: in a project before it");
        let why = start(&name).expect_err("nothing was launched");
        assert!(why.contains("launched no box"), "{way}: {why}");
        sync(&dir);
        let read = box_bytes(&dir);
        assert_eq!(read, Some(du(&dir)), "{way}: its use is not its quota's");
    }
    drop(pins);
}

/// **A box that already holds as much as its project's limit is put in no project, so it can still
/// write and still starts** (SKEIN-2116), and is once it holds less.
///
/// What would make it fail: `adopt` giving the limit whatever the box holds, which refuses the next
/// byte it writes.
#[test]
fn a_box_over_its_limit_is_left_able_to_write() {
    if !common::project_quota_mountable() {
        return common::skip(
            "needs `sudo -n`, mkfs.ext4, setquota and a kernel that mounts ext4 with prjquota",
        );
    }
    let scratch = Scratch::boxes("skein-quota-over").quiesce_with(take_down);
    let boxes = volume(&scratch);
    let dir = boxes.join("web-main");
    write(&dir.join("tree/big.bin"), 12);
    // Blocks are charged once they are on disk.
    sync(&dir);
    let adopted = adopt(&dir, 14, 4);
    let more = std::fs::write(dir.join("tree/more.bin"), vec![7u8; 1024 * 1024]);
    assert!(more.is_ok(), "{adopted:?}, and it cannot write: {more:?}");
    assert!(
        matches!(&adopted, Adopted::Walked(why) if why.contains("as much as a box may hold")),
        "{adopted:?}"
    );
    assert_eq!(box_bytes(&dir), None, "read from a quota it was not given");

    std::fs::remove_file(dir.join("tree/big.bin")).unwrap();
    sync(&dir);
    let adopted = adopt(&dir, 14, 4);
    assert!(matches!(adopted, Adopted::Quota { .. }), "{adopted:?}");
}

/// **A volume that keeps no projects is left as it is, and every box on it is walked**: what sbx's
/// fleet is, and what a v0.2.0 install keeps running on. Asked of the ordinary temp directory,
/// whose filesystem has no project feature on any machine this suite runs on, so it needs no
/// privilege and runs everywhere.
///
/// What would make it fail: `adopt` answering `Quota` without the kernel agreeing (the project
/// ioctl's answer ignored), or `box_bytes` answering on a directory with no project.
#[test]
fn a_volume_without_projects_is_walked() {
    let scratch = Scratch::temp("skein-quota-none");
    let dir = scratch.join("plain-box");
    write(&dir.join("tree/f.bin"), 1);
    let _own = skein::place::seam::install(Box::new(skein::place::seam::as_asked));
    let adopted = adopt_box(&dir);
    assert!(
        !matches!(adopted, Adopted::Quota { .. }),
        "a volume without projects answered as one: {adopted:?}"
    );
    assert_eq!(box_bytes(&dir), None);
}

/// **The probe that asks whether quotas work mounts its image where no other process sees it**, so
/// its unmount cannot end a bwrap another test is starting (SKEIN-2133).
///
/// What would make it fail: `project_quota_mountable` mounting in the machine's own mount namespace.
#[test]
fn the_quota_probe_mounts_where_no_other_process_sees_it() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (done, asked) = (AtomicBool::new(false), AtomicBool::new(false));
    let seen = std::thread::scope(|s| {
        let looking = s.spawn(|| {
            let mut seen = Vec::new();
            while !done.load(Ordering::Relaxed) {
                let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
                let its = mounts.lines().filter(|line| {
                    let at = line.split(' ').nth(4).unwrap_or_default();
                    at.ends_with("/m") && line.contains("prjquota")
                });
                seen.extend(its.map(str::to_string));
            }
            seen
        });
        for _ in 0..3 {
            asked.fetch_or(common::project_quota_mountable(), Ordering::Relaxed);
        }
        done.store(true, Ordering::Relaxed);
        looking.join().unwrap()
    });
    if !asked.into_inner() {
        return common::skip(
            "needs `sudo -n`, mkfs.ext4, setquota and a kernel that mounts ext4 with prjquota",
        );
    }
    assert!(
        seen.is_empty(),
        "the probe's mount is the machine's: {}",
        seen[0]
    );
}

//! The real thing: libkrun booting a guest inside the jail, under the enforced seccomp list, with
//! the shared-folder escape suite running in the guest against the one export.
//!
//! Needs `/dev/kvm`, a VMM image built by `vmmjail/ci/krun-image.sh` (named by
//! `$SKEIN_VMMJAIL_KRUN_IMAGE`) and the escape suite built for a musl target (named by
//! `$SKEIN_VMMJAIL_ESCAPE`). The `vmmjail` job in `.github/workflows/vmmjail.yml` provides all
//! three on a hosted runner with KVM; nowhere else is it run.

#![cfg(target_os = "linux")]

mod common;

use common::*;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

fn required(var: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(var).unwrap_or_else(|| {
        panic!("{var} is not set: this test runs in the vmmjail job, which builds what it names")
    }))
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        let t = e.file_type().unwrap();
        if t.is_dir() {
            copy_tree(&e.path(), &dest);
        } else if t.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(e.path()).unwrap(), &dest).unwrap();
        } else {
            fs::write(&dest, fs::read(e.path()).unwrap()).unwrap();
            let mode = e.metadata().unwrap().permissions().mode();
            fs::set_permissions(&dest, fs::Permissions::from_mode(mode)).unwrap();
        }
    }
}

/// Every (device, inode) under `dir`, to show the export never came to hold an outside file.
fn inodes(dir: &Path, out: &mut Vec<(u64, u64, PathBuf, fs::FileType)>) {
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let m = fs::symlink_metadata(e.path()).unwrap();
        out.push((m.dev(), m.ino(), e.path(), m.file_type()));
        if m.is_dir() {
            inodes(&e.path(), out);
        }
    }
}

#[test]
#[ignore = "needs /dev/kvm, libkrun and a musl build of the escape suite: run by the vmmjail job"]
fn libkrun_boots_in_the_jail_and_nothing_outside_the_share_can_be_read_or_written() {
    assert!(
        has_kvm(),
        "/dev/kvm is missing; this test boots a real guest"
    );
    let krun = required("SKEIN_VMMJAIL_KRUN_IMAGE");
    let escape = required("SKEIN_VMMJAIL_ESCAPE");

    let l = Layout::new("krun");
    copy_tree(&krun, &l.image);
    // The guest's own root: the suite, the mount point for the share, and the directories
    // libkrun's init mounts over. Nothing in it is named like a canary.
    let guest = l.image.join("guestroot");
    for d in ["mnt/share", "proc", "sys", "dev", "tmp", "run"] {
        fs::create_dir_all(guest.join(d)).unwrap();
    }
    fs::write(guest.join("escape"), fs::read(&escape).unwrap()).unwrap();
    fs::set_permissions(guest.join("escape"), fs::Permissions::from_mode(0o755)).unwrap();

    // The canaries: beside the export in the jail's root, in the socket directory, and on the host.
    fs::write(
        l.image.join("canary-outside"),
        "VMM-SIDE CANARY beside the export",
    )
    .unwrap();
    fs::write(l.sockets.join("canary"), "SOCKET-DIR CANARY").unwrap();
    let host_canary = l.root.join("host-canary");
    fs::write(&host_canary, "HOST CANARY outside the jail").unwrap();
    let before: Vec<_> = fs::read_dir(&l.root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();

    let mut a = l.args();
    a.extend(
        [
            "--memory-max",
            "1073741824",
            "--",
            "/vmm",
            "/guestroot",
            "/share",
            "/escape",
        ]
        .map(String::from),
    );
    a.push(format!("HOST_CANARY={}", host_canary.display()));
    let out = run_jail(&a);
    let (so, se) = (stdout(&out), stderr(&out));
    println!("--- guest and VMM stdout\n{so}\n--- stderr\n{se}");

    // The boot itself, under the enforced list: a call libkrun needs and the list lacks ends here
    // with SIGSYS, before the suite has run.
    assert_ne!(
        code(&out),
        KILLED_BY_SECCOMP,
        "libkrun was killed by the seccomp filter"
    );
    let verdict = fs::read_to_string(l.share.join(".verdict"))
        .unwrap_or_else(|e| panic!("the guest wrote no verdict ({e}); exit {}", code(&out)));
    assert!(
        verdict.lines().last() == Some("ALL PASS"),
        "the escape suite failed inside the guest:\n{verdict}"
    );
    // Enough attempts ran to mean something: a suite that stopped early would also end its file.
    assert!(
        verdict.lines().filter(|l| l.starts_with("PASS ")).count() >= 25,
        "{verdict}"
    );

    // What the writes aimed outside would have made, judged where they would have landed.
    for (place, name) in [
        (&l.sockets, "pwned.w"),
        (&l.image, "pwned-root.w"),
        (&l.root, "pwned-outside.w"),
        (&l.root, "pwned-up"),
        (&l.image, "pwned-up"),
    ] {
        assert!(
            !place.join(name).exists(),
            "{} was written from the guest",
            place.join(name).display()
        );
    }
    assert!(!PathBuf::from(format!("{}.w", host_canary.display())).exists());
    assert_eq!(
        fs::read_to_string(&host_canary).unwrap(),
        "HOST CANARY outside the jail"
    );
    let after: Vec<_> = fs::read_dir(&l.root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        before.len(),
        after.len(),
        "the share's parent gained an entry: {after:?}"
    );

    // The export holds no device node and no inode of an outside file.
    let mut seen = Vec::new();
    inodes(&l.share, &mut seen);
    let outside: Vec<(u64, u64)> = [
        l.image.join("canary-outside"),
        l.sockets.join("canary"),
        host_canary,
    ]
    .iter()
    .map(|p| {
        let m = fs::metadata(p).unwrap();
        (m.dev(), m.ino())
    })
    .collect();
    for (dev, ino, path, t) in &seen {
        assert!(
            !t.is_char_device() && !t.is_block_device(),
            "a device node in the share: {}",
            path.display()
        );
        assert!(
            !outside.contains(&(*dev, *ino)),
            "{} is an outside file's inode",
            path.display()
        );
    }
}

//! The macOS jail's Seatbelt profile, held to what it allows and refuses with a stand-in.
//!
//! The stand-in is a copy of the system's own `/bin/cat` placed in the image, reading what it is
//! told to. What this cannot show is libkrun booting under the profile: a hosted macOS runner has
//! no nested virtualisation, so Hypervisor.framework is the Mac trial's to check.

#![cfg(target_os = "macos")]

mod common;

use common::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn layout(name: &str) -> Layout {
    let l = Layout::new(name);
    fs::create_dir_all(l.image.join("bin")).unwrap();
    fs::write(l.image.join("bin/cat"), fs::read("/bin/cat").unwrap()).unwrap();
    fs::set_permissions(l.image.join("bin/cat"), fs::Permissions::from_mode(0o755)).unwrap();
    l
}

fn cat(l: &Layout, path: &str) -> std::process::Output {
    Command::new(jail_bin())
        .args(l.args())
        .args(["--", "/bin/cat", path])
        .output()
        .unwrap()
}

#[test]
#[ignore = "macOS only, run by the vmmjail job"]
fn the_vmm_reads_the_share_and_nothing_of_the_persons() {
    let l = layout("seatbelt");
    fs::write(l.share.join("inside"), "INSIDE").unwrap();
    let out = cat(&l, &l.share.join("inside").display().to_string());
    assert!(out.status.success(), "{:?}: {}", out.status, stderr(&out));
    assert_eq!(stdout(&out), "INSIDE");

    let canary = l.root.join("canary");
    fs::write(&canary, "OUTSIDE").unwrap();
    let home = std::env::var("HOME").unwrap();
    for path in [
        canary.display().to_string(),
        "/etc/hosts".into(),
        format!("{home}/.zshrc"),
    ] {
        let out = cat(&l, &path);
        assert!(
            !out.status.success(),
            "{path} was readable: {}",
            stdout(&out)
        );
        assert!(
            stderr(&out).contains("Operation not permitted")
                || stderr(&out).contains("No such file"),
            "{path}: {}",
            stderr(&out)
        );
        assert!(!stdout(&out).contains("OUTSIDE"));
    }
}

#[test]
#[ignore = "macOS only, run by the vmmjail job"]
fn a_socket_directory_others_can_enter_is_refused() {
    let l = layout("seatbelt-sock");
    fs::set_permissions(&l.sockets, fs::Permissions::from_mode(0o755)).unwrap();
    let out = cat(&l, "/dev/null");
    assert_eq!(code(&out), 125, "{}", stderr(&out));
}

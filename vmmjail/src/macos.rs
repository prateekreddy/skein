//! The macOS jail: the VMM runs under `vmmjail/macos/vmm.sb`, a deny-default Seatbelt profile that
//! allows only the image, the share, the socket directory and what dyld loads it with.
//!
//! `tests/seatbelt.rs` checks it with a stand-in on a hosted macOS runner; libkrun under it is not
//! tested, since those runners have no nested virtualisation, and is the Mac trial's to check
//! (own-the-vm.md §10). It applies the profile through `sandbox-exec`, which is deprecated but still shipped; the host
//! program will call `sandbox_init` with the same profile before it boots the guest, once it
//! exists. Namespaces, Landlock, seccomp and cgroups have no macOS counterpart; Hypervisor.framework
//! is reached through the binary's `com.apple.security.hypervisor` entitlement.

use crate::Config;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;

const PROFILE: &str = include_str!("../macos/vmm.sb");

pub fn run(cfg: &Config) -> Result<u8, String> {
    let canon = |p: &std::path::Path, flag: &str| {
        std::fs::canonicalize(p).map_err(|e| format!("{flag} {}: {e}", p.display()))
    };
    let image = canon(&cfg.image, "--image")?;
    let share = canon(&cfg.share, "--share")?;
    let sockets = canon(&cfg.sockets, "--sockets")?;
    let m = std::fs::metadata(&sockets).map_err(|e| e.to_string())?;
    if m.uid() != unsafe { libc::geteuid() } || m.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "--sockets {} must be this user's, mode 0700",
            sockets.display()
        ));
    }
    // PROGRAM names a path in the image, as on Linux, where it is the jail's root.
    let program = image.join(cfg.program.trim_start_matches('/'));
    // Each disk is one more literal the profile allows to be read and written, appended to it:
    // Seatbelt parameters are single strings, so a list cannot be passed as one.
    let mut profile = PROFILE.to_string();
    for d in &cfg.disks {
        let d = canon(d, "--disk")?;
        if !d.is_file() {
            return Err(format!("--disk {} is not a regular file", d.display()));
        }
        let s = d.to_str().ok_or("a --disk path must be UTF-8")?;
        if s.contains(['"', '\\']) {
            return Err(format!(
                "--disk {s:?}: a path with a quote or backslash cannot be named"
            ));
        }
        profile.push_str(&format!(
            "\n(allow file-read* file-write-data (literal \"{s}\"))\n"
        ));
    }
    let param = |k: &str, v: &std::path::Path| format!("{k}={}", v.display());
    let err = std::process::Command::new("/usr/bin/sandbox-exec")
        .arg("-D")
        .arg(param("IMAGE", &image))
        .arg("-D")
        .arg(param("SHARE", &share))
        .arg("-D")
        .arg(param("SOCKETS", &sockets))
        .arg("-D")
        .arg(param("PROGRAM", &program))
        .arg("-p")
        .arg(&profile)
        .arg(&program)
        .args(&cfg.args)
        .env_clear()
        .envs(cfg.env.iter().filter_map(|kv| kv.split_once('=')))
        .exec();
    Err(format!("exec sandbox-exec: {err}"))
}

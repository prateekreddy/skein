//! `skein-vmmjail`: start the VM's monitor process (the VMM, libkrun's host process) inside a jail.
//!
//! libkrun's own security model says the VMM acts for the guest with the host permissions of its
//! process, so a guest that escapes into the VMM gets whatever that process can reach. This program
//! makes that as little as possible. docs/decisions/the-vmm-is-jailed.md says what the jail holds
//! and why; the code here is the only description of how.
//!
//! ```text
//! skein-vmmjail --image DIR --share DIR --sockets DIR [--disk FILE]... [options] -- PROGRAM [ARGS...]
//! ```
//!
//! PROGRAM is a path inside the jail's root, which is built from the image directory's entries.
//! Each `--disk` is a disk image the VM writes, bound read-write at `/disks/<its file name>`.
//! `skein-vmmjail --allowlist` prints the seccomp allowlist by name, then the calls answered ENOSYS.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

use std::path::PathBuf;
use std::process::ExitCode;

/// Whether a system call off the allowlist kills the VMM or is only logged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeccompMode {
    /// Off-list calls kill the whole process with SIGSYS.
    Enforce,
    /// Off-list calls are allowed and logged by the kernel, to derive the list from a real run.
    Log,
}

/// What the jail is asked to run, and with what limits.
#[derive(Debug)]
pub struct Config {
    pub image: PathBuf,
    pub share: PathBuf,
    pub sockets: PathBuf,
    /// Disk images bound read-write at `/disks/<file name>`: regular files only.
    pub disks: Vec<PathBuf>,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<String>,
    pub seccomp: SeccompMode,
    /// `cpu.max`, as the kernel reads it: "QUOTA PERIOD" in microseconds, or "max PERIOD".
    pub cpu_max: String,
    pub memory_max: u64,
    pub pids_max: u64,
    pub nofile: u64,
    /// Bind `/dev/kvm` into the jail. Off only for stand-ins on a machine without KVM.
    pub kvm: bool,
    /// Run without cgroup limits. Only for a machine that gives this user no delegated cgroup;
    /// the jail says so on stderr every time.
    pub no_cgroup: bool,
}

const USAGE: &str = "usage: skein-vmmjail --image DIR --share DIR --sockets DIR [--disk FILE]... \
[--seccomp enforce|log] [--cpu-max 'QUOTA PERIOD'] [--memory-max BYTES] [--pids-max N] \
[--nofile N] [--env K=V]... [--no-kvm] [--no-cgroup] -- PROGRAM [ARGS...]";

fn parse(mut argv: impl Iterator<Item = String>) -> Result<Config, String> {
    let mut image = None;
    let mut share = None;
    let mut sockets = None;
    let mut cfg = Config {
        image: PathBuf::new(),
        share: PathBuf::new(),
        sockets: PathBuf::new(),
        disks: Vec::new(),
        program: String::new(),
        args: Vec::new(),
        env: Vec::new(),
        seccomp: SeccompMode::Enforce,
        cpu_max: "200000 100000".into(),
        memory_max: 4 << 30,
        pids_max: 512,
        nofile: 8192,
        kvm: true,
        no_cgroup: false,
    };
    let value = |argv: &mut dyn Iterator<Item = String>, flag: &str| {
        argv.next().ok_or_else(|| format!("{flag} needs a value"))
    };
    let number = |s: String, flag: &str| {
        s.parse::<u64>()
            .map_err(|_| format!("{flag} takes a whole number, not {s:?}"))
    };
    while let Some(arg) = argv.next() {
        match arg.as_str() {
            "--image" => image = Some(PathBuf::from(value(&mut argv, &arg)?)),
            "--share" => share = Some(PathBuf::from(value(&mut argv, &arg)?)),
            "--sockets" => sockets = Some(PathBuf::from(value(&mut argv, &arg)?)),
            "--disk" => cfg.disks.push(PathBuf::from(value(&mut argv, &arg)?)),
            "--seccomp" => {
                cfg.seccomp = match value(&mut argv, &arg)?.as_str() {
                    "enforce" => SeccompMode::Enforce,
                    "log" => SeccompMode::Log,
                    other => return Err(format!("--seccomp is enforce or log, not {other:?}")),
                }
            }
            "--cpu-max" => cfg.cpu_max = value(&mut argv, &arg)?,
            "--memory-max" => cfg.memory_max = number(value(&mut argv, &arg)?, &arg)?,
            "--pids-max" => cfg.pids_max = number(value(&mut argv, &arg)?, &arg)?,
            "--nofile" => cfg.nofile = number(value(&mut argv, &arg)?, &arg)?,
            "--env" => {
                let kv = value(&mut argv, &arg)?;
                if !kv.contains('=') {
                    return Err(format!("--env takes K=V, not {kv:?}"));
                }
                cfg.env.push(kv);
            }
            "--no-kvm" => cfg.kvm = false,
            "--no-cgroup" => cfg.no_cgroup = true,
            "--" => {
                cfg.program = argv.next().ok_or("no PROGRAM after --")?;
                cfg.args = argv.collect();
                break;
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    cfg.image = image.ok_or("--image is required")?;
    cfg.share = share.ok_or("--share is required")?;
    cfg.sockets = sockets.ok_or("--sockets is required")?;
    if cfg.program.is_empty() {
        return Err("no PROGRAM given after --".into());
    }
    if !cfg.program.starts_with('/') {
        return Err(format!(
            "PROGRAM is a path inside the jail and must be absolute, not {:?}",
            cfg.program
        ));
    }
    Ok(cfg)
}

fn main() -> ExitCode {
    // The seccomp allowlist by name, one per line, and `NAME ENOSYS` for each answered call, for `ci/derive-seccomp.py` to compare a fresh
    // trace with, and for a reader to audit.
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some("--allowlist") {
        for (name, _) in linux::seccomp::allowlist() {
            println!("{name}");
        }
        for (name, _) in linux::seccomp::answered() {
            println!("{name} ENOSYS");
        }
        return ExitCode::SUCCESS;
    }
    let cfg = match parse(std::env::args().skip(1)) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("skein-vmmjail: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    #[cfg(target_os = "linux")]
    let outcome = linux::run(&cfg);
    #[cfg(target_os = "macos")]
    let outcome = macos::run(&cfg);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let outcome: Result<u8, String> = Err("no jail is written for this platform yet".into());
    match outcome {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("skein-vmmjail: {e}");
            ExitCode::from(125)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> impl Iterator<Item = String> {
        s.iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn a_relative_program_is_refused_because_it_would_be_resolved_outside_the_jail() {
        let e = parse(args(&[
            "--image",
            "/i",
            "--share",
            "/s",
            "--sockets",
            "/k",
            "--",
            "vmm",
        ]))
        .unwrap_err();
        assert!(e.contains("must be absolute"), "{e}");
    }

    #[test]
    fn enforce_is_the_default_and_log_must_be_asked_for() {
        let base = ["--image", "/i", "--share", "/s", "--sockets", "/k"];
        let cfg = parse(args(&[&base[..], &["--", "/vmm"]].concat())).unwrap();
        assert_eq!(cfg.seccomp, SeccompMode::Enforce);
        let cfg = parse(args(
            &[&base[..], &["--seccomp", "log", "--", "/vmm", "a"]].concat(),
        ))
        .unwrap();
        assert_eq!(cfg.seccomp, SeccompMode::Log);
        assert_eq!(cfg.args, vec!["a".to_string()]);
    }
}

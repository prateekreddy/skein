//! cgroup v2 limits for the jailed program: cpu, memory with no swap, and pids.
//!
//! The jail asks for nothing privileged. It runs in a cgroup delegated to this user, the way
//! `systemd-run --user --scope -p Delegate=yes` makes one, and builds inside it:
//!
//! ```text
//! <delegated>/                 controllers cpu, memory and pids enabled for children
//!   supervisor/                this launcher, moved here so <delegated> holds no process itself
//!   vmm-<pid>/                 the jailed program, cloned straight into it, with the limits
//! ```
//!
//! cgroup v2 lets a cgroup enable controllers for its children only while it holds no process of
//! its own, which is why the launcher first steps into `supervisor/`.

use crate::Config;
use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};

pub struct Jail {
    dir: PathBuf,
    fd: OwnedFd,
}

fn write(p: &Path, s: &str) -> Result<(), String> {
    fs::write(p, s).map_err(|e| format!("write {s:?} to {}: {e}", p.display()))
}

/// This process's own cgroup directory, from `/proc/self/cgroup`'s v2 line.
fn own() -> Result<PathBuf, String> {
    let s =
        fs::read_to_string("/proc/self/cgroup").map_err(|e| format!("/proc/self/cgroup: {e}"))?;
    let rel = s
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .ok_or("no cgroup v2 line in /proc/self/cgroup: the jail needs the unified hierarchy")?;
    Ok(Path::new("/sys/fs/cgroup").join(rel.trim_start_matches('/')))
}

impl Jail {
    pub fn create(cfg: &Config) -> Result<Jail, String> {
        let mut base = own()?;
        // A second jail started from the same delegated cgroup finds its launcher already moved.
        if base.file_name().is_some_and(|n| n == "supervisor") {
            base.pop();
        }
        let controllers = fs::read_to_string(base.join("cgroup.controllers")).unwrap_or_default();
        let missing: Vec<&str> = ["cpu", "memory", "pids"]
            .into_iter()
            .filter(|c| !controllers.split_whitespace().any(|have| have == *c))
            .collect();
        let delegated = unsafe {
            libc::access(
                std::ffi::CString::new(
                    base.join("cgroup.subtree_control")
                        .as_os_str()
                        .as_encoded_bytes(),
                )
                .unwrap()
                .as_ptr(),
                libc::W_OK,
            )
        } == 0;
        if !missing.is_empty() || !delegated {
            return Err(format!(
                "{} is not a cgroup delegated to this user with cpu, memory and pids \
                 (missing: {missing:?}, writable: {delegated}). Start the jail under \
                 `systemd-run --user --scope -p Delegate=yes`, or pass --no-cgroup to run without limits",
                base.display()
            ));
        }
        let supervisor = base.join("supervisor");
        if !supervisor.exists() {
            fs::create_dir(&supervisor)
                .map_err(|e| format!("mkdir {}: {e}", supervisor.display()))?;
        }
        write(
            &supervisor.join("cgroup.procs"),
            &std::process::id().to_string(),
        )?;
        write(&base.join("cgroup.subtree_control"), "+cpu +memory +pids")?;

        let dir = base.join(format!("vmm-{}", std::process::id()));
        fs::create_dir(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let jail = Jail {
            fd: open_dir(&dir)?,
            dir,
        };
        write(&jail.dir.join("cpu.max"), &cfg.cpu_max)?;
        write(&jail.dir.join("memory.max"), &cfg.memory_max.to_string())?;
        // Absent on a kernel built without swap accounting, where there is no swap to forbid.
        if jail.dir.join("memory.swap.max").exists() {
            write(&jail.dir.join("memory.swap.max"), "0")?;
        }
        write(&jail.dir.join("memory.oom.group"), "1")?;
        write(&jail.dir.join("pids.max"), &cfg.pids_max.to_string())?;
        Ok(jail)
    }

    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// How many times the memory limit killed something in this cgroup.
    pub fn oom_kills(&self) -> u64 {
        fs::read_to_string(self.dir.join("memory.events"))
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("oom_kill "))
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(0)
    }
}

impl Drop for Jail {
    /// The jailed program is PID 1 of its namespace, so when it ends the kernel kills the rest; the
    /// cgroup empties a moment later and can then be removed.
    fn drop(&mut self) {
        for _ in 0..200 {
            let events = fs::read_to_string(self.dir.join("cgroup.events")).unwrap_or_default();
            if events.lines().any(|l| l == "populated 0") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

fn open_dir(p: &Path) -> Result<OwnedFd, String> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(format!(
            "open {}: {}",
            p.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

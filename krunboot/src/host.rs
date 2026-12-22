//! `skein-krun up`: everything the host does to start the fleet VM, as the person, with nothing
//! privileged. Each step is one a person could type themselves, and `up` prints each command it
//! runs before it runs it.
//!
//! 1. Check the release: `skein-fleet.{vmlinuz,initrd,raw,cmdline}` (image/README.md), and which
//!    of libkrun's formats the kernel is (`kernel.rs`).
//! 2. Lay out `<state>/jail/`, the jail's image: this binary and the fleet's three files, linked
//!    (or copied when the state directory is on another file system). Every entry there is visible,
//!    read-only, to the VMM, so the directory is rebuilt from nothing at every start.
//! 3. Make the data volumes that are missing (`volumes.rs`).
//! 4. Start the network helper with its socket in the socket directory, and nothing else:
//!    - Linux: passt, forwarding each `--port` from host loopback only (`127.0.0.1/PORT`), with
//!      `--no-map-gw`, so the guest cannot reach the host's own loopback through the gateway
//!      address, and no UDP forward;
//!    - macOS: gvproxy in vfkit mode, its API on a unix socket beside it, its default SSH forward
//!      off (`-ssh-port -1`), and each `--port` exposed on 127.0.0.1 through that API.
//! 5. Start `skein-vmmjail` with this binary inside as `vmm`. On Linux it runs in a cgroup
//!    `systemd-run --user --scope -p Delegate=yes` makes, with cpu, memory and pids limits.
//! 6. Wait for the jail to end, end the helper, and exit with the jail's code.

use crate::kernel;
use crate::volumes;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "macos"))]
pub const PASST_SOCK: &str = "passt.sock";
#[cfg(target_os = "macos")]
pub const GVPROXY_SOCK: &str = "gvproxy.sock";
#[cfg(target_os = "macos")]
pub const GVPROXY_API: &str = "gvproxy-api.sock";

/// The release files `image/build.sh` writes, by the name the jail gives each one.
const RELEASE: [(&str, &str); 3] = [
    ("skein-fleet.vmlinuz", "fleet.vmlinuz"),
    ("skein-fleet.initrd", "fleet.initrd"),
    ("skein-fleet.raw", "fleet.raw"),
];
const PROGRAM: &str = "skein-krun";

#[derive(Debug)]
pub struct Config {
    pub release: PathBuf,
    pub state: PathBuf,
    pub share: PathBuf,
    pub sockets: PathBuf,
    pub cpus: u8,
    pub memory_mib: u32,
    pub volume_bytes: u64,
    pub ports: Vec<u16>,
    pub cmdline_append: String,
    pub jail: PathBuf,
    pub seccomp_log: bool,
    pub passt: PathBuf,
    pub gvproxy: PathBuf,
    pub scope: bool,
    /// Extra files bound read-only into the jail's root, beside the fleet's (the boot test's
    /// canary).
    pub jail_files: Vec<PathBuf>,
}

/// `<state>/sockets`. Not `$XDG_RUNTIME_DIR`: Ubuntu's AppArmor profile for passt lets it make its
/// socket only under `/tmp` and the person's home (it refused `/run/user/<uid>` on GitHub's
/// ubuntu-24.04 runner), and the state directory is in the home.
fn default_sockets(state: &Path) -> PathBuf {
    state.join("sockets")
}

pub fn parse(args: Vec<String>) -> Result<Config, String> {
    let mut it = args.into_iter();
    let (mut release, mut state, mut share, mut sockets) = (None, None, None, None);
    let mut cfg = Config {
        release: PathBuf::new(),
        state: PathBuf::new(),
        share: PathBuf::new(),
        sockets: PathBuf::new(),
        cpus: 2,
        memory_mib: 4096,
        volume_bytes: 64 << 30,
        ports: Vec::new(),
        cmdline_append: String::new(),
        jail: PathBuf::from("skein-vmmjail"),
        seccomp_log: false,
        passt: PathBuf::from("passt"),
        gvproxy: PathBuf::from("gvproxy"),
        scope: true,
        jail_files: Vec::new(),
    };
    fn val(it: &mut std::vec::IntoIter<String>, f: &str) -> Result<String, String> {
        it.next().ok_or_else(|| format!("{f} needs a value"))
    }
    fn num<T: std::str::FromStr>(s: String, f: &str) -> Result<T, String> {
        s.parse()
            .map_err(|_| format!("{f} takes a whole number, not {s:?}"))
    }
    while let Some(a) = it.next() {
        match a.as_str() {
            "--release" => release = Some(PathBuf::from(val(&mut it, &a)?)),
            "--state" => state = Some(PathBuf::from(val(&mut it, &a)?)),
            "--share" => share = Some(PathBuf::from(val(&mut it, &a)?)),
            "--sockets" => sockets = Some(PathBuf::from(val(&mut it, &a)?)),
            "--cpus" => cfg.cpus = num(val(&mut it, &a)?, &a)?,
            "--memory" => cfg.memory_mib = num(val(&mut it, &a)?, &a)?,
            "--volume-size" => cfg.volume_bytes = num::<u64>(val(&mut it, &a)?, &a)? << 30,
            "--port" => cfg.ports.push(num(val(&mut it, &a)?, &a)?),
            "--cmdline-append" => cfg.cmdline_append = val(&mut it, &a)?,
            "--jail" => cfg.jail = PathBuf::from(val(&mut it, &a)?),
            "--seccomp" => {
                cfg.seccomp_log = match val(&mut it, &a)?.as_str() {
                    "enforce" => false,
                    "log" => true,
                    other => return Err(format!("--seccomp is enforce or log, not {other:?}")),
                }
            }
            "--passt" => cfg.passt = PathBuf::from(val(&mut it, &a)?),
            "--gvproxy" => cfg.gvproxy = PathBuf::from(val(&mut it, &a)?),
            "--no-scope" => cfg.scope = false,
            "--jail-file" => cfg.jail_files.push(PathBuf::from(val(&mut it, &a)?)),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    cfg.release = release.ok_or("--release is required")?;
    cfg.state = state.ok_or("--state is required")?;
    cfg.share = share.ok_or("--share is required")?;
    cfg.sockets = sockets.unwrap_or_else(|| default_sockets(&cfg.state));
    if cfg.cpus == 0 || cfg.memory_mib < 256 {
        return Err("--cpus must be at least 1 and --memory at least 256".into());
    }
    if cfg.ports.is_empty() {
        // The cockpit's port.
        cfg.ports.push(7878);
    }
    Ok(cfg)
}

/// Link `from` to `to`, or copy it when they are on different file systems.
fn place(from: &Path, to: &Path) -> Result<(), String> {
    if fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("copy {} to {}: {e}", from.display(), to.display()))
}

/// Build `<state>/jail/` from nothing: the jail binds every entry it finds there.
fn lay_out_jail(cfg: &Config) -> Result<PathBuf, String> {
    let jail = cfg.state.join("jail");
    if jail.exists() {
        fs::remove_dir_all(&jail).map_err(|e| format!("clear {}: {e}", jail.display()))?;
    }
    fs::create_dir_all(&jail).map_err(|e| format!("mkdir {}: {e}", jail.display()))?;
    for (from, to) in RELEASE {
        place(&cfg.release.join(from), &jail.join(to))?;
    }
    let me = std::env::current_exe().map_err(|e| format!("find this program: {e}"))?;
    place(&me, &jail.join(PROGRAM))?;
    for f in &cfg.jail_files {
        let name = f
            .file_name()
            .ok_or(format!("--jail-file {} has no name", f.display()))?;
        place(f, &jail.join(name))?;
    }
    Ok(jail)
}

/// The socket directory, made 0700 if missing; the jail refuses it otherwise.
fn socket_dir(p: &Path) -> Result<(), String> {
    fs::create_dir_all(p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
    fs::set_permissions(p, fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("chmod 0700 {}: {e}", p.display()))
}

fn show(c: &Command) -> String {
    let mut s = c.get_program().to_string_lossy().into_owned();
    for a in c.get_args() {
        let a = a.to_string_lossy();
        if a.contains([' ', '\'', '"']) || a.is_empty() {
            s.push_str(&format!(" '{}'", a.replace('\'', r"'\''")));
        } else {
            s.push(' ');
            s.push_str(&a);
        }
    }
    s
}

fn spawn(mut c: Command, what: &str) -> Result<Child, String> {
    eprintln!("skein-krun: {}", show(&c));
    c.spawn().map_err(|e| format!("start {what}: {e}"))
}

fn wait_for(p: &Path, child: &mut Child, what: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !p.exists() {
        if let Ok(Some(st)) = child.try_wait() {
            return Err(format!(
                "{what} exited ({st}) before it made {}",
                p.display()
            ));
        }
        if Instant::now() > deadline {
            return Err(format!("{what} made no {} in 15 s", p.display()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// The arguments passt is started with. Only `--port`s are forwarded, and only from 127.0.0.1.
#[cfg(not(target_os = "macos"))]
pub fn passt_args(sock: &Path, ports: &[u16]) -> Vec<String> {
    let mut a: Vec<String> = [
        "--foreground",
        "--one-off",
        "--socket",
        &sock.display().to_string(),
        "--no-map-gw",
        "--udp-ports",
        "none",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for p in ports {
        a.push("--tcp-ports".into());
        a.push(format!("127.0.0.1/{p}"));
    }
    a
}

/// The nameservers a `resolv.conf` names.
#[cfg(not(target_os = "macos"))]
pub fn nameservers(resolv: &str) -> Vec<String> {
    resolv
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect()
}

/// The DNS servers to give the guest, when passt would find none of its own: passt skips a
/// loopback nameserver (it is the host's, and the guest cannot reach the host's loopback), which is
/// all `/etc/resolv.conf` holds under systemd-resolved, so the guest got no DNS on GitHub's
/// ubuntu-24.04 runner. resolved writes the real upstreams to `/run/systemd/resolve/resolv.conf`.
#[cfg(not(target_os = "macos"))]
pub fn guest_dns(etc: &str, resolved: Option<&str>) -> Vec<String> {
    let loopback = |a: &String| a.starts_with("127.") || a == "::1";
    let own = nameservers(etc);
    if own.iter().any(|a| !loopback(a)) {
        return Vec::new();
    }
    resolved
        .map(nameservers)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| !loopback(a))
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn start_network(cfg: &Config) -> Result<Child, String> {
    let sock = cfg.sockets.join(PASST_SOCK);
    let _ = fs::remove_file(&sock);
    let mut c = Command::new(&cfg.passt);
    c.args(passt_args(&sock, &cfg.ports)).stdin(Stdio::null());
    let dns = guest_dns(
        &fs::read_to_string("/etc/resolv.conf").unwrap_or_default(),
        fs::read_to_string("/run/systemd/resolve/resolv.conf")
            .ok()
            .as_deref(),
    );
    for d in dns {
        c.arg("--dns").arg(d);
    }
    // passt's own debug log, apart from libkrun's (whose debug level logs every request).
    if std::env::var_os("SKEIN_KRUN_PASST_DEBUG").is_some() {
        c.arg("--debug");
    }
    let mut child = spawn(c, "passt")?;
    wait_for(&sock, &mut child, "passt")?;
    Ok(child)
}

/// gvproxy, and each port exposed through its API socket. gvproxy's API is plain HTTP over that
/// unix socket, so this speaks it directly rather than bringing an HTTP client in.
#[cfg(target_os = "macos")]
fn start_network(cfg: &Config) -> Result<Child, String> {
    use std::io::{Read, Write};
    let sock = cfg.sockets.join(GVPROXY_SOCK);
    let api = cfg.sockets.join(GVPROXY_API);
    let _ = fs::remove_file(&sock);
    let _ = fs::remove_file(&api);
    let mut c = Command::new(&cfg.gvproxy);
    c.arg("-listen-vfkit")
        .arg(format!("unixgram://{}", sock.display()))
        .arg("-listen")
        .arg(format!("unix://{}", api.display()))
        .args(["-ssh-port", "-1"])
        .stdin(Stdio::null());
    let mut child = spawn(c, "gvproxy")?;
    wait_for(&api, &mut child, "gvproxy")?;
    wait_for(&sock, &mut child, "gvproxy")?;
    for p in &cfg.ports {
        let body =
            format!(r#"{{"local":"127.0.0.1:{p}","remote":"192.168.127.2:{p}","protocol":"tcp"}}"#);
        let req = format!(
            "POST /services/forwarder/expose HTTP/1.1\r\nHost: gvproxy\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let mut s = std::os::unix::net::UnixStream::connect(&api)
            .map_err(|e| format!("{}: {e}", api.display()))?;
        s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut reply = String::new();
        s.read_to_string(&mut reply).map_err(|e| e.to_string())?;
        if !reply.starts_with("HTTP/1.1 200") {
            return Err(format!(
                "gvproxy refused to expose port {p}: {}",
                reply.lines().next().unwrap_or("")
            ));
        }
    }
    Ok(child)
}

/// Where the VMM finds a file: in the jail's root on Linux, at its real path on macOS, where the
/// Seatbelt profile allows the real paths.
fn inside(jail_path: &str, real: &Path) -> String {
    if cfg!(target_os = "linux") {
        jail_path.to_string()
    } else {
        real.display().to_string()
    }
}

pub fn up(cfg: &Config) -> Result<u8, String> {
    let t0 = Instant::now();
    let kernel_bytes = fs::read(cfg.release.join("skein-fleet.vmlinuz"))
        .map_err(|e| format!("{}: {e}", cfg.release.join("skein-fleet.vmlinuz").display()))?;
    let format = kernel::detect(&kernel_bytes)?;
    drop(kernel_bytes);
    let mut cmdline = fs::read_to_string(cfg.release.join("skein-fleet.cmdline"))
        .map_err(|e| format!("{}: {e}", cfg.release.join("skein-fleet.cmdline").display()))?
        .trim()
        .to_string();
    if !cfg.cmdline_append.is_empty() {
        cmdline.push(' ');
        cmdline.push_str(&cfg.cmdline_append);
    }

    fs::create_dir_all(&cfg.state).map_err(|e| format!("mkdir {}: {e}", cfg.state.display()))?;
    let jail = lay_out_jail(cfg)?;
    let vols = volumes::ensure(&cfg.state.join("volumes"), cfg.volume_bytes)?;
    socket_dir(&cfg.sockets)?;
    let mut helper = start_network(cfg)?;

    let mut c = if cfg.scope && cfg!(target_os = "linux") {
        let mut c = Command::new("systemd-run");
        c.args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "-p",
            "Delegate=yes",
            "--",
        ]);
        c.arg(&cfg.jail);
        c
    } else {
        Command::new(&cfg.jail)
    };
    c.arg("--image").arg(&jail);
    c.arg("--share").arg(&cfg.share);
    c.arg("--sockets").arg(&cfg.sockets);
    for v in &vols {
        c.arg("--disk").arg(v);
    }
    // Guest RAM, plus room for the VMM itself and the page cache of its disk reads.
    let memory_max = (u64::from(cfg.memory_mib) + 1024) << 20;
    c.arg("--memory-max").arg(memory_max.to_string());
    c.arg("--cpu-max")
        .arg(format!("{} 100000", u64::from(cfg.cpus) * 100_000));
    c.arg("--pids-max").arg("1024");
    if cfg.seccomp_log {
        c.args(["--seccomp", "log"]);
    }
    if let Ok(level) = std::env::var("SKEIN_KRUN_LOG") {
        c.arg("--env").arg(format!("SKEIN_KRUN_LOG={level}"));
    }
    c.arg("--");
    c.arg(inside(&format!("/{PROGRAM}"), &jail.join(PROGRAM)));
    c.arg("vmm");
    let file = |name: &str| inside(&format!("/{name}"), &jail.join(name));
    c.arg("--kernel").arg(file("fleet.vmlinuz"));
    c.arg("--kernel-format").arg(format.name());
    c.arg("--initrd").arg(file("fleet.initrd"));
    c.arg("--root").arg(file("fleet.raw"));
    c.arg("--cmdline").arg(&cmdline);
    for (v, path) in volumes::VOLUMES.iter().zip(&vols) {
        let at = inside(&format!("/disks/{}", v.file), path);
        c.arg("--volume").arg(format!("{}={at}", v.label));
    }
    c.arg("--share").arg(inside("/share", &cfg.share));
    c.arg("--sockets").arg(inside("/sockets", &cfg.sockets));
    c.arg("--cpus").arg(cfg.cpus.to_string());
    c.arg("--memory").arg(cfg.memory_mib.to_string());
    c.stdin(Stdio::null());

    eprintln!(
        "skein-krun: kernel format {format}; prepared in {} ms",
        t0.elapsed().as_millis()
    );
    let status = spawn(c, "the jail")
        .and_then(|mut j| j.wait().map_err(|e| format!("wait for the jail: {e}")));
    let _ = helper.kill();
    let _ = helper.wait();
    let status = status?;
    eprintln!("skein-krun: the VM ended: {status}");
    Ok(match status.code() {
        Some(c) => c as u8,
        None => 128 + std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or(0) as u8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_cockpit_port_is_forwarded_when_none_is_named() {
        let c = parse(args(&["--release", "/r", "--state", "/s", "--share", "/h"])).unwrap();
        assert_eq!(c.ports, vec![7878]);
        assert_eq!((c.cpus, c.memory_mib), (2, 4096));
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn passt_forwards_from_host_loopback_only_and_keeps_the_host_loopback_out_of_reach() {
        let a = passt_args(Path::new("/k/passt.sock"), &[7878, 4173]);
        let tcp: Vec<&String> = a
            .iter()
            .zip(a.iter().skip(1))
            .filter(|(f, _)| *f == "--tcp-ports")
            .map(|(_, v)| v)
            .collect();
        assert_eq!(tcp, ["127.0.0.1/7878", "127.0.0.1/4173"]);
        assert!(a.contains(&"--no-map-gw".to_string()));
        let udp = a.iter().position(|x| x == "--udp-ports").unwrap();
        assert_eq!(a[udp + 1], "none");
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn a_host_behind_resolved_gives_the_guest_resolveds_upstreams() {
        let stub = "# stub\nnameserver 127.0.0.53\noptions edns0\n";
        let real = "nameserver 168.63.129.16\nnameserver 127.0.0.1\nsearch x\n";
        assert_eq!(guest_dns(stub, Some(real)), ["168.63.129.16"]);
        // A host whose own resolver is reachable needs nothing: passt hands it on.
        assert!(guest_dns("nameserver 10.0.0.2\n", Some(real)).is_empty());
        assert!(guest_dns(stub, None).is_empty());
    }

    #[test]
    fn nonsense_is_refused_before_anything_starts() {
        let base = ["--release", "/r", "--state", "/s", "--share", "/h"];
        assert!(parse(args(&[&base[..], &["--cpus", "0"]].concat())).is_err());
        assert!(parse(args(&[&base[..], &["--seccomp", "off"]].concat())).is_err());
        assert!(parse(args(&[&base[..], &["--port", "99999"]].concat())).is_err());
        assert!(parse(args(&["--state", "/s", "--share", "/h"])).is_err());
    }
}

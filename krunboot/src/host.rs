//! `skein-krun up`: everything the host does to start the fleet VM, as the person, with nothing
//! privileged. Each step is one a person could type themselves, and `up` prints each command it
//! runs before it runs it.
//!
//! 0. Take the volumes, so no VM starts beside one that still has them open (`volumes.rs`).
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
//!    - macOS: gvproxy in vfkit mode, on a configuration file of skein's own ([`gvproxy_config`])
//!      that forwards each `--port` from 127.0.0.1 and gives the guest no way to the host's
//!      loopback and none to change what is forwarded.
//!
//!    One more forward is made, from a loopback port picked at this start to the guest's machine
//!    port, where nothing listens until the person lets their other machines in (`letin.rs`).
//! 5. Start `skein-vmmjail` with this binary inside as `vmm`. On Linux it runs in a delegated
//!    cgroup, with cpu, memory and pids limits: the fleet service's own (`--delegated`), so that
//!    systemd stops the VM with the service and never before it, or, started by hand, one that
//!    `systemd-run --user --scope -p Delegate=yes` makes.
//! 6. While it runs, open the machine port on this computer's network addresses when the guest asks,
//!    and close it when it takes that back (`letin.rs`).
//! 7. Wait for the jail to end, end the helper, and exit with the jail's code. Told to end
//!    (SIGTERM, which is all launchd says at a logout), power the guest off first. When the helper
//!    ends before the VM, the VM has no network and cannot be given another, so it is powered off
//!    and `up` fails, which has the service start both again.

use crate::control;
use crate::kernel;
use crate::letin::{self, LetIn};
use crate::volumes;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "macos"))]
pub const PASST_SOCK: &str = "passt.sock";
#[cfg(any(test, target_os = "macos"))]
pub const GVPROXY_SOCK: &str = "gvproxy.sock";

/// The release files `image/build.sh` writes, by the name the jail gives each one.
const RELEASE: [(&str, &str); 3] = [
    ("skein-fleet.vmlinuz", "fleet.vmlinuz"),
    ("skein-fleet.initrd", "fleet.initrd"),
    ("skein-fleet.raw", "fleet.raw"),
];
const PROGRAM: &str = "skein-krun";

/// The delegated cgroup the jail runs in, on Linux.
#[derive(Debug, PartialEq, Eq)]
pub enum Cgroup {
    /// One `systemd-run` makes.
    Scope,
    /// The one this process was started in, which is the service's and holds nothing else.
    Service,
    /// Whatever the jail command given arranges (the boot test's, under strace).
    Caller,
}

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
    pub cgroup: Cgroup,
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
        cgroup: Cgroup::Scope,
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
            "--no-scope" => cfg.cgroup = Cgroup::Caller,
            "--delegated" => cfg.cgroup = Cgroup::Service,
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

/// The arguments passt is started with. Only `--port`s are forwarded, and `let_in` to the guest's
/// machine port, and only from 127.0.0.1.
#[cfg(not(target_os = "macos"))]
pub fn passt_args(sock: &Path, ports: &[u16], let_in: u16) -> Vec<String> {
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
    a.push("--tcp-ports".into());
    a.push(format!("127.0.0.1/{let_in}:{}", letin::PORT));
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
fn start_network(cfg: &Config, let_in: u16) -> Result<Child, String> {
    let sock = cfg.sockets.join(PASST_SOCK);
    let _ = fs::remove_file(&sock);
    let mut c = Command::new(&cfg.passt);
    c.args(passt_args(&sock, &cfg.ports, let_in))
        .stdin(Stdio::null());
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

/// A YAML double-quoted string.
#[cfg(any(test, target_os = "macos"))]
fn yaml(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The configuration gvproxy runs on (v0.9.1, the version fleet-release.yml pins). Without a file
/// it gives the guest the host's loopback, at 192.168.127.254 and by the names
/// `host.docker.internal` and `host.containers.internal`, and an API on the gateway's port 80 that
/// opens and closes ports and unix sockets on the host. What the file does about each:
///
/// - **the names** (`dns`) are left out, and a file without them has none;
/// - **the address translation** (`nat`) cannot be left out, because an empty one is filled in with
///   the default. So it holds entries of skein's own, which send the two addresses that could mean
///   the host to 192.0.2.1, an address reserved for documentation that no machine has. 0.0.0.0 is
///   one of them because a connection to it is one to the host itself. A packet for 127.0.0.0/8
///   needs no entry: gvproxy's network stack drops it on arrival;
/// - **the gateway's further addresses** (`gatewayVirtualIPs`) are filled in the same way, so this
///   names only the gateway's own;
/// - **the API** on the gateway's port 80 is always served, but with `api-token-file` every request
///   to it must carry the token. [`start_gvproxy`] makes one per start and tells nobody;
/// - **the forwards** are in the file, so gvproxy gets no control socket (`listen`) on the host
///   either.
///
/// gvproxy ignores a key it does not know, so a name misspelt here, or changed in a later version,
/// brings the default back without a word: read its `config.go` again before moving the pin. The
/// guest's own check is in ci/guest.sh.
#[cfg(any(test, target_os = "macos"))]
pub fn gvproxy_config(
    sock: &Path,
    token: &Path,
    ports: &[u16],
    let_in: u16,
    search: &[String],
) -> String {
    const GATEWAY: &str = "192.168.127.1";
    const GUEST: &str = "192.168.127.2";
    const HOST: &str = "192.168.127.254";
    const NOWHERE: &str = "192.0.2.1";
    let mac = crate::vmm::MAC.map(|b| format!("{b:02x}")).join(":");
    let list = |l: &[String]| {
        let l: Vec<String> = l.iter().map(|s| yaml(s)).collect();
        format!("[{}]", l.join(", "))
    };
    let mut c = format!(
        "# gvproxy's configuration, written by `skein-krun up` at every start.\n\
         api-token-file: {}\n\
         interfaces:\n  vfkit: {}\n\
         stack:\n  subnet: \"192.168.127.0/24\"\n  gatewayIP: \"{GATEWAY}\"\n  \
         deviceIP: \"{GUEST}\"\n  hostIP: \"{HOST}\"\n  \
         nat:\n    \"{HOST}\": \"{NOWHERE}\"\n    \"0.0.0.0\": \"{NOWHERE}\"\n  \
         gatewayVirtualIPs: [\"{GATEWAY}\"]\n  \
         dhcpStaticLeases:\n    \"{GUEST}\": \"{mac}\"\n  \
         dnsSearchDomains: {}\n  forwards:\n",
        yaml(&token.display().to_string()),
        yaml(&format!("unixgram://{}", sock.display())),
        list(search),
    );
    for p in ports {
        c.push_str(&format!("    \"127.0.0.1:{p}\": \"{GUEST}:{p}\"\n"));
    }
    c.push_str(&format!(
        "    \"127.0.0.1:{let_in}\": \"{GUEST}:{}\"\n",
        letin::PORT
    ));
    c
}

/// The search domains of the host's `resolv.conf`, which gvproxy reads for itself only when it has
/// no configuration file.
#[cfg(any(test, target_os = "macos"))]
pub fn search_domains(resolv: &str) -> Vec<String> {
    resolv
        .lines()
        .find_map(|l| l.strip_prefix("search "))
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Write `path` anew, readable by this user alone.
#[cfg(any(test, target_os = "macos"))]
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = fs::remove_file(path);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| format!("write {}: {e}", path.display()))
}

/// gvproxy, on [`gvproxy_config`]. Its files are in the state directory, which the VMM's jail does
/// not see, and the API's token is deleted once gvproxy has read it: nothing here uses that API.
#[cfg(any(test, target_os = "macos"))]
fn start_gvproxy(
    gvproxy: &Path,
    state: &Path,
    sockets: &Path,
    ports: &[u16],
    let_in: u16,
    search: &[String],
) -> Result<Child, String> {
    use std::io::Read;
    let sock = sockets.join(GVPROXY_SOCK);
    let token = state.join("gvproxy.token");
    let config = state.join("gvproxy.yaml");
    let _ = fs::remove_file(&sock);
    let mut secret = [0u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut secret))
        .map_err(|e| format!("/dev/urandom: {e}"))?;
    let secret: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    write_private(&token, &secret)?;
    write_private(
        &config,
        &gvproxy_config(&sock, &token, ports, let_in, search),
    )?;
    let mut c = Command::new(gvproxy);
    c.arg("-config").arg(&config).stdin(Stdio::null());
    // It reads the token before it makes its socket.
    let started = spawn(c, "gvproxy")
        .and_then(|mut child| wait_for(&sock, &mut child, "gvproxy").map(|()| child));
    let _ = fs::remove_file(&token);
    started
}

#[cfg(target_os = "macos")]
fn start_network(cfg: &Config, let_in: u16) -> Result<Child, String> {
    let resolv = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    start_gvproxy(
        &cfg.gvproxy,
        &cfg.state,
        &cfg.sockets,
        &cfg.ports,
        let_in,
        &search_domains(&resolv),
    )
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

/// Step out of the service's cgroup into `supervisor/` below it, where the jail expects everything
/// but the VMM: a cgroup that holds a process cannot put limits on its children.
#[cfg(target_os = "linux")]
fn step_aside() -> Result<(), String> {
    let own = fs::read_to_string("/proc/self/cgroup").map_err(|e| format!("own cgroup: {e}"))?;
    let own = own
        .lines()
        .find_map(|l| l.strip_prefix("0::/"))
        .ok_or("no cgroup v2 line in /proc/self/cgroup")?;
    let dir = Path::new("/sys/fs/cgroup").join(own).join("supervisor");
    fs::create_dir_all(&dir)
        .and_then(|()| fs::write(dir.join("cgroup.procs"), std::process::id().to_string()))
        .map_err(|e| {
            format!(
                "move to {}: {e} (--delegated is for a service with Delegate=yes)",
                dir.display()
            )
        })
}

/// Set once this process has been told to end.
static TOLD_TO_END: AtomicBool = AtomicBool::new(false);

extern "C" fn told_to_end(_: libc::c_int) {
    TOLD_TO_END.store(true, Ordering::SeqCst);
}

/// End the VM and return how its jail ended.
fn end_vm(jail: &mut Child, sockets: &Path) -> Result<ExitStatus, String> {
    if let Err(e) = control::finish(sockets, control::POWER_OFF) {
        eprintln!("skein-krun: {e}; ending its jail");
        let _ = jail.kill();
    }
    jail.wait().map_err(|e| format!("wait for the jail: {e}"))
}

/// Wait for the VM to end, and end it when this process is told to end or its network is gone.
/// Meanwhile the machine port is what the guest asks for.
fn watch(
    jail: &mut Child,
    helper: &mut Child,
    sockets: &Path,
    let_in: &mut LetIn,
) -> Result<ExitStatus, String> {
    let mut lost: Option<(Instant, ExitStatus)> = None;
    loop {
        match jail.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(e) => return Err(format!("wait for the jail: {e}")),
        }
        if TOLD_TO_END.load(Ordering::SeqCst) {
            eprintln!("skein-krun: told to end; powering the VM off");
            return end_vm(jail, sockets);
        }
        if lost.is_none() {
            lost = helper
                .try_wait()
                .ok()
                .flatten()
                .map(|s| (Instant::now(), s));
        }
        let_in.look();
        // The helper also ends when the VM does, a moment before the jail.
        if let Some((_, how)) = lost.filter(|(at, _)| at.elapsed() > Duration::from_secs(5)) {
            eprintln!(
                "skein-krun: the network helper has ended ({how}), so the VM has no network; \
                 powering it off"
            );
            end_vm(jail, sockets)?;
            return Err(
                "the VM was ended because its network helper had; it has to be started again"
                    .into(),
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn up(cfg: &Config) -> Result<u8, String> {
    let t0 = Instant::now();
    let volumes_dir = cfg.state.join("volumes");
    let mut held = volumes::take(&volumes_dir, Duration::from_secs(5))?;
    #[cfg(target_os = "linux")]
    if cfg.cgroup == Cgroup::Service {
        step_aside()?;
    }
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

    let jail = lay_out_jail(cfg)?;
    let vols = volumes::ensure(&volumes_dir, cfg.volume_bytes)?;
    socket_dir(&cfg.sockets)?;
    let mut let_in = LetIn::new(&cfg.share)?;
    let mut helper = start_network(cfg, let_in.inner())?;

    let mut c = if cfg.cgroup == Cgroup::Scope && cfg!(target_os = "linux") {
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
    // The jail keeps the lock on the volumes too, so that it outlives this process where the VM does.
    let fd = held.fd();
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut c, move || {
            match libc::fcntl(fd, libc::F_SETFD, 0) {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            }
        });
        for signal in [libc::SIGTERM, libc::SIGINT] {
            let f = told_to_end as extern "C" fn(libc::c_int);
            libc::signal(signal, f as libc::sighandler_t);
        }
    }

    eprintln!(
        "skein-krun: kernel format {format}; prepared in {} ms",
        t0.elapsed().as_millis()
    );
    let status = spawn(c, "the jail").and_then(|mut jail| {
        let _ = held.name(jail.id());
        watch(&mut jail, &mut helper, &cfg.sockets, &mut let_in)
    });
    drop(let_in);
    let _ = helper.kill();
    let _ = helper.wait();
    let status = status?;
    eprintln!("skein-krun: the VM ended: {status}");
    // The VM has ended, which is what was asked; a stop may have ended the jail by a signal too.
    if TOLD_TO_END.load(Ordering::SeqCst) {
        return Ok(0);
    }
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
        let a = passt_args(Path::new("/k/passt.sock"), &[7878, 4173], 40123);
        let tcp: Vec<&String> = a
            .iter()
            .zip(a.iter().skip(1))
            .filter(|(f, _)| *f == "--tcp-ports")
            .map(|(_, v)| v)
            .collect();
        assert_eq!(
            tcp,
            ["127.0.0.1/7878", "127.0.0.1/4173", "127.0.0.1/40123:7879"]
        );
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

    /// **gvproxy gives the guest neither the host's loopback nor the forwarding API.** Its own
    /// defaults come back for a key that is absent or empty, so the whole text is held here.
    ///
    /// What would make it fail: an entry of `nat` that leads to the host, `nat`,
    /// `gatewayVirtualIPs` or `api-token-file` left out, a `dns` record or a `listen` socket added,
    /// or a port forwarded from an address other than 127.0.0.1.
    #[test]
    fn gvproxy_gets_no_way_to_the_host_and_an_api_nobody_can_use() {
        let c = gvproxy_config(
            Path::new("/s/a \"b\"/gvproxy.sock"),
            Path::new("/s/gvproxy.token"),
            &[7878, 4173],
            40123,
            &search_domains("nameserver 10.0.0.2\nsearch corp.example  lan\n"),
        );
        let settings: Vec<&str> = c.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(
            settings,
            [
                r#"api-token-file: "/s/gvproxy.token""#,
                "interfaces:",
                r#"  vfkit: "unixgram:///s/a \"b\"/gvproxy.sock""#,
                "stack:",
                r#"  subnet: "192.168.127.0/24""#,
                r#"  gatewayIP: "192.168.127.1""#,
                r#"  deviceIP: "192.168.127.2""#,
                r#"  hostIP: "192.168.127.254""#,
                "  nat:",
                r#"    "192.168.127.254": "192.0.2.1""#,
                r#"    "0.0.0.0": "192.0.2.1""#,
                r#"  gatewayVirtualIPs: ["192.168.127.1"]"#,
                "  dhcpStaticLeases:",
                r#"    "192.168.127.2": "5a:94:ef:e4:0c:ee""#,
                r#"  dnsSearchDomains: ["corp.example", "lan"]"#,
                "  forwards:",
                r#"    "127.0.0.1:7878": "192.168.127.2:7878""#,
                r#"    "127.0.0.1:4173": "192.168.127.2:4173""#,
                r#"    "127.0.0.1:40123": "192.168.127.2:7879""#,
            ]
        );
    }

    /// **gvproxy is started on that file alone, with a token only it has read.** A stand-in keeps
    /// what it was given, then makes the socket.
    ///
    /// What would make it fail: another argument beside `-config`; a token gvproxy would refuse
    /// (not 0600, or under 32 characters); one left on the disk once gvproxy is up; the same one
    /// twice.
    #[test]
    fn gvproxy_starts_on_the_file_and_its_token_is_not_kept() {
        let dir = std::env::temp_dir().join(format!("skein-gvproxy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let stand_in = dir.join("gvproxy");
        fs::write(
            &stand_in,
            "#!/bin/sh\nd=${0%/*}\necho \"$@\" > $d/args\nls -l $d/gvproxy.token > $d/mode\n\
             cat $d/gvproxy.token > $d/token\n: > $d/gvproxy.sock\nexec sleep 60\n",
        )
        .unwrap();
        fs::set_permissions(&stand_in, fs::Permissions::from_mode(0o755)).unwrap();
        let mut tokens = Vec::new();
        for _ in 0..2 {
            let mut child = start_gvproxy(&stand_in, &dir, &dir, &[7878], 40123, &[]).unwrap();
            let _ = child.kill();
            let _ = child.wait();
            let read = |f: &str| fs::read_to_string(dir.join(f)).unwrap();
            assert_eq!(
                read("args"),
                format!("-config {}/gvproxy.yaml\n", dir.display())
            );
            assert!(read("mode").starts_with("-rw-------"), "{}", read("mode"));
            assert!(!dir.join("gvproxy.token").exists());
            tokens.push(read("token"));
        }
        assert!(tokens[0].len() >= 32 && tokens[0] != tokens[1]);
        let _ = fs::remove_dir_all(&dir);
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

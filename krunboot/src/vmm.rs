//! `skein-krun vmm`: the VMM. It runs only inside `skein-vmmjail`, which `skein-krun up` starts it
//! in, and every path it is given is one the jail made: on Linux the jail's own root, on macOS the
//! real paths the Seatbelt profile allows.
//!
//! It builds the VM with libkrun's Rust API and hands the thread to libkrun's event loop, which
//! ends the process with the guest's exit status when the guest powers off. Before that it starts
//! two threads, one for each socket in `control.rs`.
//!
//! The devices, in the order they are attached:
//! - a console port (hvc0) writing to this process's stdout;
//! - virtio-blk `skein-image`: the image's disk, read-only (the guest's root is `ro` under an
//!   overlay whose upper layer is the `skein-root` volume, image/README.md);
//! - virtio-blk for each data volume, read-write, serial = its label;
//! - virtio-fs `skein-home`: the one host share, with entry and attribute cache timeouts of 0
//!   (libkrun #888: with the default 5 s a renamed file reads as missing, which breaks git), and
//!   every file reported as owned by the guest's `agent` (uid 1000), since the files on the host
//!   are the person's whatever the guest asks;
//! - virtio-net to the network helper: passt over a unix stream on Linux, gvproxy over unix
//!   datagrams on macOS. No TSI: the vsock device below has every TSI flag off;
//! - virtio-vsock with one port, [`control::READY_PORT`], to `ready.sock`, and a cap on proxies;
//! - virtio-balloon with free-page reporting, so memory the guest frees goes back to the host;
//! - virtio-rng.
//!
//! On x86_64 the VM has ACPI: Debian's kernel has `CONFIG_VIRTIO_MMIO_CMDLINE_DEVICES` off, so
//! without ACPI tables it would find no device. On aarch64 libkrun describes the devices in the
//! device tree.

use crate::control::{self, State};
use crate::kernel::Format;
use krun::{
    BalloonDevice, BlockDevice, ConsoleDevice, DeviceManager, DiskFormat, FsDevice, KernelFormat,
    MmioDeviceManager, NetDevice, NetFlags, Payload, PermissionSemantics, TermSize, TsiFlags,
    VmmBuilder, VsockDevice,
};
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::time::Instant;

/// The guest's MAC address. gvproxy's configuration leases this one 192.168.127.2, which is
/// where `up` points its port forwards on macOS; passt does not care.
pub const MAC: [u8; 6] = [0x5a, 0x94, 0xef, 0xe4, 0x0c, 0xee];
/// virtio-net features: checksum and TSO/UFO offload both ways, as libkrun's 1.x passt path set.
const NET_FEATURES: u32 = (1 << 0) | (1 << 1) | (1 << 7) | (1 << 10) | (1 << 11) | (1 << 14);
/// The most vsock proxies the guest may hold open at once. It needs one; each is a descriptor.
const VSOCK_PROXIES: u32 = 16;
/// The guest uid that owns every file on the share: the image's `agent`.
const AGENT: u32 = 1000;

pub struct Config {
    kernel: PathBuf,
    format: Format,
    initrd: PathBuf,
    cmdline: String,
    root: PathBuf,
    volumes: Vec<(String, PathBuf)>,
    share: PathBuf,
    sockets: PathBuf,
    cpus: u8,
    memory_mib: u32,
}

pub fn parse(args: Vec<String>) -> Result<Config, String> {
    let mut it = args.into_iter();
    fn get(flag: &str, it: &mut std::vec::IntoIter<String>) -> Result<String, String> {
        it.next().ok_or_else(|| format!("{flag} needs a value"))
    }
    fn need<T>(o: Option<T>, f: &str) -> Result<T, String> {
        o.ok_or_else(|| format!("vmm: {f} is required"))
    }
    let (mut kernel, mut format, mut initrd, mut cmdline, mut root) =
        (None, None, None, None, None);
    let (mut share, mut sockets, mut cpus, mut memory) = (None, None, None, None);
    let mut volumes = Vec::new();
    while let Some(a) = it.next() {
        let v = get(&a, &mut it)?;
        match a.as_str() {
            "--kernel" => kernel = Some(PathBuf::from(v)),
            "--kernel-format" => {
                format = Some(Format::from_name(&v).ok_or(format!("no kernel format {v:?}"))?)
            }
            "--initrd" => initrd = Some(PathBuf::from(v)),
            "--cmdline" => cmdline = Some(v),
            "--root" => root = Some(PathBuf::from(v)),
            "--volume" => {
                let (label, path) = v
                    .split_once('=')
                    .ok_or(format!("--volume takes LABEL=PATH, not {v:?}"))?;
                volumes.push((label.to_string(), PathBuf::from(path)));
            }
            "--share" => share = Some(PathBuf::from(v)),
            "--sockets" => sockets = Some(PathBuf::from(v)),
            "--cpus" => cpus = Some(v.parse().map_err(|_| format!("--cpus {v:?}"))?),
            "--memory" => memory = Some(v.parse().map_err(|_| format!("--memory {v:?}"))?),
            other => return Err(format!("vmm: unknown argument {other:?}")),
        }
    }
    Ok(Config {
        kernel: need(kernel, "--kernel")?,
        format: need(format, "--kernel-format")?,
        initrd: need(initrd, "--initrd")?,
        cmdline: need(cmdline, "--cmdline")?,
        root: need(root, "--root")?,
        volumes,
        share: need(share, "--share")?,
        sockets: need(sockets, "--sockets")?,
        cpus: need(cpus, "--cpus")?,
        memory_mib: need(memory, "--memory")?,
    })
}

/// libkrun logs through the `log` crate; this prints warnings and errors on stderr, or more with
/// `SKEIN_KRUN_LOG=info|debug|trace`, and with `LEVEL:PREFIX` that level only for targets starting
/// with PREFIX (`debug:krun_devices::virtio::vsock`), everything else at warnings.
struct Stderr {
    prefix: std::sync::OnceLock<String>,
}

impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        if m.level() > log::max_level() {
            return false;
        }
        match self.prefix.get() {
            Some(p) if m.level() > log::Level::Warn => m.target().starts_with(p.as_str()),
            _ => true,
        }
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("libkrun {} {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn e(what: &str) -> impl Fn(krun::ConfigurationError) -> String + '_ {
    move |err| format!("{what}: {err}")
}

fn kernel_format(f: Format) -> KernelFormat {
    match f {
        Format::Elf => KernelFormat::Elf,
        Format::Raw => KernelFormat::Raw,
        Format::PeGz => KernelFormat::PeGz,
        Format::ImageGz => KernelFormat::ImageGz,
        Format::ImageBz2 => KernelFormat::ImageBz2,
        Format::ImageZstd => KernelFormat::ImageZstd,
    }
}

pub fn run(cfg: Config) -> Result<u8, String> {
    let start = Instant::now();
    static LOGGER: Stderr = Stderr {
        prefix: std::sync::OnceLock::new(),
    };
    let spec = std::env::var("SKEIN_KRUN_LOG").unwrap_or_default();
    let (word, prefix) = spec.split_once(':').unwrap_or((spec.as_str(), ""));
    if !prefix.is_empty() {
        let _ = LOGGER.prefix.set(prefix.to_string());
    }
    let level = match word {
        "trace" => log::LevelFilter::Trace,
        "debug" => log::LevelFilter::Debug,
        "info" => log::LevelFilter::Info,
        _ => log::LevelFilter::Warn,
    };
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(level);

    // Before the sockets, which a VM still running answers on: its volumes are not this one's.
    #[cfg(target_os = "linux")]
    let _locks = cfg
        .volumes
        .iter()
        .map(|(_, path)| crate::volumes::lock(path))
        .collect::<Result<Vec<_>, _>>()?;

    // The control sockets before the VM, so `status` answers while the guest boots.
    let state: &'static State = Box::leak(Box::new(State::new(start)));
    let control_l = control::bind(&cfg.sockets, control::CONTROL)?;
    let ready_l = control::bind(&cfg.sockets, control::READY)?;
    std::thread::Builder::new()
        .name("control".into())
        .spawn(move || control::serve_control(control_l, state, || std::process::exit(137)))
        .map_err(|e| format!("start the control thread: {e}"))?;
    std::thread::Builder::new()
        .name("ready".into())
        .spawn(move || control::serve_guest(ready_l, state))
        .map_err(|e| format!("start the ready thread: {e}"))?;

    let payload = Payload::load_external(
        &cfg.kernel,
        kernel_format(cfg.format),
        Some(&cfg.initrd),
        &cfg.cmdline,
    )
    .map_err(|err| format!("load the kernel {}: {err}", cfg.kernel.display()))?;

    let mut devices = MmioDeviceManager::new();

    // SAFETY: stdout is open for the life of the process, which libkrun ends.
    let stdout: BorrowedFd<'static> = unsafe { BorrowedFd::borrow_raw(1) };
    let mut console = ConsoleDevice::builder();
    console
        .add_inout_port(
            "console",
            None,
            Some(stdout),
            Some(&TermSize {
                cols: 120,
                rows: 40,
            }),
        )
        .map_err(e("the console"))?;
    devices.add(console.build().map_err(e("the console"))?);

    let mut root =
        BlockDevice::new("skein-image", &cfg.root, DiskFormat::Raw).map_err(e("the root disk"))?;
    root.set_read_only(true);
    devices.add(root);
    for (label, path) in &cfg.volumes {
        // Raw, always, and never probed: a guest can write any bytes to its own volume, and a
        // volume opened as qcow2 could name host files (libkrun's own warning on DiskFormat).
        let v = BlockDevice::new(label, path, DiskFormat::Raw)
            .map_err(|err| format!("the volume {label}: {err}"))?;
        devices.add(v);
    }

    let mut share = FsDevice::new("skein-home", &cfg.share).map_err(e("the share"))?;
    share
        .set_permission_semantics(PermissionSemantics::LinuxSimplifiedFixedOwner)
        .map_err(e("the share's permission semantics"))?;
    share
        .set_fixed_owner(AGENT, AGENT)
        .map_err(e("the share's owner"))?;
    share
        .set_cache_timeouts(0, 0)
        .map_err(e("the share's cache timeouts"))?;
    devices.add(share);

    devices.add(net(&cfg)?);

    let mut vsock = VsockDevice::new(3, TsiFlags::empty()).map_err(e("vsock"))?;
    vsock.add_unix_port(
        control::READY_PORT,
        &cfg.sockets.join(control::READY),
        false,
    );
    vsock.set_proxy_limit(VSOCK_PROXIES);
    devices.add(vsock);

    #[allow(unused_mut)]
    let mut balloon = BalloonDevice::new().map_err(e("the balloon"))?;
    // On macOS madvise() keeps pages the guest wrote; Replace gives them back.
    #[cfg(target_os = "macos")]
    balloon.set_free_page_reporting_mode(krun::FreePageReportingMode::Replace);
    devices.add(balloon);
    // Through getrandom(2) on Linux, which the jail allows; krunboot/.cargo/config.toml says why
    // that has to be asked for.
    devices.add(krun::RngDevice::new().map_err(e("the rng"))?);

    let mut b = VmmBuilder::new();
    b.vcpus(cfg.cpus).map_err(e("vcpus"))?;
    b.ram_mib(cfg.memory_mib).map_err(e("memory"))?;
    b.payload(payload);
    b.devices(devices);
    #[cfg(target_arch = "x86_64")]
    b.acpi(true).map_err(e("ACPI"))?;
    // The one platform where libkrun can ask the guest to shut down itself.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    b.shutdown_support(true);
    let vmm = b.build().map_err(e("build the VM"))?;
    match vmm.run_and_exit() {
        Err(err) => Err(format!("start the VM: {err}")),
    }
}

/// passt: a unix stream socket it listens on in the socket directory, named by `up`.
#[cfg(target_os = "linux")]
fn net(cfg: &Config) -> Result<NetDevice, String> {
    NetDevice::new_unixstream_path(
        "eth0",
        &cfg.sockets.join(crate::host::PASST_SOCK),
        MAC,
        NET_FEATURES,
        NetFlags::empty(),
    )
    .map_err(e("the network"))
}

/// gvproxy in vfkit mode: unix datagrams. The local end is bound here, in the socket directory,
/// because the Seatbelt profile allows unix sockets there and nowhere else (libkrun's own path
/// variant binds in `$TMPDIR`), and both buffers are sized for the largest frame, as libkrun's
/// documentation of `new_unixgram_fd` asks on macOS. The vfkit handshake is sent here too, since
/// the descriptor variant takes no VFKIT flag.
#[cfg(target_os = "macos")]
fn net(cfg: &Config) -> Result<NetDevice, String> {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::net::UnixDatagram;
    let local = cfg.sockets.join("krun-net.sock");
    let _ = std::fs::remove_file(&local);
    let s = UnixDatagram::bind(&local).map_err(|e| format!("bind {}: {e}", local.display()))?;
    let peer = cfg.sockets.join(crate::host::GVPROXY_SOCK);
    s.connect(&peer)
        .map_err(|e| format!("connect {}: {e}", peer.display()))?;
    for opt in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
        let size: libc::c_int = 4 << 20;
        let r = unsafe {
            libc::setsockopt(
                std::os::fd::AsRawFd::as_raw_fd(&s),
                libc::SOL_SOCKET,
                opt,
                &size as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if r != 0 {
            return Err(format!(
                "size the network socket's buffers: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    s.send(b"VFKT")
        .map_err(|e| format!("send gvproxy the vfkit handshake: {e}"))?;
    let fd = unsafe { OwnedFd::from_raw_fd(std::os::fd::IntoRawFd::into_raw_fd(s)) };
    NetDevice::new_unixgram_fd("eth0", fd, MAC, NET_FEATURES, NetFlags::empty())
        .map_err(e("the network"))
}

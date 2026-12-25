# The fleet VM is booted by `skein-krun`, with libkrun's own crate

**Decision.** `skein-krun` (the `krunboot/` crate) starts the fleet's VM. It links libkrun 2.0.0's
Rust crate, pinned exactly, and boots the fleet image (`image/`) by direct kernel boot: Debian's
kernel and mkosi's initrd beside the disk, the image's own command line. It runs the VMM only inside
`skein-vmmjail` (docs/decisions/the-vmm-is-jailed.md), as the same binary in a second part, `vmm`.
The VM gets:

- **network:** virtio-net to passt on Linux, gvproxy on macOS; no TSI;
- **share:** one virtio-fs export, the host's `~/.skein`, with lookup and attribute cache timeouts
  of 0 (libkrun #888) and every file reported as owned by the guest's `agent`;
- **data:** five volumes (the root's writable layer, and four the fstab mounts), each a sparse disk
  of its own, labelled as image/README.md says, made blank by the launcher and formatted by the
  guest;
- **resources:** a fixed number of vCPUs and a fixed memory size, with virtio-balloon free-page
  reporting so memory the guest frees goes back to the host;
- **ports:** each forwarded port from host loopback only, and one more, from a loopback port picked
  at each start to the guest's machine port (7879). While the person lets their other machines in,
  and only then, the launcher listens on 7879 on the host's network addresses and passes connections
  to it;
- **control:** two unix sockets in the jail's 0700 socket directory, and nothing on TCP;
- **clock:** the host's. The guest asks for it every 10 s on its ready connection, and sets its own
  when that is more than a second off.

**Date.** 2026-12-21 (SKEIN-1999).

**Decided by.** The design in own-the-vm.md §3, §4 and §5, which the owner agreed with the direction
of (his answers are in its §12); this record is how it was built.

**Why.**

- *The crate, not the C library.* libkrun 2.0 publishes its own Rust API as the `libkrun` crate
  (the C API is generated from it). Linking it makes the VMM one static binary: the jail's image is
  that binary and the fleet's files, no library is resolved at run time, and Cargo.lock pins every
  crate by checksum. The C API would have meant building and shipping `libkrun.so`, finding it at
  run time and copying its libraries into the jail. 1.19.x was the fallback, and was not needed;
  it also has no way to set virtio-fs cache timeouts, which only 2.0 exposes.
- *Its own crate.* It compiles 88 packages (krunboot/Cargo.lock) that nothing else in the tree
  needs, and where the host program that starts the VM finally lives is open (own-the-vm.md §8, the
  warden merge), so it is a workspace of its own that can be moved whole.
- *Static, with getrandom's system-call backend.* The jail holds no library directory and no
  `/dev/urandom`; getrandom's default finds getrandom(2) through the dynamic linker, which a static
  binary has not got, and then opens `/dev/urandom`. libkrun's vsock muxer panicked on that at boot
  (`krunboot/.cargo/config.toml`).
- *One binary in two parts.* What runs on the host (layout, volumes, the network helper, starting
  the jail) needs no libkrun; what runs in the jail needs nothing else. One binary means the jail
  holds exactly the program that was installed.
- *Cache timeouts of 0.* libkrun #888: with the default 5 s, a file renamed on the share reads as
  missing for up to 5 s in the guest, and git renames its lock files on every write.
- *A fixed owner on the share.* The files are the person's on the host whatever the guest asks, and
  inside the jail that uid is 0; reporting them as uid 1000 is what lets `agent` write its own
  state. The share is mounted `nosuid,nodev` in the guest for that reason.
- *Five disks, not five partitions.* Each volume grows to its own size and takes from the host only
  what is written, so no split between them has to be chosen. The guest formats them because a Mac
  has no `mkfs.ext4`; it formats only a volume where blkid finds nothing and whose first MiB is
  zeros.
- *passt with `--no-map-gw`.* By default passt maps the gateway address to the host's loopback,
  which would give the guest the host's local services; with it off, the forwarded ports are the
  only way between the two loopbacks. On macOS gvproxy runs on a configuration file of skein's own
  for the same reason: its defaults map an address of the VM's network to the host's loopback and
  give the guest an API that opens ports on the host. v0.9.1 fills an empty address map in with the
  default and always serves the API, so the file maps to an address no machine has and puts a token
  on the API (`krunboot/src/host.rs`).
- *The machine port is opened by the launcher, not the network helper* (SKEIN-2087). A running passt
  takes no new forward, and gvproxy takes one only through the API that is closed for the reason
  above, so opening the port there would mean a restart of the VM. The launcher relays it instead
  (`krunboot/src/letin.rs`), for a request file on the share. The guest can write that file with no
  person behind it, and what it gets is its own one port open to the network; it can name no other
  port and no address. The loopback forward is there while the switch is off, with nothing in the
  guest listening at its end.
- *passt under a profile of skein's on Ubuntu.* Ubuntu's AppArmor profile for `/usr/bin/passt` left
  passt bound and silent on GitHub's ubuntu-24.04 runner: it never accepted a connection, with
  every option tried and nothing denied. The same binary at a root-owned path under
  `krunboot/apparmor/skein-passt`, which grants a user namespace and nothing else, answered at
  once. passt still confines itself.
- *One VM on the volumes, by the kernel's locks* (SKEIN-2078). libkrun 2.0.0 and its disk library take
  no lock, and two kernels writing one ext4 destroy it. `up` takes a lock beside the volumes before it
  changes anything and hands it to the jail, and on Linux the VMM locks each volume itself, since
  the jail lets no descriptor of its caller's through. Both go when their holder ends, however it
  ends, so no stale one has to be cleared.
- *A VM that has lost its network helper is started again.* passt takes one connection and libkrun
  makes one, so a new helper cannot be given to a running VM.
- *The clock from the host, not a time server.* A guest's clock stands still while the host sleeps.
  A time server is asked again only after minutes, needs a package and a network that lets it
  through; the host is a line away on a connection that is there already.
- *ACPI on x86_64.* Debian's kernel has `CONFIG_VIRTIO_MMIO_CMDLINE_DEVICES` off, so without ACPI
  tables it finds none of libkrun's devices.

**Rules out.**

- Starting libkrun anywhere but in `skein-krun vmm` inside the jail.
- TSI, or a TCP control endpoint.
- A VMM that opens a volume it has not locked.
- Opening a volume as anything but raw: a guest can write any bytes to it.
- A share with cache timeouts above 0 while #888 is open.

**Enforced at.** `.github/workflows/krunboot.yml` boots the real image this way on GitHub's x86_64
runner, under the enforced seccomp list, and `krunboot/ci/boot.py` checks inside and outside the
guest what this record says. The unit tests in `krunboot/src/` check the kernel format reading,
the volumes, the control protocol and passt's arguments. macOS is compiled, linted, unit-tested and
signed there but not run.

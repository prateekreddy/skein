# The fleet image

The machine skein's fleet runs on: Debian 13 (trixie) with Debian's own cloud kernel, built by
[mkosi](https://github.com/systemd/mkosi) from one pinned snapshot of Debian's archive, so the same
commit builds the same bytes anywhere. Tracker: SKEIN-1997. The design it follows is "skein owns
its VM" (SKEIN-1993), §4: adopt hardened, maintained parts, and own only the recipe.

## Build

```sh
sudo apt-get install debian-archive-keyring     # the one host package mkosi needs on Ubuntu
image/build.sh [OUTPUT_DIR]                     # default: image/mkosi.output
```

`build.sh` clones mkosi at the pinned tag, refuses it if the tag no longer names the pinned
commit, and runs `mkosi build` under sudo. It needs root, git, python3 3.9 or newer, and apt.
Everything else the build runs (apt, systemd-repart, mkfs.ext4, tar, cpio, zstd) comes from mkosi's
tools tree, a Debian trixie tree built from the same snapshot, so the build host's own versions do
not reach the output. The tools tree is kept in `mkosi.tools`, beside this README, between builds;
delete it (it is root's) to start from nothing.

It builds for the machine it runs on. `.github/workflows/image.yml` builds arm64 and x86-64 on
GitHub's native runners, twice each, and fails if the two builds differ.

## What comes out

| File | What it is |
|---|---|
| `skein-fleet.raw` | GPT disk image with one partition: the root file system, ext4, labelled `skein-image`. |
| `skein-fleet.vmlinuz` | Debian's `linux-image-cloud-<arch>` kernel, as Debian ships it. |
| `skein-fleet.initrd` | mkosi's default initrd (systemd-based, from the same snapshot) with the kernel's modules appended. |
| `skein-fleet.cmdline` | The kernel command line that boots this disk. |
| `skein-fleet.tar.zst` | The same root tree as a tarball. |
| `skein-fleet.incus.tar.xz` | Incus image metadata; with the tarball above it is an Incus split image. |
| `skein-fleet.manifest` | Every installed package and its version, as JSON. |
| `SHA256SUMS` | Checksums of the six files above it. |

For libkrun's direct boot, hand it the kernel, the initrd, the disk as the first block device, and
the contents of `skein-fleet.cmdline` as the kernel command line. That is `KernelCommandLine=` from
`mkosi.conf` with `root=PARTUUID` filled in from the disk (Seed fixes the UUID, so it changes only
when the recipe does) and `skein.image=<the disk's sha256>` appended, which the initrd keeps the
root's writable layer by (below). The volumes go in as further block devices, by label.

For the Incus tier:

```sh
incus image import skein-fleet.incus.tar.xz skein-fleet.tar.zst --alias skein-fleet
incus launch skein-fleet <name> -c security.nesting=true
```

## What is in it

- **Kernel:** Debian's cloud kernel (`linux-image-cloud-arm64` or `-amd64`), unmodified. skein
  builds no kernel of its own: Debian's security team maintains this one, with KASLR, hardened
  usercopy and signed modules on.
- **Initrd:** mkosi's default, which already carries `virtio_mmio`, `vsock`,
  `vmw_vsock_virtio_transport`, `virtiofs`, `virtio_blk`, `overlay`, `ext4` and `dm-verity`.
  `KernelInitrdModules=` names them again so that the image keeps them if mkosi's default changes.
- **Init:** systemd. It supervises `containerd` and `dockerd` (`docker.service` restarts it), and
  brings up the network with `systemd-networkd` by DHCP on `en*` and `eth*` only, leaving Docker's
  own links alone.
- **Packages:** `docker.io` and `docker-cli`; `bubblewrap` (0.12.0 at this snapshot; the
  launcher's `~/.local` overlay needs 0.10 or newer); `tmux`, `git`, `curl`, `jq`, `python3`,
  `build-essential`; `quota`, for the `setquota` that limits each box's project on `/boxes`;
  `sudo`, `apparmor`, and the small tools around them; WebKit's system libraries (below). The full
  list is `Packages=` in `mkosi.conf`, and the resolved set is the manifest.
- **AppArmor profile for bwrap** (`mkosi.extra/etc/apparmor.d/bwrap`): grants `userns` to
  `/usr/bin/bwrap` and nothing else. On a host with Ubuntu's
  `kernel.apparmor_restrict_unprivileged_userns=1`, a container's bwrap cannot make a box without
  it, and the sysctl is the host's to change, not the container's. Debian's kernel has no such
  restriction, so in the VM it changes nothing.
- **User:** `agent`, uid 1000, in `docker` and not in `sudo`. What it may run as root is listed
  command by command, below ("sudo").
- **Docker's config** (`mkosi.extra/etc/docker/daemon.json`): containers under
  `/skein/containers`, the cgroup the boxes' ceiling covers, on the cgroupfs driver. It is the file
  `fleet::install_docker_config` writes, which it can no longer write itself (its `sudo python3`
  is left out, below), so the image ships it already written.
- **Layout bootstrap.sh expects:** `/boxes` exists and belongs to `agent` (it is the fleet root,
  and bootstrap.sh builds under `/boxes/.skein`); `/usr/local/bin/skein` is already the link to
  `/boxes/.skein/skein` that bootstrap.sh would otherwise make with `sudo ln`; and the host's skein state is mounted at a path ending in
  `/.skein`, which is how bootstrap.sh finds the fleet volume. In the VM that is
  `/mnt/host/.skein`, the virtio-fs tag `skein-home` (`mnt-host-.skein.mount`, which runs
  only under a hypervisor); in a container, Incus attaches the directory there instead.
- **The cockpit at every boot** (`skein-cockpit.service`, as `agent`): on a fleet that has been
  installed it runs bootstrap.sh's `start-door.sh`, which puts the cockpit's door back. On the first
  boot it clones the repository the kernel command line names (`skein.source=`, `skein.ref=`, which
  `skein-fleet` puts there) and runs that commit's bootstrap.sh, which builds skein and opens the
  door; with no `skein.source` it does nothing, so a boot test gets no build. It does not hold up
  `skein-ready`: the VM is ready when it has booted, and skein is ready when the cockpit answers.
  On the boot after `skein-fleet migrate` (`skein.move=1`), it first receives the move the host put
  at `.skein-move/move.bundle` on the share: the boxes into `/boxes`, each in its project quota,
  then `skein fleet-owner claim`, writing what each step said to `.skein-move/result`. On the boot
  after `skein-fleet migrate --back` (`skein.back=1`), it first runs `skein migrate send --stop`
  and moves the backup to `.skein-move/back.bundle` for the sbx fleet, writing
  `.skein-move/back.result`.
- **Volumes grown at boot** (`skein-grow.service`): `skein-fleet resize --disk` makes a volume's
  file larger while the VM is off, and this grows each mounted volume's ext4 to its disk.
- **apt sources:** Debian's live mirror for trixie, trixie-updates and trixie-security
  (`mkosi.extra/etc/apt/sources.list.d/trixie.sources`), not the build's snapshot.

## sudo

`agent` is the user skein-server, the launcher and bootstrap.sh run as, and the uid every box runs
as, so whatever escapes a box's jail is `agent`. Boxes themselves cannot use sudo (their jail sets
`no_new_privs`), but `agent` once had `NOPASSWD: ALL`, which made any escape root on the VM. Now
`mkosi.extra/etc/sudoers.d/agent` and `skein-quota` admit exactly the commands skein runs through
sudo in a fleet, each with its arguments held by a regular expression to the shape skein gives them
(SKEIN-2015, the owner's choice of 2026-12-21):

| What | Run by | Admitted |
|---|---|---|
| skein's cgroups: make, write, kill, remove | `src/box-session.sh`, `fleet::apply_box_limits`, `fleet::box_cgroup_kill`, `src/sandbox.rs`'s destroy script, `jobs::cgroup`, `src/place/argv.rs`, `skein doctor` | `mkdir`, `rmdir`, `tee` and nine fixed `sh -c` scripts, every path under `/sys/fs/cgroup/skein` |
| a job's process skein may not signal | `jobs::kill_pid` | `kill -KILL -- <pid>` |
| packages | `src/package-install.sh` and bootstrap.sh's copy | `fuser` on apt's two locks, `apt-get update -qq`, `apt-get install -y -qq <names>` |
| a box's disk limit | `src/fleet/quota.rs` | `setquota -P … /boxes` (`skein-quota`) |

Read from every `sudo` in `src/`, `image/` and `bootstrap.sh` (`git grep -n -w sudo -- src image
bootstrap.sh`). Left out, and what happens in the VM instead:

- `sh -c 'echo -500 > /proc/<pid>/oom_score_adj'` (`dockerd::shield`): Debian's units already set
  `OOMScoreAdjust=` to -500 for dockerd and -999 for containerd, so the shield finds them shielded.
- `sudo <dockerd's argv>` (`dockerd.rs`, the watchdog's restart): systemd supervises dockerd here,
  and dockerd with arguments of the caller's choosing is root.
- `sudo mkdir -p /etc/docker && sudo python3 - …` (`fleet::install_docker_config`): python reading
  its program from stdin is root; the image ships the file instead (above). It still tries, and
  says it could not, at each heal.
- `sudo ln -sfn …/skein /usr/local/bin/skein` (bootstrap.sh): the image ships the link.
- `sudo mkdir -p /boxes` and `chown` (bootstrap.sh, `src/fleet/create.rs`): `/boxes` is `agent`'s.
- `sudo npm install -g` and the `$_skein_as` lines around it (`src/package-install.sh`): npm runs
  package scripts as root, so this cannot be held to anything. It is reached only when npm's prefix
  is not writable; the image has no npm yet, and when it does its prefix should be `agent`'s.
- `sudo tar`, `rm` and `chown` (`src/fleet/resize.rs`): sbx's resize, which the VM has no use for.
- `sbx exec … sudo sh -c` (`src/fleet/unowned.rs`), `sudo iptables` (`src/health/sandbox.rs`):
  commands printed for a person on the host, not run by skein.
- `src/kit/skein-startup.sh` and `src/sudo-shim.sh`: they run inside a box, where sudo cannot work.

Still root, and not closed by this: `agent` is in `docker`, and the Docker socket is root on the
VM to anything that can reach it.

`sudoers-check.sh`, which CI runs after the first build, is the proof. In the built root, under
`systemd-nspawn` as `agent`, it asks sudo (`sudo -n -l <argv>`) about each use in the table as
skein spells it, runs the cgroup, kill and apt ones for real, and asks about thirty commands
beside them that must be refused (`id`, a shell, a write to `/etc/shadow`, a `..` out of the
cgroup tree, a value that is a command, an apt option or a local `.deb`, and each use left out
above). With `NOPASSWD: ALL` restored it fails.

```sh
image/sudoers-check.sh image/mkosi.output    # needs sudo, systemd-nspawn, zstd and network
```

## WebKit

Every box can run Playwright's WebKit headless, and with it the iPhone and iPad profiles, because
the libraries WebKit links against are in the image (SKEIN-1389). The browser is not: a box gets
Playwright's own WebKit build from the fleet's browser store, or downloads it, as it does Chromium.

The list in `mkosi.conf` is what `playwright install-deps webkit` installs on Debian 13 at
Playwright 1.62.0, the version `tests/ui` uses: the union of the `tools` and `webkit` lists of the
`debian13-x64` table in `playwright-core` (the arm64 table is a copy of it), 65 names, every one
present for both architectures at the snapshot, less two the owner chose to leave out (2026-12-21):

- `gstreamer1.0-libav`, GStreamer's FFmpeg plugin: without it WebKit plays little more than the
  formats GStreamer's own plugins decode, so most `<video>` and `<audio>` in a page does not play.
- `xvfb`: without an X server, WebKit runs headless only; a headed run has no display.

Two libraries came in only through `gstreamer1.0-libav`, and WebKit needs them itself, so they are
named instead: `libjxl0.11`, which WebKit links (the `ldd` check below fails without it), and
`libx264-164`, which Playwright looks for before it launches WebKit and refuses without (its
`libx264.so` check). That makes 65 again.

A fleet that needs either asks for it as a package (an `apt` request, approved once with
"remember"), which the substrate step installs and the root keeps across boots (below).

 Checked against the 61 that the same command installs
on Ubuntu 26.04, which an earlier branch requested per box: five of those are not in trixie at all
(`libicu78`, `libjpeg-turbo8`, `libvpx12`, `libx264-165`, `libxml2-16`; trixie's are `libicu76`,
`libjpeg62-turbo` and `libxml2`), and of the five others Playwright's Debian list leaves out, four
(`libcairo-gobject2`, `libpangocairo-1.0-0`, `libgstreamer-plugins-bad1.0-0`, `libflite1`) are
installed anyway as dependencies of the listed ones (WebKit links `libflite` and
`libcairo-gobject` itself, so the check below would fail without them), and `xfonts-cyrillic` is a
font no library check can ask for.

They are most of the image. On arm64, apt installs 479 packages and 1557 MB where it installed 179
and 800 MB without them, and the root tarball is 490 MB where it was 259 MB (x86-64: 482 packages,
533 MB against 292 MB). The largest are what the listed packages depend on rather than the list
itself: LLVM and Mesa's gallium drivers (for `libgbm1` and `libegl1`), ICU, GTK's data, and the
fonts. Leaving out `gstreamer1.0-libav` and `xvfb` saved 49 packages and 86 MB installed (33 MB of
tarball), because Mesa stays for `libgbm1` and `libegl1`.

`webkit-check.sh`, which CI runs after the first build of each architecture, is the proof: in the
built root, under `systemd-nspawn` as `agent`, it installs that Playwright and its WebKit build the
way a box does, fails if `ldd` finds any library of that build missing, and then launches WebKit
headless and loads one page in Playwright's "iPhone 15" profile (`webkit-check.mjs`). With the list
above removed from `Packages=` it fails.

```sh
image/webkit-check.sh image/mkosi.output     # needs sudo, systemd-nspawn, zstd and network
```

To move to a newer Playwright, read the new `debian13-x64` lists from `playwright-core`, change
`Packages=` and the version in `webkit-check.sh` together, and let CI run the check.

## Read-only root, and what is kept

The root partition is mounted read-only (`ro` on the kernel command line) and the image itself is
never written. That is what lets dm-verity come later without changing anything else: a
`Verity=data` line in `mkosi.repart/10-root.conf`, a `root-verity` partition beside it, and mkosi
puts `roothash=` on the command line in place of `root=`. Nothing here depends on the root
partition being writable.

Over it, the initrd lays an overlay whose upper layer is on its own volume, labelled `skein-root`
(`skein-root.service` and `root-overlay`, in `mkosi.initrd.conf/mkosi.extra`, which mkosi adds to
its default initrd). Every write to `/` lands there, so **a package installed in a running fleet is
still installed at the next boot** (the owner's choice, 2026-12-21, over a root reset at every
boot). Without the volume, or without `skein.image=` on the command line, the upper layer is a
tmpfs and nothing written to `/` outlives the boot, as with `systemd.volatile=overlay`, which this
replaces.

**An image update starts a new layer and installs the packages again.** An upper layer records
changes against one image's files: over another, its copy of dpkg's database would hide the new
image's, and its copies of changed files would hide the new versions. So the layer belongs to the
image it was made over. `mkosi.postoutput` appends `skein.image=<the disk's sha256>` to
`skein-fleet.cmdline`, `root-overlay` keeps that value on the volume, and when the image booted is
another one it deletes the layer and starts an empty one. What carries across is a list:

1. After every dpkg run, dpkg's `post-invoke` hook (`/usr/lib/skein/record-packages`) writes to the
   volume the packages installed beyond the image (`/usr/lib/skein/image-packages`, written at
   build) that were asked for by name, not pulled in as dependencies.
2. When the layer is replaced and the list is not empty, `root-overlay` leaves a `reapply` marker.
3. On that first boot, `skein-reapply.service` installs the list's packages that the new image does
   not already have, and removes the marker. A name the mirror no longer has is dropped and named in
   the journal; when nothing could be installed (no network), the marker and the list stay, and it
   tries again a minute later.

So what is re-applied is decided by the list alone, and versions are the mirror's of that day, as
for any install. Everything else the old layer held (edits to `/etc`, files in `/root`, logs) is
gone with it. skein's substrate step, which installs every package the owner approved at each fleet
start (`src/fleet/substrate.rs`), is unchanged: on a kept root it finds them installed and does
nothing, and after an update it finds what the re-apply has installed.

`persist-check.sh`, which CI runs after the first build, proves this without a hypervisor: it runs
the initrd's own `root-overlay` over the unpacked root with an ext4 `skein-root` volume, and boots
it four times under `systemd-nspawn`: a package installed in boot 1 is there in boot 2; boot 3, on
a changed image, has the new image's files and not the package, and the re-apply installs it again;
boot 4 still has it, and removing it takes it off the list. The image's own tree is unchanged at the
end. What it does not run is the initrd itself; it checks the initrd carries the unit, its link and
the script. The initrd's half is booted by `krunboot.yml` under KVM, through `skein-krun`: the first
boot makes the `skein-root` volume's file system and installs a package, and the second boot, on
the same volumes, finds the package and a file written to `/etc` (`krunboot/ci/boot.py`). An image
update, boot 3 above, is not booted there.

```sh
image/persist-check.sh image/mkosi.output    # needs sudo, systemd-nspawn, zstd, cpio and network
```

The volumes:

Each is a disk of its own, mounted by label. The launcher (`krunboot/`) attaches each as a blank
sparse file the first time, with the label as its virtio-blk serial, and the guest makes the ext4
file system on any volume that has none: the initrd for `skein-root` (`root-overlay`), which it
then mounts, and `skein-volumes.service` for the other four, before `mkosi.extra/etc/fstab` mounts
them. The host may have no `mkfs.ext4` (a Mac has none) and the guest always does. Each formats only
a volume on which blkid finds nothing and whose first MiB is all zeros.

| Label | Mounted at | Why it persists |
|---|---|---|
| `skein-root` | `/run/skein-root` (by the initrd) | The root's upper layer: installed packages, and every other write to `/`, for as long as the image is the same. |
| `skein-boxes` | `/boxes` | The fleet root: every box, checkout and skein's own build. |
| `skein-docker` | `/var/lib/docker` | Docker's images, containers and volumes. |
| `skein-apt` | `/var/cache/apt` | Downloaded packages and, through `apt.conf.d/50skein-state`, the package lists. |
| `skein-local` | `/home/agent/.local` | The agent's own installs, which sbx lost at every restart. |

Every volume is made by `/usr/lib/skein/skein-mkfs <label> <device>`
(`mkosi.extra/usr/lib/skein/skein-mkfs`), the one place each volume's mkfs options are written;
whatever creates a volume runs it rather than a mkfs of its own: `skein-volumes` in the guest, and
`root-overlay` in the initrd, which runs the root image's copy from `/sysroot`. `skein-boxes` and `skein-local`
belong to `agent` (`-E root_owner=1000:1000`). `skein-boxes` has ext4 project quotas
(`-m 0 -O quota,project -E quotatype=prjquota`) and is mounted with `prjquota`: skein puts each box
in a project of its own and reads the box's use from it (`src/fleet/quota.rs`,
`docs/decisions/a-box-has-a-disk-of-its-own.md`). Their quota format is `quota_v2`, a module in
Debian's cloud kernel (`CONFIG_QFMT_V2=m`), which the kernel asks for at the mount and
`mkosi.extra/etc/modules-load.d/skein-quota.conf` loads at boot as well. `image.yml` makes a
volume with the built root's own `skein-mkfs`, mounts it with its `/etc/fstab` options, and runs
`tests/disk_quota.rs` on it. Each is optional: a missing `skein-root` makes the root's upper layer a tmpfs, and a missing one of
the other four (`nofail`) leaves its directory on the root's layer, so the fleet still boots. With
the lists and the `.deb` files on `skein-apt`, a re-apply downloads nothing it has fetched before. In an Incus container systemd ignores these device
lines, and the same four are Incus volumes attached at the same paths.

In an Incus container there is no initrd and no `skein.image=`: Incus keeps the container's own root
across restarts, systemd ignores the device lines, and the four `fstab` volumes are Incus volumes
attached at the same paths. An Incus image update there is Incus's own rebuild of the container,
after which the substrate step installs the approved packages again.

## Reproducibility

Five pins, all in `mkosi.conf` and `build.sh`:

- `Snapshot=`: every package, in the image, the initrd and the tools tree, comes from
  snapshot.debian.org at that instant, `debian-security` included.
- `SourceDateEpoch=`: every timestamp in every output, set to the snapshot's own time.
- `Seed=`: every UUID systemd-repart derives (the disk, the partition, the file system).
- `Environment=SYSTEMD_REPART_MKFS_OPTIONS_EXT4=-Ehash_seed=…`: the ext4 directory hash seed,
  which repart does not derive from `Seed=` and mke2fs otherwise draws at random. Without it two
  builds differed in that superblock field and nowhere else.
- mkosi's tag and commit, in `build.sh`.

Two more things two builds were found to differ in, and what holds them now: ldconfig's inode
cache and update-alternatives' log, removed by `RemoveFiles=`; and the order of the root tarball,
which mkosi takes from the build host's file system and `mkosi.postoutput` re-packs by name.

Measured: two builds from nothing (tools tree included) on the same machine match, which is what
CI checks on every change; and an Oracle ARM VM (Ubuntu 24.04, kernel 6.17, 4 cores) and GitHub's
`ubuntu-24.04-arm` runner produced the same `SHA256SUMS`, all six files, from the same commit.
x86-64 has been built twice on GitHub's runner and matched; it has not been built anywhere else.

To move to newer packages, change `Snapshot=` and `SourceDateEpoch=` together (the epoch is the
snapshot's time in seconds) and rebuild. snapshot.debian.org lists its snapshots at
`https://snapshot.debian.org/mr/timestamp/`.

The image's own apt sources name the live `deb.debian.org`, not the snapshot, so `apt-get install`
inside a running fleet gets current packages. The package lists the build fetched are removed from
the image for the same reason.

## Checking a built image

`probe.sh` runs inside a booted image, as root, and prints a PASS or FAIL line for each of: dockerd
runs a container (a static binary built with the image's own compiler, so no registry is needed),
bwrap makes a box's namespaces as uid 1000, the kernel offers Landlock ABI 6 or newer, and cgroup
v2 takes a child with memory and pids limits. It exits non-zero if any failed.

```sh
incus exec <instance> -- sh -s < image/probe.sh
```

## Not yet here

- The rest of the image pipeline the design (SKEIN-1993) asks for: syft, grype and cosign over
  the outputs, and a rebuild on every Debian security advisory.
- dm-verity over the root (see above for what it takes).
- A boot under Apple's hypervisor. `krunboot.yml` boots the image under KVM on GitHub's x86_64
  runner (SKEIN-1999); the arm64 image has not been booted, since GitHub's arm64 runners have no
  KVM and macOS is compiled there but not run.

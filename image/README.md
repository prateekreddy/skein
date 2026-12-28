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
- **Init:** systemd. Docker is not the system's: `agent`'s own user manager, kept running from boot
  by linger, runs a rootless `dockerd` and its `containerd` (below, "Docker"). systemd
  brings up the network with `systemd-networkd` by DHCP on `en*` and `eth*` only, leaving Docker's
  own links alone.
- **Packages:** `docker.io`, `docker-cli` and `docker-compose`, with what rootless Docker needs:
  `rootlesskit`, `slirp4netns`, `uidmap` and `dbus-user-session`; `bubblewrap` (0.12.0 at this snapshot; the
  launcher's `~/.local` overlay needs 0.10 or newer); `tmux`, `git`, `curl`, `jq`, `python3`,
  `build-essential`; `quota`, for the `setquota` that limits each box's project on `/boxes`;
  `sudo`, `apparmor`, and the small tools around them; WebKit's system libraries (below). The full
  list is `Packages=` in `mkosi.conf`, and the resolved set is the manifest.
- **AppArmor profile for bwrap** (`mkosi.extra/etc/apparmor.d/bwrap`): grants `userns` to
  `/usr/bin/bwrap` and nothing else. On a host with Ubuntu's
  `kernel.apparmor_restrict_unprivileged_userns=1`, a container's bwrap cannot make a box without
  it, and the sysctl is the host's to change, not the container's. Debian's kernel has no such
  restriction, so in the VM it changes nothing.
- **User:** `agent`, uid 1000, in no group but its own: not `sudo` and not `docker`. What it may
  run as root is listed command by command, below ("sudo"). Its subordinate ids are
  100000–165535 (`/etc/subuid`, `/etc/subgid`), which rootless Docker maps a container's users to.
- **npm's global prefix** is `/usr/local/share/npm-global`, owned by `agent` (`/etc/npmrc`), so
  `src/npm-install.sh` installs a global package without the `sudo npm` it falls back to on a
  root-owned prefix (SKEIN-2018).
- **Layout bootstrap.sh expects:** `/boxes` exists and belongs to `agent` (it is the fleet root,
  and bootstrap.sh builds under `/boxes/.skein`); `/usr/local/bin/skein` is already the link to
  `/boxes/.skein/skein` that bootstrap.sh would otherwise make with `sudo ln`; and the host's skein state is mounted at a path ending in
  `/.skein`, which is how bootstrap.sh finds the fleet volume. In the VM that is
  `/mnt/host/.skein`, the virtio-fs tag `skein-home` (`mnt-host-.skein.mount`, which runs
  only under a hypervisor); in a container, Incus attaches the directory there instead.
- **The cockpit at every boot** (`skein-cockpit.service`, as `agent`, in a scope of `agent`'s user
  manager; "Docker" says why): on a fleet that has been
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
- **Ready, the clock, and power-off** (`skein-ready.service`): one vsock connection to the VMM. The
  guest says it is ready on it, asks the host's time every 10 s and sets its clock when that is
  more than a second off, as it is after the host has slept, and powers off when told to.
- **Volumes grown at boot** (`skein-grow.service`): `skein-fleet resize --disk` makes a volume's
  file larger while the VM is off, and this grows each mounted volume's ext4 to its disk.
- **apt sources:** Debian's live mirror for trixie and trixie-updates
  (`mkosi.extra/etc/apt/sources.list.d/trixie.sources`) and trixie-security
  (`debian-security.sources` beside it), not the build's snapshot.
- **Debian's security updates**, installed once a day by Debian's own `unattended-upgrades`
  (below, "Security updates").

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
| rootless dockerd's and containerd's OOM score | `dockerd::shield` | `sh -c 'echo -500 > /proc/<pid>/oom_score_adj'`, that value only |
| packages | `src/package-install.sh` and bootstrap.sh's copy | `fuser` on apt's two locks, `apt-get update -qq`, `dpkg --configure -a`, `apt-get install -y -qq <names>` |
| a box's disk limit | `src/fleet/quota.rs` | `setquota -P … /boxes` (`skein-quota`) |

Read from every `sudo` in `src/`, `image/` and `bootstrap.sh` (`git grep -n -w sudo -- src image
bootstrap.sh`). Left out, and what happens in the VM instead:

- `sudo <dockerd's argv>` (`dockerd.rs`, the watchdog's restart): Docker is rootless here, and the
  watchdog starts it through `agent`'s user manager (`systemctl --user start docker.service`),
  with no sudo (SKEIN-2017).
- `sudo mkdir -p /etc/docker && sudo python3 - …` (`fleet::install_docker_config`): a rootless
  daemon reads `agent`'s own `~/.config/docker/daemon.json`, which skein writes as `agent`
  (SKEIN-2017).
- `sudo ln -sfn …/skein /usr/local/bin/skein` (bootstrap.sh): the image ships the link.
- `sudo mkdir -p /boxes` and `chown` (bootstrap.sh, `src/fleet/create.rs`): `/boxes` is `agent`'s.
- `sudo npm install -g` and the `$_skein_as` lines around it (`src/npm-install.sh`): npm runs
  package scripts as root, so this cannot be held to anything. It is reached only when npm's prefix
  is not writable, and the image's is `agent`'s (above).
- `sudo tar` and `mkdir` (`src/fleet/resize.rs`, `skein save`): root to the agent would be root to
  whatever `tar` is told to write. Where sudo refuses, they run in a user namespace of `agent`'s own
  subordinate uids, which reads what a box or its containers left there (SKEIN-2162).
- `sbx exec … sudo sh -c` (`src/fleet/unowned.rs`), `sudo iptables` (`src/health/sandbox.rs`):
  commands printed for a person on the host, not run by skein.
- `src/sudo-shim.sh`: it runs inside a box, where sudo cannot work.

The Docker socket used to be the way around all of this: `agent` was in `docker`, and a daemon
running as root is root to anything that can reach its socket. Docker is rootless now (below), so
the socket is `agent`'s, and a container started through it can do what `agent` can, no more.

`sudoers-check.sh`, which CI runs after the first build, is the proof. In the built root, under
`systemd-nspawn` as `agent`, it asks sudo (`sudo -n -l <argv>`) about each use in the table as
skein spells it, runs the cgroup, kill and apt ones for real, and asks about thirty-two commands
beside them that must be refused (`id`, a shell, a write to `/etc/shadow`, a `..` out of the
cgroup tree, a value that is a command, an apt option or a local `.deb`, and each use left out
above). With `NOPASSWD: ALL` restored it fails.

```sh
image/sudoers-check.sh image/mkosi.output    # needs sudo, systemd-nspawn, zstd and network
```

## Docker

Rootless, by the owner's choice of 2026-12-21 (SKEIN-2016). A box reaches the Docker socket on
purpose (docs/decisions/a-box-is-covered-not-enumerated.md, R11), and a root daemon makes that
reach root on the VM: `docker run --privileged -v /:/host` writes `/etc`. With the daemon running
as `agent`, the same command gets a container whose root is `agent` mapped into a user namespace,
and `/host/etc` and `/host/etc/shadow` are root's.

- **Who runs it:** `/etc/systemd/user/docker.service`, enabled for every user and started by
  `agent`'s user manager, which linger (`/var/lib/systemd/linger/agent`) starts at boot. It runs
  Debian's `dockerd-rootless.sh` (rootlesskit, with slirp4netns for the network). The system's
  `docker.service`, `docker.socket` and `containerd.service` are disabled.
- **Where things moved:** the socket is `/run/user/1000/docker.sock`, and `/run/docker.sock` is a
  link to it (`tmpfiles.d/skein.conf`), so a `docker` with no `DOCKER_HOST` finds it. A box's own
  `/run/user/1000` is a tmpfs (`fleet::walls`, `run_covers`), and the socket alone is bound back
  into it (`rootless_docker`); a visiting box gets nothing. Images and containers are in
  `/var/lib/docker/rootless`, owned by `agent`, on the same `skein-docker` volume as before.
  The daemon's config is `~/.config/docker/daemon.json`, `agent`'s, which the image writes and
  `fleet::install_docker_config` keeps.
- **The cgroup driver is systemd's.** In rootless mode the cgroupfs driver means no cgroups at
  all, so no ceiling and no `cgroup.kill`. On the systemd driver a container is a scope under
  `agent`'s user manager, and `--cgroup-parent` names a slice, not a path.

**Where a box and its containers are, plainly (SKEIN-2020).** Everything is under
`agent`'s user manager, in `user.slice/user-1000.slice/user@1000.service/skein.slice`:

- a box's containers in `skein-containers.slice/skein-containers-<box>.slice` (the box's name
  escaped as systemd escapes it, so `web-main` is `skein-containers-web\x2dmain.slice` and not a
  child of `web`'s), which the docker shim stamps on every `run`, `create` and compose service
  (`fleet::container_cgroup_parent`);
- the box itself in `skein-boxes.service/boxes/<box>`, a delegated user unit whose one process, a
  `sleep`, is in its `keeper` child (`fleet::BOXES_UNIT`). A unit of its own, so a skein-server
  restart ends no box.

So the fleet's one ceiling, `skein=` in the plan, is written on `skein.slice` and covers boxes and
containers together, first come, as `/skein` did when containers were in `/skein/containers`; the
containers' share is on `skein-containers.slice` inside it. Both go through `agent`'s user
manager (`systemctl --user set-property --runtime`, `fleet::boxcgroup`).

skein decides this in one place, `fleet::boxes_tree`, and hands the launcher its answer
(`SKEIN_BOXES_CGROUP`). The boxes go under the user manager only when Docker is rootless,
`skein-boxes.service`'s cgroup exists, the cgroup2 mount has `nsdelegate`, and skein is itself
under the user manager (below): there a box's
cgroup is `agent`'s, the read-only cgroup cover keeps a box from writing it, and `nsdelegate` is what
keeps a box that mounts a cgroup2 of its own from writing the limits at that mount's root, its
own cgroup. Without any one of them the boxes stay in root's `/sys/fs/cgroup/skein`, made through
sudo, with a ceiling of their own beside the containers', and `skein doctor` says why.

The launcher can move a box into `agent`'s cgroups only from a process already under `agent`'s
user manager, since the kernel asks for write access at the common ancestor, so that is the fourth
condition: a skein-server started anywhere else keeps its boxes in `/skein`, as before, and the
memory line of Health and `skein doctor` say why (only where Docker is rootless). So
`skein-cockpit.service`, a system unit for its order after the volumes and the host's mount and for
the console, moves its script into a scope of `agent`'s user manager (`systemd-run --user --scope`,
in `app.slice`, outside `skein.slice`) before it does anything; the door, the server and every
launcher are in that scope, and a restart of the server ends no box.

What still holds: each box's containers are in one cgroup of their own, which `agent` may write
without sudo (systemd delegates the user manager's subtree to it), so a box's stop ends them with
one write to its slice's `cgroup.kill` (`fleet::box_containers_end`), and skein's pressure
counters, `skein doctor`'s ceilings and the unowned-cgroup sweep read the new path.

**Out of memory.** The daemon and containerd run as `agent`, which may raise a process's
`oom_score_adj` but not lower it, so `dockerd::shield` lowers them through the one sudo rule
above.

`docker-check.sh`, which CI runs after the first build, is the proof. It boots the built root
under `systemd-nspawn --boot` and, as `agent`:

1. finds the daemon rootless and on the systemd driver, with no `dockerd` running as root;
2. starts `docker run --privileged -v /:/host`, each container saying it started, and has it
   fail to write the VM's `/usr`, read `/etc/shadow` and make a block device, and finds the
   VM's `/etc` unchanged after a container writes into `/host/etc`. That write "succeeds",
   into the daemon's own copy of `/etc` (rootlesskit's `--copy-up=/etc`, a private tmpfs of
   links to the real files), so it is judged on the VM's disk rather than by its exit;
3. runs `docker run`, `docker build` and `docker compose up`;
4. runs `tests/image_docker.rs`, which starts containers through the box's own docker shim, by
   `run` and by compose, finds each in the box's slice where `fleet::box_container_cgroup` says
   it is, and ends them with `agent`'s own write to that slice's `cgroup.kill`.
5. runs `tests/fleet_launch/oneceiling.rs` in the guest, from a unit of `agent`'s user manager as
   skein-server would be: it finds `fleet::boxes_tree` putting the boxes under the user manager on
   this mount table, starts a box with the installed launcher and real bwrap, and has the box run
   `docker run` through its shim, then hold 100 MiB while its container holds another 100 MiB
   under a 192 MiB ceiling on `skein.slice` with no swap. One of them is killed, and the kill is
   counted on `skein.slice`.

With the system's dockerd enabled again and `agent` in `docker`, it fails.

```sh
image/docker-check.sh image/mkosi.output    # needs sudo, systemd-nspawn, zstd, cargo and network
```

The test starts its box through the server's own launch (`fleet::session_script` and the
installed launcher) rather than through a server. The server the image starts is `install.yml`'s,
in the booted VM (`krunboot/ci/one-ceiling.py`): it has that cockpit make a box, starts a container
from the box's shell, and reads Health's memory line, which names the boxes skein finds under
`skein-boxes.service` and those with a container in their own slice of `skein-containers.slice`.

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

## node and npm

Debian's `nodejs` and `npm` (SKEIN-2018), from the same snapshot as every other package, so they
are verified by the archive's signatures and the image still builds byte for byte the same on both
architectures. At this snapshot that is Node 20.19.2 (`+dfsg-1+deb13u3`, from trixie's security
updates) and npm 9.2.0; claude-code, the npm package every box runs, needs Node 18 or later. Node
20 has left upstream's support, but Debian's security team keeps trixie's for the release's life,
and a fleet's `apt-get` reaches those updates on the live mirror.

npm's global prefix is `agent`'s (above, "What is in it"), so an approved npm request installs
through `src/npm-install.sh` as `agent`, with no sudo. `npm-check.sh` proves it in CI: as
`agent`, with a `sudo` on the PATH that fails the check if it is called, it runs the script an
approved request runs and checks the package's command runs from the prefix and `npm ls -g` lists
it.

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

## Security updates

A VM stays up for months and its image is of the day it was built, so holes are closed in two ways
(SKEIN-2187), and neither does for the other:

- **Every package but the kernel is updated in the running VM.** `skein-security.timer` starts
  `skein-security.service` a quarter of an hour after each boot and then once a day. It fetches the
  list of `debian-security.sources` alone, checked by apt against Debian's own keys, and
  `unattended-upgrades` installs what is newer there: only packages whose archive says it is Debian's
  security archive (`apt.conf.d/60skein-security`). What it installed is on `skein-root`, so it is there
  at the next boot. A new image starts without it, and the first run after that boot puts it back.
- **The kernel comes with a release of skein.** The VMM boots `skein-fleet.vmlinuz`, a file of the
  release on the host, so a kernel that apt installed in the VM would never run, and `linux-image-*` is
  left out. A release built with a newer `Snapshot=` brings the fixed one, `skein-fleet update` boots
  it, and the page says when there is such a release (`src/update/released.rs`).

  Once a week `.github/workflows/kernel.yml` runs `kernel-check.sh`, which compares the kernel of
  `Snapshot=` with the newest in Debian's `trixie` and `trixie-security`. When it is behind the run
  fails, which GitHub mails, and its one line says which `Snapshot=` and `SourceDateEpoch=` to set.
  Setting them and releasing are a person's. An archive that cannot be reached is a warning on a
  passing run. By hand, for this snapshot or another:

  ```sh
  image/kernel-check.sh [SNAPSHOT]    # needs debian-archive-keyring; not root
  ```

An image fetched for every fix would restart the VM, and end what runs in the boxes, each time Debian
fixes a library.

**Nothing is restarted by it.** `skein-security.service` sets `SKEIN_SECURITY_UPDATE`, and with that
`/usr/sbin/policy-rc.d` answers no to every package script that asks to start, stop or restart a
service; for an install somebody asked for it answers yes. What was running then keeps the old version.
After each run `security-said` writes to `/run/skein-security` which packages that is so for (a program
still maps a file that has been replaced), and the Inbox says so, with the command that restarts the
VM. A Python or shell program that has read its old source is not found that way. After a week with no
good run the Inbox says that too, with the last thing the failed run said.

**It keeps out of the way of other installs.** A run that finds apt's lock taken, by a package a box
asked for, ends there. A run that failed is made again an hour later, and starts by finishing what one
that was cut off left (`dpkg --configure -a`). The other way round, an install waits a minute for the
update (`DPkg::Lock::Timeout`). A file of `/etc` that was changed here is kept.

`krunboot/ci/security.sh` checks this in the booted VM: against Debian's archive as it is that day, and
against archives of the test's own for a service that must keep running, a package of another archive, a
kernel, a wrong key, a lock that is held and a run that is cut off.

What Debian fixes only in a point release of trixie, and not in its security archive, comes with skein's
releases.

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

`probe.sh` runs inside a booted image, as root, and prints a PASS or FAIL line for each of: agent's
rootless dockerd runs a container (a static binary built with the image's own compiler, so no registry is needed),
bwrap makes a box's namespaces as uid 1000, the kernel offers Landlock ABI 6 or newer, and cgroup
v2 takes a child with memory and pids limits. It exits non-zero if any failed.

```sh
incus exec <instance> -- sh -s < image/probe.sh
```

## Not yet here

- The rest of the image pipeline the design (SKEIN-1993) asks for: syft, grype and cosign over
  the outputs, and a rebuild by itself when Debian fixes the kernel (today a weekly check says that
  one is due: "Security updates").
- dm-verity over the root (see above for what it takes).
- A boot under Apple's hypervisor. `krunboot.yml` boots the image under KVM on GitHub's x86_64
  runner (SKEIN-1999); the arm64 image has not been booted, since GitHub's arm64 runners have no
  KVM and macOS is compiled there but not run.

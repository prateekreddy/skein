# A box has a disk of its own

**Status.** Settled by the owner on 2026-12-21 (SKEIN-1521): **soft limits**. The accounting half
is built (`src/fleet/quota.rs`); the image it is written for (skein's own VM, SKEIN-1993) is not.

**Decision.** skein does not restrict a box that is struggling while the fleet has disk. It
measures each box's use exactly, tells the box and asks (the disk asks in the Inbox, as today), and
refuses only when the fleet's own disk is nearly full. On a `/boxes` volume that keeps ext4 or XFS
project quotas, each box's directory is a project of its own, numbered by the directory's inode,
and its use is read from the project in one `statfs` instead of a walk of every file. Each project
gets a block hard limit of the volume less the fleet's floor, which no box reaches while another
box holds anything: a runaway guard, never a share. Where the volume keeps no projects, which
includes every sbx fleet a v0.2.0 install runs, the walk stays.

**Date.** Proposed 2026-12-15; settled 2026-12-21.

**Decided by.** The owner, answering `~/shared/skein-notes/designs/own-the-vm.md` §11 question 6,
recorded in its §12 answer 6: "Disk limits are soft. Do not restrict a box that is struggling while
disk is free. Warn and ask. Refuse only when the fleet's own disk is nearly full." That replaces
checkpoint decision 7's "hard limit: Yes" (2026-11), which candidate A below was written for, and
agrees with product-review E ("soft"). Decision 7's other half, that skein may delete dead items,
is untouched by it.

**Why soft, and why quotas.** The cost this record set out to remove was never the absence of a
wall. It was what skein builds to make up for not knowing who holds the disk: nine mechanisms in
§2, and a five-minute-old walk of 383,606 files feeding all of them. A wall would have bought exact
figures as a side effect. A project quota buys them directly, at the moment of writing, without
stopping anything. sbx's kernel could not: it has no quota code at all (§1). The v0.3 VM runs a
Debian kernel with a separate data volume for `/boxes` (own-the-vm.md §4 and §7.1), and Debian's
kernels build ext4 and XFS quotas in.

### 0. The v0.3 mechanism, as built (2026-12-21)

**One project per box, numbered by its directory's inode.** Inode numbers are unique on one
filesystem while the directory exists, so no register of ids is kept and none can go stale. A
volume moved by a fleet resize gives every directory a new inode, and the next start moves the box
into the new project. `quota::project_for` reads it; a number over `u32` is walked instead.

Every way of starting a box does it, a job's visiting box included, while nothing in the box runs
(`Start::adopt_disk`, SKEIN-2116). It never stops a start. A box over its allowance is only measured
by it: an allowance is asked about and stops no write. A box that already holds as much as the
limit itself, the volume less the floor, is not put in its project and is walked until a start finds
it holding less, since a box over its limit can write nothing and would not come up.

**Who may do what, measured on a loop-mounted ext4 and XFS on the owner's Oracle VM** (kernel
6.17, `~/skein-v03/softdisk`, the commands in `tests/disk_quota.rs`):

| step | needs | measured |
|---|---|---|
| put a directory in a project, `FS_IOC_FSSETXATTR` | the owner, in the initial user namespace | `chattr +P -p <ino>` as the unprivileged owner succeeded on both |
| the same from inside a box | refused | the kernel's `fileattr_set_prepare` refuses a project change from any user namespace but the first, so a box cannot move its files out of its project |
| new files take the directory's project | the inherit flag on the directory | yes, three levels down |
| files that existed before | moved one by one | `lsattr -p` showed an earlier file still in project 0, so `quota::adopt` moves every entry, then sets the directory's own flag last |
| give the project a limit | `CAP_SYS_ADMIN`: `sudo -n setquota -P` | the one privileged step |
| read the project's use | without privilege, through `statfs` on the directory, **only while the project has a limit** (`ext4_statfs_project`, `xfs_qm_statvfs`) | `df` on the box directory answered with the limit as its size and the project's use as its used |
| what the reading says | the blocks charged to the project | 52,441,088 bytes against `du -sB1`'s 52,445,184; the 4,096 between them was the one file not yet moved into the project |

The last two rows decide the limit. Reading a project's use directly (`quotactl` `Q_GETQUOTA`)
needs `CAP_SYS_ADMIN`, which skein-server does not hold; `statfs` needs a limit. So the choice
between "no hard block" and "a hard limit far above the share" is made for us: **a hard limit far
above the share, set only so the figure can be read, and placed where the fleet guard already
refuses.** It is the volume less the fleet's floor (§0.2), so a box reaches it only by taking every
byte but the floor while every other box holds nothing. No soft limit: a soft limit becomes hard
after its grace period, which is a wall nobody chose.

**What one project covers.** Everything under `/boxes/<name>`: the worktree (`tree`), the home with
its caches and `CARGO_TARGET_DIR` build output, the box's `tmp` and `vartmp`, and the anchor and
socket files. `box-session.sh` binds each of them from under the box directory, so every block a
box writes there is charged to it as it is written. A file moved or linked into a box from outside
is refused with `EXDEV` (the kernel will not let an inode join another project's tree by name), so
`git clone` from a mirror on the same volume copies instead of hard-linking, and the box is charged
for the copy it actually holds. A file moved out of a box into a directory with no project keeps
the box's project: no box can write outside its own directory, so only skein does that.

**What it does not cover.**

- **Docker's data.** One daemon serves every box, and its data root is its own volume (`/dev/vdd`
  on sbx, a separate disk in the v0.3 image), with images and layers shared between boxes. No
  project quota can charge a shared layer to one box. It stays attributed as today: the image store
  is its own line in the health check (`health::disk_verdict`'s images half), cleared by a prune
  the person runs, and a box's containers' anonymous memory is shown under `skein/containers`.
  Per-box charging waits for Docker per repo, which the owner has deferred (own-the-vm.md §12).
- **The substrate**, `/boxes/.skein` and `.repo-tools`: no box's project. The fleet's own total
  (`df` on the volume) counts them, and `substrate_strays` reports what in there nobody owns.
- **The store on the host**, `~/.skein` and `~/shared`: not on the volume at all.

#### 0.1 Detected from the filesystem, never from a setting

`quota::box_bytes` answers for a box only when its directory carries its own project with the
inherit flag **and** `statfs` there answers smaller than the volume. Each way that fails is a way
the figure would be wrong, and each falls back to the walk (`fleet::tree_bytes`), per box:

- sbx's kernel has no quota code, and its `/boxes` is overlayfs over an ext4 made without the
  `project` feature: the project ioctl answers `EOPNOTSUPP`, `quota::adopt` answers `Unsupported`
  without spawning anything, and every box is walked as in v0.2.0;
- a volume mounted without `prjquota` ignores limits, so `statfs` answers with the volume's size;
- `setquota` missing or `sudo -n` refused: no limit, the same answer;
- a box not yet moved into its project, or with a file that could not be moved: its directory's
  flag is never set, so it is walked rather than under-counted.

`tests/disk_quota.rs` holds both halves on a real volume: an adopted box read from its quota equals
`du -sxB1`, and the fleet's figure for it includes 8 MiB in a directory the walk cannot read; a box
on the same volume never adopted is read by the walk.

#### 0.2 The fleet guard: what is refused, when, and who is asked

**What existed.** Two disk asks per box, both of which held one command per crossing (then hourly):
the fleet's ask when the boxes' disk passed `DISK_FULL_PCT` (85%), and the allowance ask when a box
was more than `DISK_HOLD_OVER_PCT` (10%) over its own share. The second restricts a box while the
fleet has disk, which the owner's answer rules out.

**What changed.** Both asks are still made and worded as before, so a box is told what it holds,
what it can clear, and that `skein_request_disk` asks the owner. Neither holds anything while the
boxes' filesystem has more than its floor free. Past the floor, a disk ask's hold is the guard: the
next command of each box asked to clear is held, with a first paragraph that says plainly why
(`words::fleet_full` in `src/resource_signal.rs`), and the person is asked through the health
check's row in the Inbox, which a filesystem past 85% has already raised. `DISK_HOLD_OVER_PCT` and
the function that applied it are deleted.

**The floor** (`quota::fleet_floor_mib`): 5% of the volume or 4 GiB, whichever is more, and never
more than half the volume.

- 5% is ext4's own default reserve (`mke2fs -m 5`), the margin its authors keep so allocation does
  not fragment and root can still write; a data volume made `-m 0` has none unless skein keeps it.
- 4 GiB is the heaviest writer measured on a fleet, a cargo build at about 1 GB a minute (§3 B),
  for the three minutes between crossing the floor and the next command being held: the 30 s gate
  on `fleet_resources`, the 60 s resource tick that writes the hold, and the agent's next call;
  with one more build beside it.
- Half the volume at most, so a small test volume is not refused while empty.

On today's 120 GiB fleet that is 6 GiB. What "nearly full" is measured against is `df`'s
Available on the boxes' filesystem, which leaves out the blocks a filesystem keeps back.

---

## Before the owner's answer (2026-12-15)

The sections below were written for a hard limit on sbx's kernel, and their measurements are of
that fleet. They stay because the measurements are still what a v0.2.0 fleet is, and because §2's
inventory is the machinery the exact figures now let go.

---

## 1. What this fleet's stack allows (measured 2026-12-15)

Measured read-only from inside the workshop box. The fleet is a Docker container inside the sbx
microVM, and every box is a bwrap namespace inside that container.

| question | answer | how it was read |
|---|---|---|
| kernel | Linux 7.0.14, arm64, 16k pages | `uname -a` |
| what `/boxes` is | the container's overlayfs root. Its upper layer is on `/dev/vdb`, ext4, 120 GiB, currently 92% used (9.2 GB free) | `findmnt -T /boxes`, `/proc/partitions`, `/sys/fs/ext4/vdb`, `df` |
| quotas on that ext4 | mounted with `noquota` | `/proc/fs/ext4/vdb/options` |
| quota support in the kernel at all | **none.** the kernel's quotactl system call is only a weak stub, there is no `dquot_*` code, and `/proc/sys/fs/quota` does not exist | `grep quotactl /proc/kallsyms` shows `W __arm64_sys_quotactl` |
| XFS project quotas | XFS is built in, but with no quota code (no `xfs_qm_*` symbols) | `/proc/kallsyms` |
| btrfs (subvolume qgroups) | not in the kernel | `/proc/filesystems` |
| loop devices | the driver is built in (its configure and fallocate functions are in the kernel's symbol table); `max_loop=8` devices are pre-made; `/dev/loop-control` is char 10:237 | `/sys/block/loop*`, `/sys/module/loop/parameters`, `/proc/misc` |
| freeing space through a loop device | possible: the loop driver and overlayfs both have a fallocate function in the kernel, so a discard inside an image can punch a hole in the image file on vdb. vdb itself is mounted with `discard` | `/proc/kallsyms`, `/proc/fs/ext4/vdb/options` |
| FUSE | built in (`fuse`, `fuseblk`), but `/dev/fuse` does not exist in the container's `/dev` | `/proc/filesystems`, `ls /dev` |
| tools | `mkfs.ext4`, `mke2fs`, `losetup` and `mount` are installed in the sandbox. `fuse2fs`, the XFS quota tool, `setquota` and `btrfs` are not | `which` |
| sandbox root | the fleet container runs in the initial user namespace with every capability in its bounding set (`CapBnd 000001ffffffffff`), no seccomp, and `sudo -n` works for the launcher (`box-session.sh` already uses it for cgroups at every box start) | `/proc/1/status`, `/proc/1/uid_map` |
| the container's `/dev` | a minimal 64 MB tmpfs: `null`, `zero`, `full`, `random`, `urandom`, `tty`, `ptmx`. **No loop nodes, no `loop-control`, no `fuse`** | `ls /dev` |
| Docker | the fleet's dockerd keeps its data on a separate disk, `/dev/vdd`, 80 GiB, ext4, `noquota` | `findmnt`, `/proc/fs/ext4/vdd/options` |

**What could not be checked from inside a box**, because a box has no capabilities and `sudo` does
not work in one:

- **Whether the container's device cgroup lets sandbox root use loop devices.** Sandbox root has
  CAP_MKNOD and CAP_SYS_ADMIN, so it can create `/dev/loop-control` and mount. But Docker
  attaches a device filter to a container that is not `--privileged`, and a minimal `/dev` suggests
  this one is not. If loop devices (block major 7) are denied, attaching an image fails with
  "Operation not permitted". Only a probe run as sandbox root can tell, and that touches the live
  fleet, so it is the owner's to run (question 1).
- **How sbx created the container** (`--privileged`, `--device`, `--cap-add`). Only the host can see
  that, with `docker inspect` on the microVM side or in sbx's own configuration.
- **What `/dev/vde` is** (1 PiB, writable, not mounted in the fleet's namespace). It is probably
  sbx's own. It is not used here.

The probe, for sandbox root (from `sbx exec`, not from inside a box). It creates a 1 GB sparse file
in `/var/tmp` and removes it:

```sh
sudo sh -c '
  [ -e /dev/loop-control ] || mknod /dev/loop-control c 10 237
  truncate -s 1G /var/tmp/disk-probe.img && mkfs.ext4 -q -m 0 /var/tmp/disk-probe.img
  dev=$(losetup -f --show /var/tmp/disk-probe.img) && echo "attached $dev"
  mkdir -p /var/tmp/disk-probe && mount "$dev" /var/tmp/disk-probe && echo mounted
  dd if=/dev/zero of=/var/tmp/disk-probe/fill bs=1M 2>&1 | tail -1   # expect: No space left
  umount /var/tmp/disk-probe; losetup -d "$dev"; rm -rf /var/tmp/disk-probe /var/tmp/disk-probe.img'
```

If `losetup` creates the node itself or `mknod` is allowed, and `mount` succeeds, candidate A
works on this fleet as it stands.

---

## 2. Today's disk machinery, traced

The item asks for one list of what is on disk and one remover. Measured on `rebuild/disklimit`
(branched from master on 2026-12-15), callers counted with `grep -rnw <name> src tests`.

### 2.1 Lists: eleven, built in four places

| list | where | read by | removes? |
|---|---|---|---|
| each box's charged total, a walk of every file | `fleet_disk_usage`, `src/fleet/disk.rs`, behind a 5-minute gate, less `charge_ci_builds` | `board.rs`, `resources.rs`, `diskask.rs`, `resource_signal.rs` (the box's signal file), `health/disk.rs` (twice), plus tests | no |
| a repo's CI build output, charged to no box while under the repo's cap | `repo_ci_output`, `box_ci_dirs`, `src/fleet/cibuild.rs` | `charge_ci_builds`, `box_cleanables` | no |
| a box's clean items | `box_cleanables` and `box_cleanables_with_parts`, `src/fleet/clean.rs` | `clean_list` in `resource_signal.rs`, written into the box's signal file every tick | no |
| a repo's shared cache | `repo_cache_for_box`, `src/fleet/clean.rs` | `clean_list` | no |
| facts about each clean item (branch merged, session running) | `src/fleet/tidy.rs` | `resource_signal.rs` (the `disk-tidy` note) | no; it annotates the clean list |
| what nobody installed under `/boxes/.skein` | `substrate_strays` | `health/disk.rs` only | no, prints `rm -rf` |
| cargo targets whose worktree is gone | `orphaned_builds` | `health/disk.rs` only | no, prints a command |
| cargo targets nothing has written for N days | `stale_builds` | `health/disk.rs` only | no, prints `find … -delete` |
| records of boxes no longer on the board | `departed_box_records` | `skein doctor` "reclaimable" (`reclaimable_report`, `src/bin/skein.rs`) | no, prints a command |
| resize backups | `resize_backups` | the same | no, prints a command |
| Docker volumes nothing uses | `docker_volumes` | the same | no, prints a command |

There were also two different searches for cargo build directories: one in `disk.rs`, which
followed links and walked four levels from the box root, and `build_dirs` in `clean.rs`, which
never follows a link, stays on one device, and walks five levels under `home`, `tree` and
`vartmp`. So the same directory could be on one list and not the other. Worse, a box's
link to a directory outside the box was followed. `stale_build_advice` then printed a `find …
-delete` over a directory that was not the box's. This lane merges the two (section 7).

### 2.2 Removers: four, and printed commands for the rest

| remover | where | removes |
|---|---|---|
| the box's own `skein_clean` | `remove_listed`, `src/plugin/bin/skein-mcp` (Python, run inside the box) | only an item on the box's current list. Never follows a link, stays on the item's device, refuses an item marked not safe now |
| forgetting a departed box | `forget_departed_box`, `src/fleet/disk.rs`, called once from `src/sandbox.rs` at destroy | the departed box's state under `~/.skein`, with `std::fs::remove_dir_all` |
| destroy | the destroy script in `src/sandbox.rs` | `rm -rf` of the whole box directory, then its empty cgroups |
| empty cgroups of gone boxes | `src/fleet/unowned.rs` | cgroups only, never containers |

Everything else that is dead (strays, orphaned and stale builds, departed records, resize backups)
is a command printed for a person to paste. The header comment of `skein-mcp` still points at a
host-side clean of the repo cache as "the host's rule for its own clean". No such function exists
in `src/` any more, so that rule now lives only in the box's Python.

### 2.3 What nags, and from where

| nag | source | how often |
|---|---|---|
| "box over its share": ask, and hold one command when well over | `resource_signal.rs` writes the crossing into the box's signal file. `src/plugin/bin/skein-resources` speaks it from three places: the prompt hook, the held tool call, and the 30-second monitor | once per crossing, then hourly (`DISK_EVERY = 3600`), and a new crossing whenever hold flips to no-hold |
| "the fleet's disk is over 85%: the biggest boxes free X" | `announce::watch_fleet_disk`, into the box's mailbox, and the same figure as `FleetDisk` in the signal file | once per crossing, then repeated (Three counted 427 "fleet's disk no longer needs anything") |
| housekeeping facts | the `disk-tidy` note, `resource_signal.rs` | once per box |
| a disk request's answer | `src/diskask.rs` | per request |
| doctor, health, status line | `health/disk.rs`, `src/bin/skein.rs` | on demand |

### 2.4 How far today's code is from one list and one remover

- **Lists.** Eleven lists, built in four places (`disk.rs`, `clean.rs`, `cibuild.rs`, `tidy.rs`),
  with five timers between them (the 300 s disk gate, the 300 s clean list, the 60 s signal tick,
  the 30 s monitor, the 600 s unowned loop). The box's clean list is the only one with liveness
  (cargo locks, the box's own processes, running sessions). The doctor's lists have none: they
  print a command and leave the check to the reader.
- **Removers.** One real remover for live boxes, but it is in Python inside the box, so it can see
  only its own box. It decides "safe now" from a list up to five minutes old, and it cannot see the
  job queue: only "repo CI output" checks queued jobs (synapse-master, 2026-12-02: a target cleared
  while two of its jobs were queued). Dead items have no remover at all, only printed commands.
- **Distance.** The pieces exist and most of the hard rules are already written and tested: no
  link following, one device, pinned browsers, Node installs, sessions, cargo locks. What is
  missing is a single list with an owner on each row, removal on the sandbox side with the check
  done at the moment of removal, and a policy that lets skein act on dead rows.

---

## 3. The candidates

What happens at the limit is the question that decides between them. "Never fills the fleet" is
only true if a write fails, or the box stops, before the fleet's disk is full.

### A. An ext4 image per box, on a loop device (recommended)

`/boxes/<name>` becomes the mount point of `/boxes/.disks/<name>.img`: a sparse file the size of
the box's limit, `mkfs.ext4 -m 0`, attached with `losetup` and mounted by sandbox root. The
launcher mounts it before it writes anything, and the destroy script unmounts it, detaches it and
removes the file.

- **At the limit.** Any write in that box fails with ENOSPC. A build dies with "No space left on
  device", and only that box's build. Other boxes and the substrate never notice. Deleting needs no
  free space, so `rm` and `skein_clean` still work in a full box.
- **A full box can lock out its own agent.** Claude Code writes into `~/.claude` (shell snapshots,
  todos, its settings file), which is inside the image. A full image can break the Bash tool
  exactly when the agent needs it to clean up. The fix is a ballast: skein keeps a root-owned
  256 MiB file at the image's root, which no box can see because only `home`, `tree`, `tmp` and
  `vartmp` are bound into the box. When the box is full, skein deletes the ballast and tells the
  agent once that it is out of disk, how much room it has been given, and what its clean list
  holds. skein puts the ballast back once the box is a ballast's size under its limit.
- **Reading use costs one call.** A `statfs` on the mount replaces the file walk behind
  `fleet_disk_usage`: exact, instant and per box. The walk is then only needed to size clean
  items, and only for the box whose list is wanted.
- **Raising a limit is online.** `truncate -s`, then `losetup -c`, then `resize2fs`. A running box
  keeps running, so approving a disk request takes effect at once. **Lowering a limit is offline**:
  ext4 shrinks only while unmounted, so a lower limit applies at the box's next restart.
- **Space comes back to the fleet.** Mount with `discard`, or run `fstrim` on a timer. Then a
  deletion inside the image punches a hole in the image file, and vdb (mounted with `discard`)
  passes it on to the Mac.
- **Cost.** About 1–2% of each image goes to ext4 metadata, plus a 64–128 MB journal; only blocks
  actually written are allocated on vdb. With a pre-made pool of 8 loop devices, the fleet's 18 box
  directories need `losetup -f` to make more through `loop-control`. Each I/O goes through one more
  layer, and pages may be cached twice unless the loop runs with `--direct-io=on`. How much that
  slows a cold `cargo build` must be measured before rollout. Direct I/O through overlayfs is not
  verified here.
- **Failure modes.**
  - The fleet refuses loop devices (section 1). Then A cannot be built without the host changing
    how sbx makes the fleet, which the owner does not control. Fall back to B.
  - The fleet restarts. Its mounts are gone, and the launcher must re-attach and `fsck -p` each
    image before starting the box. A box whose image fails fsck does not start, and says so.
  - The limits add up to more than the disk. Each box is bounded but the fleet is not: 18 boxes at
    10 GB is 180 GB on a 120 GB disk. The guarantee "a box cannot fill the fleet" only holds for
    the fleet as a whole if the limits, plus a reserve for `.skein` and `.repo-tools`, fit the disk
    (question 3).
  - Fleet resize (a tar of every box tree). It must tar the image file with `--sparse`, or tar the
    mounted tree. Either works, but it has to be one of them.

### B. Measure, then freeze: a hard limit kept by skein, not by the kernel

skein keeps walking, and when a box passes its limit plus a margin, sandbox root writes `1` to the
box's `cgroup.freeze`.

- **At the limit.** Every process in the box stops mid-write: builds, the agent, and running
  `skein-job`s, which hold their cores and their place in the queue while frozen. A frozen agent
  cannot clean, so a person or skein's dead-item removal must free space before it is thawed.
- **It overshoots.** The walk takes minutes on 383,606 files and runs every five. A cargo build
  writes about a gigabyte a minute, so a box can be several GB past its limit before the freeze.
  "Cannot fill the fleet" holds only if the reserve is bigger than the worst overshoot.
- **Cost.** No kernel feature and no new device, and it works today. But the walk stays, the
  figures stay up to five minutes old, and the box-side machinery stays too: a freeze with no
  warning is worse than ENOSPC, so the 90% tell is still needed.
- **Use.** A fallback if loop devices are refused, and a bridge while A rolls out.

### C. Filesystem quotas (ext4 or XFS project quotas): impossible on this kernel

The kernel has no quota subsystem: `quotactl` is a stub, there is no `dquot` code, and XFS has no
quota code. vdb is mounted `noquota` in any case. SKEIN-730's "unavailable on the overlay" turns
out to be a kernel limit, not an overlay one. Only a different sbx kernel would change that, and
skein does not choose it.

**In v0.3 skein chooses the kernel**, and this is the candidate taken, as accounting (§0).

### D. btrfs subvolumes with qgroups: impossible

btrfs is not in the kernel.

### E. FUSE: a quota layer, or `fuse2fs` over an image without a loop device

`/dev/fuse` is missing from the container just as the loop nodes are, so it depends on the same
device-filter answer as A and gains nothing over it. Builds are full of small-file metadata work,
and FUSE is several times slower at that. `fuse2fs` is single-threaded and not installed. Rejected.

### F. A Docker container per box with `--storage-opt size=`

This needs XFS with project quotas under `/var/lib/docker`. vdd is ext4 and the kernel has no XFS
quota. It also falls in the Docker lane, which is parked. Rejected.

### G. A VM per box, each with its own disk (one sbx sandbox per box)

A real disk per box, and real isolation. But it means a VM's memory per box, sbx cannot add disks or
mounts to a running sandbox, and the whole in-fleet design assumes one VM. It belongs with the new
box format the owner plans for fleet recreation, not here.

---

## 4. Recommendation (2026-12-15, superseded by §0)

The owner chose soft limits, so neither A's wall nor B's freeze is built. What follows is kept for
the measurements in it. **A, with B as the fallback if the probe in section 1 fails.** A is the only candidate on this
kernel where the box hits a wall rather than skein. It also makes the measurement problem
disappear: one `statfs` per box replaces the most expensive recurring thing skein does. And it lets
most of the disk machinery in section 2.3 go, instead of adding to it.

**One number per box.** The image's size is the box's disk limit, today's `box_disk_limit`. A disk
request that is approved grows the image while the box runs. The "soft share, hold one command"
layer (owner, 2026-12-09) goes, because a limit the kernel holds needs no hold. What stays is one
tell at 90% of the box's own disk, once per crossing (PLAN 3.3), and one when the ballast is given.

**The limits fit the disk.** skein refuses, and says so in the request's answer, any limit that
would make the sum of every box's limit plus the reserve larger than vdb. Then no combination of
boxes can fill the fleet, and the fleet-level "biggest box frees X" note has nothing left to do.
What remains at fleet level is one health line, if `.skein` or `.repo-tools` outgrow the reserve.

---

## 5. Moving the existing boxes

One box at a time, each while it is stopped, idle first, the way versions roll out
(`versions-roll-out-when-idle.md`):

1. **Free the dead items first** (section 6). The fleet has 9.2 GB free today, and a box's copy
   needs as much free space as the box holds.
2. Stop the box. Make the image at the box's limit, or at its current use plus 20% if that is
   larger. If it is larger, say so: the box is over its limit from day one, and the owner raises
   the limit or the box cleans up.
3. Fill the image with `mke2fs -d /boxes/<name>` (no mount needed, keeps hard links, owners and
   times), or by mounting it and running `cp -a`. Then compare file counts and a sample of
   checksums. Do not trust `cp` without checking: `cp` has produced files of zeros on this fleet.
4. Rename `/boxes/<name>` aside, mount the image in its place, start the box, and remove the old
   tree only after the box has started and its agent has answered.
5. Start with the smallest boxes and stopped boxes. The workshop box goes last, as with every other
   fleet change.

A box that never moves keeps working as today, with today's soft limit, so the move can take as
long as it takes.

---

## 6. One list, one remover

**One list.** One function on the sandbox side lists every item on the fleet's disk. Each row has
an owner (a box, a repo, the fleet, or nobody), a kind, the bytes its removal would free
(`freed_bytes`, so hard links count once), facts (the current `tidy` facts), and whether it is live
and why. It is built from today's parts: `box_cleanables` and `repo_cache_for_box` give the rows a
box or repo owns. `substrate_strays`, `orphaned_builds`, `stale_builds`, `departed_box_records` and
`resize_backups` give the rows nobody owns. The box's signal file then carries the rows that box
owns. The doctor's "reclaimable" and the health disk line show the rows nobody owns. The 11 lists
in section 2.1 become views of one list, and a single build-directory search feeds it (section 7).

**One remover.** One Rust function on the sandbox side removes a row. It takes today's rules from
`remove_listed`: open each directory relative to its parent with `O_NOFOLLOW`, stay on one device,
remove a link as itself, and leave a mount inside alone. It checks liveness again at the moment of
removal, not from a list up to five minutes old. The box's `skein_clean` keeps its interface but
files a request (skein's request drop-box) instead of removing anything itself. skein's reconciler
removes on its next pass and answers with the measured bytes freed, which with A is a `statfs`
difference that cannot be wrong. `forget_departed_box` and the destroy script use the same
function.

**Who decides.** For dead rows (owner gone, or nobody), skein removes them itself, following
decision 7. Each removal is recorded, and shown as one quiet line in the cockpit, never as a
question. For rows a box owns, the agent decides, as the owner asked on 2026-12-14 ("isn't it
better for agent to figure what to drop"). Rows a repo owns are removed only while none of the
repo's boxes is running, which is today's rule, now enforced on the sandbox side where all the
boxes are visible.

### 6.1 The guarantee: nothing a running job uses, and no runtimes

The remover refuses a row, at the moment of removal, if any of these is true:

1. **Any process in the fleet** (not only the box's own) has its cwd, root or executable under it,
   or holds a file in it open or mapped. Today `BoxProcesses::holders` checks only the box's own
   processes. Dead rows need the whole fleet, because a workshop box may be using a departed box's
   output.
2. **A cargo build holds its lock** (`live_builds`).
3. **A running or queued `skein-job`** has its cwd under it, or under the checkout that contains it.
   Queued is the case that failed on 2026-12-02.
4. **It is a runtime.** Checked by the remover, not only the lister: `~/opt`, any Node install by
   its shape (`is_node_install`), `.cache/ms-playwright` and the browsers a test pins or a variable
   names (`PINNED_BROWSERS`, the box's browser dirs), anything that holds skein's links
   (`holds_skeins_links`), and the Rust toolchain (`~/.rustup`, `~/.cargo/bin`).

Each refusal gets its own test that builds the case, asks for the removal, and asserts the item is
still there. Each test is proved by breaking that one refusal and watching it fail.

---

## 7. The step taken now: one search for build directories

`orphaned_builds` and `stale_builds` now find cargo targets with `build_dirs`, the clean list's
search: no link followed, one device. Their own search, which followed links, is
deleted. Every candidate needs this, because one list needs one search. It also closes a real
fault: a box's link to a directory outside the box made the doctor print `find <outside> … -delete`
under that box's name. The test is
`a_build_reached_through_a_link_out_of_the_box_is_not_offered`, in `src/fleet/disk.rs`.

---

## 8. The stale charged figures (synapse-Two and synapse-Three, 2026-11-22)

Other boxes were not read for this, so these are the explanations the code supports. Each one
either predicts what the boxes saw or can be checked.

1. **The figure looks fresh but is up to about five minutes old, and nothing says so.** A box's
   signal file stamps the whole reading with the tick time (`Reading::at`), but its `disk_mb` comes
   from the disk gate. That gate is refreshed only every 300 s, and when it expires it hands back
   the old answer while the new walk runs behind it (`Gate::get`, in `src/util.rs`). skein measures
   again early (`measure_afresh`) only when a path on the box's clean list has disappeared. So a
   box that freed space any other way, with `cargo clean`, `rm`, or `git worktree remove` on
   something not listed, is still charged the old figure, and can still be held for it, for one
   gate period plus the walk. On a fleet of 383,606 files the walk itself takes minutes. Three said
   it did not know when to check again after "catches up within five minutes".
2. **Every box of a repo is charged a step change together.** `charge_ci_builds` stops charging a
   repo's declared CI output to the box holding it only while the repo's total is under its cap
   (`RepoCiOutput::exempt`, all or nothing). When synapse-master's CI target grows past the cap,
   every synapse box is charged its own CI directory again at once, without having written
   anything. When it shrinks, the charge drops again. That fits Three's "the fleet note says it
   holds 16G of a 10G share" against the 2–3 GB target it knew about, if Three holds a declared CI
   directory. It can be checked from skein's store, which is not a box: the synapse repo's declared
   CI directories and cap, and their sizes on 2026-11-22.
3. **A note keeps the figure it was written with.** The fleet-disk note goes into the mailbox
   carrying the box's figure at the time it was sent. Read later, it states an old number as if it
   were current.

With A, all three go: `statfs` is exact at the moment it is read, there is no exemption to
switch on and off, and a note does not need to carry a figure.

---

## 9. Done when (2026-12-15, for candidate A)

- **A box cannot fill the fleet.** On the real fleet (this cannot run in CI: it needs loop devices
  and sandbox root), a fixture box filling its image gets ENOSPC, while a second box writes 1 GB
  and the substrate's free space does not move. The limits plus the reserve are no larger than
  vdb, which the code refuses to break.
- **The disk nags stop.** The per-box hold, the hourly repeat in `skein-resources`, the fleet-level
  "biggest box" note and the over-share asks are deleted, not silenced. What is left is the 90% tell
  and the ballast tell, each once per crossing. A week of transcripts from the synapse boxes shows
  no disk text beyond those.
- **One list, one remover.** `grep` finds one build-directory search, one list function with the
  views in section 6, and one remover. Dead rows are removed by skein and recorded. Each refusal in
  6.1 has a test that was proved by breaking it.

**Rules out.** Adding another measurement, list, or nag to cover for a limit nothing enforces.
Removing anything without the checks in 6.1 at the moment of removal.

**Enforced at.** Nothing yet, except the single build-directory search (section 7).

## Questions for the owner

Answered on 2026-12-21 by "soft" (§0): questions 1, 2, 3 and 7 were about a hard limit and fall
away; question 4 (the `none` setting) keeps today's meaning; 5, 6 and 8 still stand.

1. **Run the probe in section 1** as sandbox root (or allow skein to run it once at its next start).
   It decides between A and B.
2. **One number:** is the hard limit the box's share itself, with an approved request growing it
   while the box runs, and the hold-one-command layer deleted? Recommended: yes.
3. **No overcommit:** may skein refuse a limit that would make the limits add up to more than the
   disk less a reserve? With 18 box directories on 120 GB, the average is about 6 GB, so some
   stopped boxes would have to shrink or go. Recommended: yes, and dead items cleared first.
4. **The `none` setting** (a box may use the whole disk): drop it, or make it mean "the disk less
   the reserve"? Recommended: drop it.
5. **Dead items skein removes without asking:** departed box records and their stale git tokens,
   resize backups older than 7 days, an empty `/boxes/<departed>`, substrate strays, and cargo
   targets whose worktree is gone. Does decision 7 replace SKEIN-1242's "never automatic deletion"
   for exactly these? And are stale builds (old but still owned by a live box) the box's to decide,
   not skein's? Recommended: yes to both.
6. **CI output exemption (SKEIN-1476):** with an image per box, the CI directory is inside the box's
   image. Recommended: drop the exemption, and give the box that runs CI a limit that includes it.
7. **Moving a box stops it** for the copy: minutes per GB, done when idle, one box at a time.
   Acceptable?
8. **Out of this design:** Docker's disk (vdd, 80 GB, which every box can fill through Docker), the
   Mac's disk behind `~/.skein` and `~/shared` (virtiofs, 94% full on 2026-12-14), and `.local` in
   memory. Each needs its own answer.

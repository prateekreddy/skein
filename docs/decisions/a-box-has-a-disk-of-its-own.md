# A box has a disk of its own

**Status.** Settled by the owner on 2026-12-21 (SKEIN-1521): **soft limits**. The accounting half
is `src/fleet/quota.rs`, and the image it is written for is skein's own VM (`image/`, SKEIN-1993).

**Decision.** skein does not restrict a box that is struggling while the fleet has disk. It
measures each box's use exactly, tells the box and asks (the disk asks in the Inbox, as today), and
refuses only when the fleet's own disk is nearly full. On a `/boxes` volume that keeps ext4 or XFS
project quotas, each box's directory is a project of its own, numbered by the directory's inode,
and its use is read from the project in one `statfs` instead of a walk of every file. Each project
gets a block hard limit of the volume less the fleet's floor, which no box reaches while another
box holds anything: a runaway guard, never a share. Where the volume keeps no projects, which
includes every sbx fleet a v0.2.0 install runs, the walk stays.

**Date.** Proposed 2026-12-15; settled 2026-12-21.

**Decided by.** The owner, answering a question of the VM's design: "Disk limits are soft. Do not restrict a box that is struggling while
disk is free. Warn and ask. Refuse only when the fleet's own disk is nearly full." That replaces
checkpoint decision 7's "hard limit: Yes" (2026-11), which this record first proposed, and
agrees with product-review E ("soft"). Decision 7's other half, that skein may delete dead items,
is untouched by it.

**Why soft, and why quotas.** The cost this record set out to remove was never the absence of a
wall. It was what skein builds to make up for not knowing who holds the disk: nine mechanisms, and a five-minute-old walk of 383,606 files feeding all of them. A wall would have bought exact
figures as a side effect. A project quota buys them directly, at the moment of writing, without
stopping anything. sbx's kernel could not: it has no quota code at all. The v0.3 VM runs a
Debian kernel with a separate data volume for `/boxes`, and Debian's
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

**Who may do what, measured on a loop-mounted ext4 and XFS on a Linux VM** (kernel
6.17, the commands in `tests/disk_quota.rs`):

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
  Per-box charging waits for Docker per repo, which the owner has deferred.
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
- 4 GiB is the heaviest writer measured on a fleet, a cargo build at about 1 GB a minute,
  for the three minutes between crossing the floor and the next command being held: the 30 s gate
  on `fleet_resources`, the 60 s resource tick that writes the hold, and the agent's next call;
  with one more build beside it.
- Half the volume at most, so a small test volume is not refused while empty.

On today's 120 GiB fleet that is 6 GiB. What "nearly full" is measured against is `df`'s
Available on the boxes' filesystem, which leaves out the blocks a filesystem keeps back.

The hard limit first proposed here, and what an sbx fleet's kernel allows, are in
`git show abea9c4ad:docs/decisions/a-box-has-a-disk-of-its-own.md`.

# No cp wrapper in boxes

**Decision.** Boxes get no `cp` wrapper on `PATH` that pre-reads a source on a virtiofs share.
Agents and tests in a box run the system `cp`. Where skein itself copies a file an agent has just
written on a share, it reads the bytes and does not use `cp`. That is the memory rescue in
`src/store/sandbox-bootstrap.sh`, a tar pipe since 450ab749. A copy that comes out all NUL is
checked with the probe below, and this record is reopened if the probe shows the mechanism again.

**Date.** 2026-12-15.

**Decided by.** Recommended by the zerocp lane under SKEIN-1875, on the coordinator's brief to
prefer no wrapper if the mechanism is gone. The owner may overturn it.

**Why.** Three findings, and the cost of a wrapper.

- **The incident.** On 2026-09-15 a `cp` of a just-written file on a box's virtiofs share gave a
  file of the right size with every byte NUL (coreutils 9.7). No `--sparse` or `--reflink` flag
  avoided it. In October an agent's own `cp` on the share lost 108 of 114 files this way, as
  SKEIN-1875 records.
- **The likely mechanism.** In September the share reported `st_blocks=0` for a just-written file,
  and `SEEK_DATA` found no data in it. cp 9.x asks for the file's data extents and copies the
  gaps as holes, so it copied the whole file as one hole. That explains why no flag helped:
  `--sparse=never` still skips the holes the extent query reports. It writes them as zeros.
- **Not reproduced since 2026-12-14.** The sharecp lane (450ab749, SKEIN-1528) ran 0 failures in
  400 runs and in full matrices of copy method, size (1 B to 10 MiB) and direction, before and after
  `sync`, on coreutils 9.7, kernel 7.0.14, virtiofs over the macOS host. A just-written file now
  reports real blocks. On 2026-12-15 the probe below found, for files of 1 B to 1 MiB, non-zero
  `st_blocks`, `SEEK_DATA` at offset 0, and intact copies by default, `--sparse=never` and
  `--reflink=never`.
- **The cost.** The wrapper would shadow a core tool in every box. It would add a read of every
  source on a share to each copy, and an agent would be running something other than the `cp` it
  knows. It is a guard against an accident, the one kind of structure
  [`less-structure-around-the-agent.md`](less-structure-around-the-agent.md) keeps. But it would
  guard against a mechanism the share no longer shows, so it is structure without a cause. It
  would also hide the bug if it came back, because every copy would then come out intact.

**Rules out.**

- A `cp` (or `install`, `rsync`) shim on a box's `PATH` while the probe reports no mechanism.
- skein's own code using `cp` for a file an agent may just have written on a share. Read the
  bytes instead, as the memory rescue does.

**Reopen when.** A copy on a share comes out all NUL again, or
`~/shared/skein-notes/probes/virtiofs-cp.sh` exits 1 (a non-empty just-written file with
`st_blocks=0` or no data at `SEEK_DATA`, or a copy that differs). The probe writes four files in a
temporary directory on the share it is given, copies each three ways and deletes everything. It
is not a load test. Run it once.

**Enforced at.** Nothing mechanical for agents' own `cp`. skein's own rescue is held by the test
in `src/kit.rs` that 450ab749 added, which puts a `cp` that does what the share did on `PATH` and
asserts the rescued note is byte for byte the box's.

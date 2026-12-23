# A box's environment: one model for everything a box is given

**Status: a proposal, 2026-10-26. Nothing here is built.** Written for the owner's question of the
same day: *what does this Rust dependency management generalize to?* The download caches were the
question that raised it. The answer below covers them, the toolchains, the agents' CLIs, approved
packages, the repo's shared files, placed credentials and the start-time decisions as instances of
one model. Section 6, the fleet depot, is the part that holds content many boxes need once,
read-only, filled and refreshed safely.

If the owner accepts it, the settled parts move into [`architecture.md`](../architecture.md) (the
model, as a row of §3 and a section beside §9) and into [`decisions/`](../decisions/README.md) (each
answered question in §11). This file then becomes a pointer, as `ARCHITECTURE.md` did.

How to read it: §1 to §4 are the general model, §5 lists every existing mechanism as an instance of
it, §6 is the depot in full, §7 to §9 are security, the delivery plan and the migration order, and §10 and §11
are what it does not do and what the owner has to decide. Every measurement has a date and a command
or a scratch experiment behind it. Each one that was not run on a real box says so.

---

## 1. The problem in terms of the primitives

A box gets things it did not make: a Rust toolchain, a browser for Playwright, crates, the agent
CLI, a git token, its repo's memory, a decision about whether it may message its peers. Each has
been built on its own, at a different time, against a different incident, and each one has
answered the same six questions again:

1. **What is wanted**, and who says so? The owner, a box, or the repo's own files?
2. **Who fills it**, and how is it checked?
3. **How does it appear in a box**: a bind, a link, an environment variable, a file, the shape of
   the namespace?
4. **When does a change reach a box**: on every use, or only at the box's next start?
5. **How does a box ask for more?**
6. **How is it reclaimed or withdrawn?**

Counted from the code, today's answers are:

| question | how many different answers there are today |
|---|---|
| projection | six: `--bind` read-write (`share_paths`), `--ro-bind` (the toolchain, the npm prefix), `--tmp-overlay` (`overlay_paths`), a file the box reads on every call (the git token), a link made in the box (`$HOME/shared`), and namespace shape (cover, peers, exposure) |
| asking for more | one queue (the package queue, `skein_request_package`) for two kinds (`apt`, `npm`). Everything else says "ask the person", in prose: the rustup shim, the `~/.local` comment, the box guide |
| a change reaching a box | five keys on the box's placement record, each with its own branch in `why_cover_is_stale` (`launcher`, `peers`, `scope`, `exposure`/`workshop`, `telemetry`) |
| reclaim | the per-box clean (SKEIN-1341, on branch `fix/caches`), the orphaned and stale build reports in `src/fleet/disk.rs`, and nothing at all for the toolchain, the npm prefix, `~/.local` or the approved packages |

In the primitives of [`architecture.md`](../architecture.md) §2, every one of these things is the
same composition:

- **a want**, which is State: *declared* when the owner says it, *requested* when a box or a repo's
  files say it;
- **content**, which is State: an *artifact* when an approving side wrote it and the box only reads
  it, *recorded* when the boxes themselves write it;
- **a fill**, which is an **Operation**: desired = the want is satisfied; check = the content is
  present and verified (`unknown` when the store cannot be read); recipe = the exact fetch; doer =
  skein, optional as always;
- **a projection**, which is part of the box's launch **Operation**, and whose staleness is a
  **level Signal** about the box;
- **a request**, which is requested State, decided by the approving side writing declared State or
  an artifact (§8.4);
- **a reach**: `file` for the store and `http` for wherever the content comes from.

Nothing in that list is a new primitive. The rest of this document is the claim that this holds
for every row in §5, with the places it does not hold stated in §4.

---

## 2. The model

### 2.1 A box's environment is a set of bindings

> **A binding is one thing a box is given. A box's environment is the set of its bindings,
> computed from State for that box, made real when the box starts, and recorded as it was made.**

Each binding answers seven questions. They are the six from §1, plus scope:

| field | values | primitive |
|---|---|---|
| **scope** | `fleet`, `repo`, `box` | the subject a signal about it is keyed by |
| **want** | declared by the owner · requested by a box · requested by the repo's files (derived, §3.2) · none | State: declared / requested |
| **content** | an artifact (privileged-written, read-only to the box) · recorded and shared (many writers) · recorded and private (the box alone) · none (a decision with no bytes) | State: artifact / recorded |
| **authority** | what can say whether the bytes are right: an upstream digest, a signature, an owner decision, or **nothing** | this decides whether a fill can be checked (§4) |
| **projection** | read-only bind · read-write bind · copy-on-write overlay (RAM) · link farm · environment variable · a file read on every use · namespace shape · an `http` endpoint | part of the launch Operation |
| **binding time** | `use` (read on every use, so a change reaches a running box) · `start` (fixed for the box's life) · `issuer` (fixed at start, but the issuer can withdraw it) | decides whether a change is "restart to apply" |
| **withdrawal** | garbage-collect · revoke · remove on repo removal · per-box clean · none | an Operation, often `destructive` |

The five-key branch in `why_cover_is_stale` is this table with one row hard-coded per key. The model
turns it into data: each binding declares its name, its binding time and the reason a person reads.
The launcher reports a digest per `start` binding, and the stale reasons are a diff of two maps. §8,
task A2 says what that buys.

### 2.2 Two families, not one

The coordinator's first statement of this model was "a stack of layers, each with an owner, a scope,
a writer and a binding time". That is right, and it is missing one column, **authority**, which
splits the layers into two families. They have different lifecycles:

| family | authority | lifecycle | examples |
|---|---|---|---|
| **artifact bindings** | exists: an upstream digest, a signature, or the owner's decision | want → decide → fill → verify → publish → project → refresh → withdraw | toolchains, caches, browsers, agent CLIs, approved packages, git tokens, skein's own plugin |
| **recorded bindings** | none. The bytes are whatever the writers last wrote | project → withdraw. There is nothing to fill and nothing to verify against | the repo's store, `$HOME/shared`, surfaced files, the box's home, tree and scratch |

A recorded binding shared between boxes cannot be made safe by checking it, because nothing can say
what the right bytes are. It can only be made safe by **what is allowed to execute from it**. That
is `docs/decisions/a-box-is-covered-not-enumerated.md` §9.2.1's rule ("No shared writable path may contain anything another box
executes"), and the model turns it into a property of the family: **nothing a box executes may
come from a recorded binding that another box can write.** The rule is broken today in at least two
places: §5 row 5, where it was believed to hold (§7.1 below), and §5 row 6, where it is a known and
standing caveat.

### 2.3 The lifecycle of an artifact binding

```
  want ──► decide ──► fill ──► verify ──► publish ──► project ──► (refresh) ──► withdraw
  │         │          │         │          │           │                        │
  │         │          │         │          │           │                        └ Operation; destructive
  │         │          │         │          │           │                          ones offered, never driven
  │         │          │         │          │           └ the box's launch Operation, or a use-time read;
  │         │          │         │          │             stale → level Signal "restart to apply"
  │         │          │         │          └ atomic rename into the store; an entry never changes again
  │         │          │         └ skein, over the staged bytes, after the filler has exited
  │         │          └ Operation; doer = skein, running the provider's recipe in a filler namespace
  │         └ the approving side writes declared State (owner, or an automatic decider, §6.5)
  └ declared (owner) or requested (a box, the repo's files)
```

Who writes what:

| thing | written by | read by | kind |
|---|---|---|---|
| an owner's want (a pin) | the cockpit, for the owner | skein | declared, on the volume |
| a box's request | that box, in `requests/<box>/` | skein | requested, never authoritative |
| a decision | the approving side: the owner through the cockpit, or skein's automatic decider | skein | declared, on the volume |
| staged bytes | the filler process, in its own namespace | skein, after the filler has exited | none yet: untrusted until verified |
| a published entry, and its record | skein | every box, read-only | artifact |
| a first-seen digest, for content with no upstream digest | skein, at the first fill | skein, at every later fill | artifact, on the volume, because it is a trust decision that must survive a rebuild |
| a box's projection, as made | the launcher, and the kit inside the box | skein | recorded, on the placement record |
| a box's private overflow | that box | that box | recorded, private |

---

## 3. The questions, answered once

### 3.1 Binding time is two questions, not one

"Does it bind live or at start" mixes two questions that need separate answers:

1. **Which version does a box get?** It is chosen at start, at each use, or by an issuer that can
   take it back.
2. **Can that version change underneath the box?** It is either immutable or mutated in place.

Today's fleet-wide artifacts are all chosen at start and mutated in place. The toolchain's bind is
fixed when the box starts, but the bootstrap installs the toolchain into that same directory. The
npm prefix is bound read-only at start, and `skein update-agents` rewrites it in place. The probe
scripts are refreshed by `install_launcher` at every start and heal. So "restart to apply" is true of
the launcher's own revision and untrue of the content: an update changes what running boxes execute,
half-way through, with no record of it.

**The depot makes every artifact immutable once published.** That is what makes binding at start
mean something: a box started against entry X keeps X until it restarts, and an update is a new entry
plus a "restart to update". The board already shows that row for the launcher (SKEIN-1326).

The rule for credentials is the reverse, and it is a security rule, not a preference:

> **A binding whose withdrawal is a security act must not depend on a restart.** Either it is read
> on every use (the git token, SKEIN-1240 and SKEIN-1332), or its issuer can revoke it (the
> tracking token, SKEIN-1333).

That is why `issuer` is a third binding time.

### 3.2 "Derive, do not assert" applies to wants, and a derived want is a request

Most of what a box needs is already written down in its repo: `rust-toolchain.toml`, `Cargo.lock`
(this repo's has 132 `checksum` lines for 134 packages; the two without one are the workspace's own),
`package-lock.json` (which pins `playwright-core`, whose `browsers.json` names each browser's
revision), `uv.lock`, `.python-version`, `.nvmrc` and `devcontainer.json`. Deriving wants from these
is CONTRIBUTING's first rule applied to the environment: the owner should not have to type a version
the repo already states.

**But a repo's files are written by boxes.** A box pushes branches, and the host's mirror fetches
them. So a want derived from a repo is a *requested* want with the repo as the requester. It is not
declared. That changes nothing about deriving, and everything about who decides. §6.5 shows the
decider that makes this safe: it is automatic exactly where the content's identity is fixed and
checkable upstream, and where filling it runs nothing.

Where to derive from:

- **the mirror's default branch** (`repos/<id>/mirror` on the volume), read by skein on the host
  side and never through a box: this is what the repo has published, and it is the base every box
  starts from;
- **a box's own checkout**, only as a request that box files, through the same queue as any other
  request.

### 3.3 Asking for more is one queue

Today one queue serves two kinds. In the model, the queue's `kind` is a provider name (§6.3), and the
rustup shim's "ask the person who runs the fleet" becomes the same request the sudo shim already
files. The rules of architecture §2.2 apply unchanged: the request is per box, under
`requests/<box>/`, the approving side acts on the bytes it rendered, and the approval is written
where only it can write.

### 3.4 Withdrawal is three different acts

| act | for | class |
|---|---|---|
| **reclaim**: bytes nothing references are removed | depot entries, private overflow | `destructive`. Offered, never driven automatically in the first version (§11, Q5) |
| **revoke**: a credential stops working | git tokens, tracking tokens, a login | idempotent and urgent. Driven at once |
| **remove with its owner**: content goes when the repo or box goes | the repo's store, a box's home | already in `docs/decisions/the-volume-is-the-only-thing-that-persists.md` §5's reclamation |

---

## 4. Where the model breaks, said plainly

A layer that does not fit means the model is wrong, so these are listed rather than smoothed over.

1. **Recorded bindings have no middle.** For the repo's store, `$HOME/shared` and surfaced files,
   want, decide, fill and verify are all empty. Each repo-shared row in §5 reads "n/a" in five of its
   columns. That is the reason for §2.2's split. Without the split, the model would have to pretend
   the store has an authority. With it, the model says the one thing that is true of that family,
   which is what may execute from it.

2. **The agent login flows upward, and its bytes are copied from a box.** The login is seeded down,
   and a refreshed copy flows back up. `merge_login` and `better_login` choose a winner by the expiry
   written inside the file (`docs/decisions/a-credential-never-wins-on-its-own-word.md` §9.3, and
   [`login-is-judged-by-its-last-refresh.md`](../decisions/login-is-judged-by-its-last-refresh.md)).
   In this model that is a **promotion with an automatic decider**, the same shape as promoting a
   cache entry (§6.5). It differs in one place: a cache entry is never copied from a box, because it
   can be fetched again from upstream, while a refreshed token cannot be fetched from anywhere else.
   So "never publish a box's bytes" has exactly one exception. It is the credential-poisoning path
   that §9.3 already names, and the model can name it but cannot remove it.

3. **The sandbox's Docker daemon is a fleet layer that any box writes as root.** An image pulled or
   tagged by one box is the image every other box runs under that name. Through
   `/run/docker.sock` a box also gets a root container with any bind mount, which is the threat
   model's standing caveat. The model classifies the daemon correctly: fleet scope, recorded,
   writable by every box, executed by every box. That classification breaks §2.2's rule, and the
   model cannot fix it, because skein does not own the daemon. §7 says what follows from it.

4. **Start-time decisions have no content.** Exposure, scope, peers, telemetry and the memory
   ceiling are declared values projected as the namespace's shape. Fill, verify and reclaim are
   empty for them, but they do not break the model: they are bindings with `content: none`, and they
   are where the binding table pays off most, since they are exactly the five keys
   `why_cover_is_stale` hard-codes.

5. **Approved system packages cannot be immutable entries.** `apt-get` installs into the sandbox's
   own root, runs maintainer scripts as root, and has no version that can be published beside the
   old one and switched to. The provider shape still fits (§6.3, the `apt` row), but its projection
   is "the sandbox's `/usr`, seen through `--dev-bind / /`", it binds at `use`, and its withdrawal is
   `apt-get remove`, which runs scripts again. It is the one provider that §3.1's immutability does
   not reach. The approval card already says that any approved package is root code at fleet scope
   (`docs/decisions/the-approving-side-keeps-the-bytes.md` §8.4).

6. **One correction to the framing: deriving does not make a want trusted** (§3.2).

**Against the five primitives.** The composition in §1 holds. Two things are extended, and neither
is a new primitive:

- **§2.3's `http` Source reaches "GitHub, and the warden".** Filling the depot reaches upstream
  registries and CDNs as well (crates.io, PyPI, the npm registry, Playwright's CDN, an OCI registry).
  That widens the Source's reach list, and §2.3 should say so when this lands. It does not add a
  Source.
- **A signal about a depot entry has a subject that §2.2's list does not name.** Its list is box,
  module, pull request, fleet and machine. §2.2 says the subject is deliberately open, and that "a
  subject a signal can have and the type cannot express is one that arrives as an unclassified
  call". So the honest step is to add **artifact** as a subject, keyed by provider and key, rather
  than key per-entry signals by `fleet` and collide them. This is the one amendment the design asks
  of architecture.md.

---

## 5. Every existing mechanism is an instance

What each one is today, and what it becomes. "Today" is read from `src/box-session.sh`,
`src/fleet/launcher.rs`, `src/substrate.rs`, `bootstrap.sh` and the threat model, as of `master` on
2026-10-26.

| # | binding | scope | want | content / authority | projection | time | ask | withdraw | becomes |
|---|---|---|---|---|---|---|---|---|---|
| 1 | Rust toolchain (SKEIN-1337) | fleet | implicit: `stable`, whatever the bootstrap installed | artifact; rustup checks each component's sha256 against the channel manifest | `--ro-bind` of the toolchain, its `bin` over `~/.cargo/bin`, a rustup shim, `RUSTUP_HOME` | start, but **mutable in place** | the shim says "ask the person" | none | the `rust-toolchain` provider: one immutable entry per toolchain, wants derived from `rust-toolchain.toml` |
| 2 | agent CLIs in the npm prefix (SKEIN-968) | fleet | the owner, by running `skein update-agents` | artifact; npm checks integrity | `--ro-bind` of `/usr/local/share/npm-global` | start, **mutable in place** | none | none | the `agent-cli` provider: versioned entries, the prefix projected from the current one, "restart to update" |
| 3 | `~/.local` (SKEIN-963) | fleet lower layer, box upper layer | **none**: whatever anyone installed in the sandbox | sandbox's copy is unverified, about 1.1 GB of `pip --user` libraries plus the CLIs (the `share_paths` comment) | `--tmp-overlay`, RAM upper layer | start; the upper layer is lost at restart | none | the upper layer at restart | the lower layer's contents become owner-pinned depot wants; the overlay stays as a box's scratch for its own installs |
| 4 | approved packages, `apt` and `npm -g` | fleet | requested by a box, decided by the owner | system root, and the scripts run as root | the sandbox's own `/usr`, seen through `--dev-bind / /` | use | the package queue | none (the manifest is replayed at every box start through `ensure_fleet`) | the `apt` and `npm-global` providers, on the same queue, with the queue's kind generalized |
| 5 | `~/.cargo`, `~/.rustup`, `~/.npm` in `share_paths` (SKEIN-1350) | fleet | none | **recorded, shared read-write, no authority** | `--bind` read-write, when the sandbox has the directory | use | none | none | retired (§9, step M1); the caches become the `cargo`, `npm` and other providers with private overflow |
| 6 | the sandbox Docker daemon's images | fleet | none | recorded, every box writes it, as root | `/run/docker.sock` | use | none | `docker rmi`, by anyone | named as a §4 break; an `oci` provider can fill digest-pinned images, but cannot make the daemon read-only (§6.7) |
| 7 | the repo's store: memory, skills, mailbox, `store/data` (SKEIN-1330) | repo | the repo being registered | recorded, shared within the repo | `--bind` of the store back through the cover | start (mount), use (content) | n/a | removed with the repo | unchanged: a recorded binding. SKEIN-1308 (following links a sibling plants) is this family's standing risk |
| 8 | `$HOME/shared` (SKEIN-1324) and surfaced files (`shared-paths.txt`, `shared-rw/`) | repo | the repo; the paths list | recorded, shared within the repo | a link to `store/shared-home`; a per-file bind | start / use | n/a | removed with the repo | unchanged: a recorded binding |
| 9 | skein's own plugin and probe scripts | fleet | skein's build | artifact, built from skein's own source | read-only under `.skein/plugin*/probe/` | use, **mutable in place** (refreshed at every start and heal) | n/a | n/a | could become versioned depot entries; the launcher revision is already its start-time record |
| 10 | box-private: home, tree, build output, scratch | box | n/a | recorded, private | bind of the box's own directories, checked and held (SKEIN-1254, SKEIN-1287) | start / use | n/a | the per-box clean (SKEIN-1341), [`build-output-stays-in-the-worktree.md`](../decisions/build-output-stays-in-the-worktree.md) | unchanged; it also holds every provider's private overflow (§6.6) |
| 11 | the git token | box | the owner's grant or scope | artifact, minted by the host | a file read on every call, through the credential helper and the `gh` shim | use | the git-write queue | revoke: the file is rewritten or removed | unchanged; it is the model's example of a `use` binding for a security reason |
| 12 | the tracking token (SKEIN-1333) | box | the box's tracking connection | artifact, minted by the issuer | placed at start | issuer | n/a | revoked at the issuer when the connection changes | unchanged; the example of `issuer` binding time |
| 13 | the agent login (SKEIN-1334, §9.3) | fleet ↔ box | the person's sign-in | artifact downward, a promotion upward (§4.2) | a file merged into the box's home | start, then refreshed both ways | n/a | the person signs out | unchanged; named as the one promotion that copies a box's bytes |
| 14 | `GH_TOKEN`, `SSH_AUTH_SOCK` and the allow-list (`inherited_env`, SKEIN-972, SKEIN-1332) | box | the launcher's text | declared | the environment | start | n/a | n/a | a binding with `content: none`; already one list, read by both the session and crossings |
| 15 | exposure, scope, peers, telemetry, launcher revision (SKEIN-1326, SKEIN-1331) | box / repo | declared in `repos.json` and the box's declared directory | none | namespace shape, environment | start | n/a | n/a | rows of the binding table; `why_cover_is_stale` becomes a diff of the recorded map against the computed one (task A2) |

Reading down the "want" column is the argument for the model in one line: **rows 3, 5 and 6 are
fleet-scope content that nobody asked for, nobody decided and nobody checks**, and two of them are
writable by every box. The binding table is what makes that visible.

---

## 6. The fleet depot

The depot is where artifact bindings of fleet scope keep their bytes: one copy, read-only to every
box, filled without running any box's code, checked where the ecosystem allows it, and reclaimed
only with the owner's agreement.

The name is **depot** on purpose. "Store" already means a repo's store (`store/data`), and two
things called the store would be the "one word for two axes" defect that `docs/decisions/five-nouns-replace-the-primitives.md` §2.3 records
for `source`.

### 6.1 What was measured before designing it

From SKEIN-1341 (its tracker comment has the commands), on this substrate:

- A persistent overlay upper layer fails. `bwrap --overlay` with an upper layer under the box tree
  answers EINVAL, because every writable filesystem here except tmpfs is overlayfs, and overlayfs
  refuses an overlayfs upper layer. Only `--tmp-overlay` works, and it lives in RAM.
- Pointing tools straight at a read-only cache fails in four different ways. cargo builds cached
  crates and fails hard on a new one. `playwright install` hangs on its lock. uv refuses to start.
  pip silently downloads again. pip and uv, given a read-only wheel directory as find-links, still
  went to PyPI.
- **What worked**: a read-only fleet copy, plus a private per-box directory holding one symlink per
  entry. That was tested for cargo's `registry/{cache,src}` and for Playwright's browser directories
  (with Playwright's browser garbage collection turned off). New downloads land privately and
  survive a restart.
- Sizes over 14 boxes: Playwright 5.3 GB, `~/.rustup` 3.9 GB, `~/.cargo/registry` 3.4 GB, and
  pip, uv and npm together about 1 GB. Boxes have 10 GB disk allowances, which are measured and not
  enforced (`src/fleet/resources.rs`).

Measured again for this design, on 2026-10-26, in `/var/tmp/skein-design-env`, with bubblewrap 0.11.1
and the fleet toolchain bound read-only into the namespace:

| experiment | result |
|---|---|
| a box writes through a farm link into a `--ro-bind` depot | `Read-only file system`; the depot is unchanged |
| a box writes to a **dangling** farm link whose target is gone from the depot | `Read-only file system`: the write follows the link into the read-only mount |
| `chmod` through a link | `Read-only file system` |
| a box hardlinks a depot file into its own home | `Invalid cross-device link`, even though both sit on one filesystem, because they are different mounts |
| a box replaces a farm link with a file of its own | allowed, and private to the box |
| `cargo build` (online) with `registry/cache` and `registry/src` farmed for `anyhow 1.0.103` | builds from the depot; a newly added `itoa` downloads into the private directory as a real directory, beside the links |
| `cargo build --offline` with the same farm | fails resolving: the sparse index cache is private and was empty. **The index has to be farmed too, or the box has to be online.** |
| the depot's `anyhow` source moved away, leaving the farm link dangling | cargo fails hard: `failed to create directory … File exists (os error 17)`. **It does not fall back to downloading.** |
| one line appended to the depot's extracted `anyhow` source | cargo compiles the changed source, with no checksum error. **cargo does not re-verify an extracted crate**; whatever is in `registry/src` is what gets built, including its build script |
| `stat -f -c %T` on `/`, `/boxes`, `/var/tmp`, `/tmp` | `overlayfs` on all four |
| sysctl `fs.protected_hardlinks`, `fs.protected_symlinks` | `0` and `0` |
| `playwright-core` 1.62.0 (this repo's `tests/ui`): a search of its bundle for digest checks on the browser download path | **none**. Its only `sha256` uses are certificate generation, WebAuthn, and a seven-character trace-directory name |

The shape of the cargo experiment, so it can be reproduced. The scratch directory is not kept.

```sh
S=/var/tmp/skein-design-env; REG=index.crates.io-1949cf8c6b5b557f
# depot: one .crate, extracted, with cargo's own .cargo-ok; farm: two links in a private CARGO_HOME
mkdir -p $S/store/registry/{cache,src}/$REG $S/farm/cargo-home/registry/{cache,src}/$REG
#   …copy anyhow-1.0.103.crate into store/registry/cache, tar -xzf it into store/registry/src,
#   write {"v":1} to its .cargo-ok, and ln -s each into farm/cargo-home/registry/{cache,src}/$REG
bwrap --dev-bind / / --ro-bind /boxes/.skein/toolchain /boxes/.skein/toolchain \
      --ro-bind $S/store $S/store -- \
  env CARGO_HOME=$S/farm/cargo-home RUSTUP_HOME=/boxes/.skein/toolchain/rustup \
      PATH=/boxes/.skein/toolchain/cargo/bin:/usr/bin:/bin cargo build
```

Four design rules follow directly from these results:

1. **Entries are immutable, and nothing a running box references is removed**, because a dangling
   link is a hard failure, not a cache miss.
2. **The depot's integrity is the only integrity there is for extracted content.** cargo trusts
   `registry/src`. So the depot extracts crates itself, records a digest of the tree it extracted,
   and scrubs against that digest (§6.8).
3. **Read-only must come from the mount, and from ownership as well once it can.** With
   `fs.protected_hardlinks` off, a writable path to a depot inode is the only thing that stands
   between a box and the depot, and the mount is what removes that path.
4. **Playwright's browsers have no upstream digest to check against**, so they are first-seen
   pinned (§6.4).

### 6.2 Layout

```
<fleet root>/.skein/depot/                  VM-local; reconstructible from the wants; read-only in every box
  VERSION                                   schema of everything below (architecture §2.1)
  entries/<provider>/<key>/<digest>/        one published entry; never modified after its rename in
    content/                                the bytes, laid out as the provider projects them
    entry.json                              provider, key, digest, bytes, source URL, filled_at,
                                            decided_by, verification method and result, filler revision
  staging/<fill-id>/                        the filler's only writable directory; never bound into a box
  leases/<provider>/<key>                   the fill Operation's lease (`docs/decisions/five-nouns-replace-the-primitives.md` §2.4)

<volume>/depot/                             declared and artifact state that must survive a fleet rebuild
  wants.json                                owner pins and decided requests (declared; one writer, locked)
  first-seen.json                           digests recorded at the first fill of content with no
                                            upstream digest (artifact; written by skein only)

<fleet root>/.skein/substrate/requests/<box>/   requested: the package queue's existing per-box drop-box,
                                                its kind generalized to a provider name. NOT under
                                                depot/: `docs/decisions/five-nouns-replace-the-primitives.md` §2.1 says a request is never in
                                                the same directory as the artifact it produces
```

Why each piece lives where it does:

- **Entries are VM-local, under the fleet root's `.skein`.** `docs/decisions/the-volume-is-the-only-thing-that-persists.md` §5's test is "if the fleet
  were destroyed right now, would losing this hurt?", and for cached bytes the answer is a
  re-download. The bytes are the same class as "caches and build output", which §5 keeps off the
  volume. Being under `.skein` puts them under a cover that already exists: `.skein` is read-only in
  every covered box. The toolchain's bind already shows the pattern for the workshop box and
  uncovered boxes: an explicit `--ro-bind` in *every* box (the SKEIN-1337 block in
  `src/box-session.sh`).
- **Wants and first-seen digests live on the volume.** They are the owner's decisions and the
  fleet's trust record, and a rebuilt fleet refills from them. Losing first-seen digests would quietly
  turn "matches what we saw first" into "trust whatever arrives now".
- **The key is the upstream's own immutable identity**: crate name, version and registry; a wheel's
  file name; an npm name and version; a browser and its revision and platform; an OCI digest. The
  **digest** is the bytes' identity. An entry is addressed by both, so two different byte strings
  claiming one key cannot overwrite each other. They sit side by side, and the conflict is a signal
  (§6.8).

### 6.3 Providers

A provider is a **declaration**, not machinery. Each content type plugs in by declaring the same
fields, and the depot's code (fill operation, publish, projection, accounting, GC) is written once,
against those fields:

| field | says |
|---|---|
| **key** | the upstream identity, and how to parse it |
| **derive** | which repo files name wants, and how they are read **as data**: TOML, JSON or text, never by running the ecosystem's tool against the repo |
| **trust class** | A, B, C or D, defined in §6.5. It decides which deciders may approve a want |
| **fetch** | the recipe: URLs from the key, or a pinned upstream tool run in the filler namespace. Always printable (`docs/decisions/five-nouns-replace-the-primitives.md` §2.4) |
| **runs code** | `none`, `upstream, unprivileged` or `upstream, as root`. Never `box` |
| **verify** | how the staged bytes are checked: an upstream digest, a signature, first-seen, or the owner's decision |
| **layout** | how the entry's `content/` is laid out, and what the publish step produces from the staged bytes, such as extracting a crate |
| **projection** | link farm, read-only bind, environment variable, or `http`, and its target paths in a box |
| **overflow** | where the tool's own new downloads go: a private directory in the box, counted against its allowance |
| **environment** | the variables the projection sets |
| **binding time** | `start` for toolchains and CLIs (the version a box runs); `use` for additive caches, whose farms can grow live (§6.6) |
| **withdraw** | what removing an entry means, and whether it is possible at all |

#### cargo (crates from crates.io)

```
provider: cargo
key:          <registry>/<name>@<version>         registry = crates.io unless the owner has approved another
derive:       Cargo.lock [[package]] entries with source = "registry+…": name, version, checksum
              (git sources become a separate key: <url>@<commit>)
trust class:  A   (upstream identity is immutable; Cargo.lock and the index both carry a sha256)
fetch:        GET the `dl` URL from the sparse index's config.json, filled with name and version — no code runs
runs code:    none
verify:       sha256(.crate) == Cargo.lock checksum == the sparse index's cksum
layout:       content/cache/<name>-<version>.crate
              content/src/<name>-<version>/      extracted by skein: regular files and directories
                                                 only, no path outside the entry, no link; .cargo-ok
                                                 written as cargo writes it ({"v":1})
              entry.json records a digest of the extracted tree, which is what the scrub checks
projection:   link farm in CARGO_HOME:
                ~/.cargo/registry/cache/<index-dir>/<name>-<version>.crate  -> depot …/content/cache/…
                ~/.cargo/registry/src/<index-dir>/<name>-<version>          -> depot …/content/src/…
              index-dir is cargo's own hashed directory name for the registry (measured:
              index.crates.io-1949cf8c6b5b557f for crates.io with this toolchain); the provider derives
              it from the toolchain's cargo rather than hard-coding it
overflow:     the same directories: new crates land beside the links as real files and directories (measured)
environment:  CARGO_HOME=$HOME/.cargo, the box's own (already so since SKEIN-1337)
binding time: use (the farm may grow while the box runs)
withdraw:     GC, only for an entry no farm links to (§6.8)
```

Git dependencies are their own key, `<url>@<commit>`. They are fetched with `git fetch` of that
commit, which runs no hooks in a bare fetch, and verified by the commit id itself. Git's object ids
are SHA-1, with collision detection, and that is weaker than a sha256. The owner should know this,
and §11 Q11 asks.

**What cargo cannot be given from the depot.** The sparse index cache (`registry/index`) stays
private. It is small (9.5 MB in this box), and the offline experiment shows a box needs it online
or farmed. Farming it is a later step, because index entries change as crates are published, and so
are not immutable.

#### Playwright browsers

```
provider: playwright
key:          <browser>@<revision>/<platform>         e.g. chromium@1234/linux-arm64
derive:       package-lock.json → the locked playwright-core version and its integrity (sha512);
              the browsers.json inside that tarball → names and revisions. Read as JSON, from the
              verified tarball, never by running npm in the repo
trust class:  B   (identity immutable; no upstream digest — measured above)
fetch:        in the filler namespace: download that exact playwright-core tarball from the npm
              registry, check it against the lock's integrity, unpack it (no npm, so no scripts),
              then run its own CLI's `install <browser>` with
              PLAYWRIGHT_BROWSERS_PATH=<staging>. This is upstream code at a pinned, integrity-checked
              version, run unprivileged with only staging writable. It is not box code: nothing from any
              box's tree or home is in that namespace
runs code:    upstream, unprivileged
verify:       first-seen: the tree digest of the staged browser directory is recorded in first-seen.json
              at the first fill; every later fill of the same key must produce the same digest, or it
              is refused and raised (§6.8)
layout:       content/<browser>-<revision>/   exactly the directory Playwright makes
projection:   link farm in the box's own browsers directory:
                ~/.cache/ms-playwright/<browser>-<revision> -> depot …/content/<browser>-<revision>
overflow:     the same directory: revisions not in the depot download there privately
environment:  PLAYWRIGHT_SKIP_BROWSER_GC=1 (otherwise Playwright's own collector removes the links it
              thinks unused, measured in SKEIN-1341); the browsers path left at its default
binding time: use
withdraw:     GC
```

Browsers need system libraries as well (`playwright install-deps`). That is an `apt` want, class C,
and it is decided by the owner. The `playwright` provider never installs system packages.

#### pip and uv (wheels from PyPI)

```
provider: pypi
key:          <wheel file name>                    name-version-pythontag-abitag-platform.whl
derive:       uv.lock (always carries hashes); requirements files only where every line has --hash
trust class:  A for wheels. sdists are refused: building one runs its code
fetch:        GET the wheel URL from PyPI's JSON or simple API — no code runs
verify:       sha256 == the lock's hash == the index's hash
layout:       content/<wheel file name>
projection:   NOT YET CHOSEN. Measured failures: a read-only cache stops uv from starting and makes pip
              download again; find-links does not stop either tool going to PyPI. Candidates, to be
              measured in task C6 before any is built:
                (a) a local simple index served over http, used only by clients that enforce hashes
                    (uv with uv.lock; pip with --require-hashes). §7.3 says why hashes are required;
                (b) a link farm into uv's archive directory, with uv's symlink link mode. This depends
                    on uv's internal, versioned cache layout and is the weaker candidate
overflow:     the tool's own cache, private (UV_CACHE_DIR, PIP_CACHE_DIR under the box's home)
binding time: use
withdraw:     GC
```

pip, uv and npm together are about 1 GB over 14 boxes, the smallest of the measured costs. So this
provider is last in the order (§9), and its projection is decided by measurement, not by this
document.

#### The others, to show that each is a provider and not new machinery

| provider | key | trust class | fetch / verify | projection | note |
|---|---|---|---|---|---|
| `rust-toolchain` | `<channel or version>/<host triple>` plus components | A: rustup checks each component against the channel manifest's sha256 | rustup in the filler namespace, with `RUSTUP_HOME` set to staging | read-only bind of a rustup home holding several toolchains; the shim; `RUSTUP_HOME` | binding time `start`; replaces the SKEIN-1337 bind (§9 M3). Whether rustup selects a toolchain from a read-only home by `rust-toolchain.toml` with no write is **unmeasured** (task C1) |
| `node` | `<version>/<platform>` | A: `SHASUMS256.txt`, signed by the release keys | download and check; no code | read-only bind plus a version-selecting shim (`.nvmrc`) | |
| `python` | `<version>/<platform>` (python-build-standalone) | A: published sha256 | download and check | read-only bind; uv's own discovery, or a shim (`.python-version`) | |
| `npm` | `<name>@<version>` | A: the lock's integrity (sha512) | GET the tarball; no code (`--ignore-scripts` is irrelevant, since nothing is installed) | candidate: a link farm into `~/.npm/_cacache/content-v2/sha512/…`, which is content-addressed. Unmeasured (task C7) | npm's index files stay private |
| `agent-cli` | `claude@<version>`, `codex@<version>` | owner-pinned. Class A if installing the package runs no lifecycle script, otherwise B, because a script that downloads a native binary has no digest to check. Which one it is gets measured in C8 | npm tarball with integrity; the filler installs it into staging | read-only bind of the current entry at the npm prefix | replaces in-place `skein update-agents` |
| `apt` | a package name | C: runs maintainer scripts as root | `apt-get` as root; Release signatures and hashes | the sandbox's `/usr` (§4.5) | today's approved packages |
| `npm-global` | `<name>@<version>` | C: lifecycle scripts as root | `npm install -g` as root | the global prefix | today's approved packages |
| `oci` | `<repository>@sha256:<digest>` | A when pinned by digest; a tag is refused | registry API, every blob checked against its digest | `docker load` into the sandbox daemon by skein, or a pull-through mirror (§6.7) | the daemon itself stays writable by every box (§4.3) |
| `model` (Hugging Face and similar) | `<repo>@<revision>/<file>` | A for files whose sha256 the hub publishes (large files); D when gated | download and check; gated repos need the person's own credential | link farm in the hub cache layout (`blobs/` and `snapshots/` are links already) | owner-pinned only |
| `corpus` | `<name>@<tree digest>` | owner decision | copied from a path the owner names | read-only bind | for fleet-wide reference material. Repo-scoped material stays in `$HOME/shared` |

A new type, for example a JetBrains index, a Go module proxy or a conda channel, is one more row:
a key, a trust class, a fetch, a verify, a layout and a projection. If a type needs anything outside
those fields, §4's rule applies: the provider shape is wrong and gets fixed. No side mechanism is
added.

**What should not be a provider:**

- **Skills and plugins that a repo writes.** They are recorded, and many boxes write them. Making
  them depot entries would give them an authority they do not have. Marketplace plugins are a
  possible later provider, keyed by name and git commit.
- **A repo's reference files.** That is `$HOME/shared`, which is repo-scoped by design. Putting them
  in the fleet depot would cross project boundaries, which `share_paths`' own comment refuses for
  `~/shared`.
- **Build output.** It is produced by running the box's code, so it can never be checked and never
  be shared ([`build-output-stays-in-the-worktree.md`](../decisions/build-output-stays-in-the-worktree.md)).
- **Credentials.** They are artifact bindings, but per box, bound at `use` or `issuer`, and
  withdrawn by revocation. One fleet copy of a credential is exactly the shape §9.6 warns against.

### 6.4 Fill, verify, publish

The fill is one Operation per `(provider, key)`:

| | |
|---|---|
| desired | an entry for the key exists, with a digest the provider accepts |
| check | `satisfied` when the entry exists and its `entry.json` verified. `unsatisfied` when it is absent. `unknown` when the depot cannot be read, and `unknown` drives nothing (architecture §2.5) |
| recipe | the provider's fetch, printed in full |
| doer | skein, running the recipe in a filler namespace |
| class | idempotent |
| lease | in `leases/`; a fill takes minutes for a browser, and the lease is what tells "owed" from "in flight" |
| precondition | free space after the fill stays above the fleet's floor, and the depot stays inside its budget (§6.8) |

**The filler namespace** is a bwrap namespace like a box's, built for one fill and removed after it:

- network shared, so it can reach upstream;
- `--unshare-pid` and `--die-with-parent`, unlike a box. A box keeps the PID namespace shared so
  skein can address it, but a filler must not leave a process behind that could touch staging after
  verification;
- the fleet root, the volume, `/run`, `.skein/private` and every box's directories covered, exactly
  as for an ordinary box, plus the depot itself;
- writable: `staging/<fill-id>/` and nothing else;
- no `/run/docker.sock`.

So upstream code that a fill runs (class B providers, and any class A provider whose fetch uses an
upstream tool) sees no box, no credential and no existing entry. It can only write the bytes it was
asked for.

**Class C providers are the exception, and they do not use the filler namespace.** `apt` and
`npm-global` install into the sandbox's own root, as root, which no unprivileged namespace can do.
They keep today's path: `sudo` in the sandbox, on the owner's decision, with the approval card's
warning. The depot gives them a queue, a record and a place on the disk view, and nothing else.

**Verify and publish** are done by skein, outside the namespace, after the filler has exited and its
PID namespace is gone:

1. Walk the staged tree without following links. Refuse anything that is not a regular file or a
   directory. The one exception is a provider that declares internal links (the model hub cache),
   and then a link is accepted only when it is relative and resolves inside the entry.
2. Compute the digest the provider declares, and compare it against the upstream digest, the lock
   and the first-seen record.
3. Set modes: files `0444`, directories `0555`.
4. `rename(2)` `staging/<fill-id>/` to `entries/<provider>/<key>/<digest>/`. The rename is atomic and
   stays on one filesystem, so a box sees the entry either whole or not at all.
5. Append the outcome to the fill's record. For an owner decision, also append to the warden's audit
   sink (`docs/decisions/the-volume-is-the-only-thing-that-persists.md` §5).

The filler cannot change what was verified, because it no longer exists. Boxes cannot change it,
because staging is under `.skein` and is never bound into a box. That closes the verify-to-publish
window.

### 6.5 Fill policies are one mechanism with different deciders

Every policy is a want plus a decider:

| policy | the want comes from | the decider | when |
|---|---|---|---|
| **owner-pinned** | the owner, in the cockpit | the owner; the decision is the pin itself | ahead of need |
| **on request** | a box, through `requests/<box>/` (`skein_request_package`, generalized) | by trust class, below | when a box asks |
| **derived** | the mirror's default branch: lockfiles, toolchain files | by trust class, below | when the mirror fetches a new default-branch head |
| **promotion** | a box has something privately that the depot lacks, which is a level signal read from the box's overflow by name only | by trust class, below | at the box's clean, or on a schedule |

The decider is chosen by the provider's **trust class**, and that one table is what replaces four
separate policies:

| class | meaning | who may decide | examples |
|---|---|---|---|
| **A** | the key is the upstream's immutable identity, an upstream digest exists, and the fill runs no code | the **automatic decider**, inside the depot's budget; the owner can turn it off per provider | crates, wheels, npm tarballs, node and python builds, OCI by digest, published model files |
| **B** | the identity is immutable, but there is no upstream digest | automatic only when the version comes from a class A source (Playwright's revision comes from a lockfile-pinned tarball). The first fill is recorded as first-seen and shown as such; a later mismatch blocks | Playwright browsers |
| **C** | the fill runs upstream code with privilege, or changes the sandbox's root | the **owner**, always, with the card's existing warning | `apt`, `npm-global` |
| **D** | the content needs the person's credential, or the owner's taste (licence, size) | the **owner**, always; the fill uses the person's own credential ([`one-identity.md`](../decisions/one-identity.md)) | gated models, private registries, corpora |

**Promotion never copies a box's bytes.** It reads the *names* in a box's overflow (a directory
listing, without following links, from outside the namespace), turns each name into a key, and
files that key as a request. The fill then fetches from upstream and verifies, exactly as for any
other want. A box that planted a poisoned `serde-1.0.200/` in its own cache poisons only itself. The
depot's `serde-1.0.200` comes from crates.io and is checked against crates.io's checksum. The one
exception to "never copy a box's bytes" is the login (§4.2), and it is not a depot provider.

**Why the automatic decider is safe for class A, and only for class A.** A box can make it fetch any
real crate, so the worst a box can do through it is (a) spend the depot's budget, which is bounded,
and (b) put a real, upstream-identical package where other boxes can see it. Neither changes what
another box runs. A box's cargo uses a farmed crate only when that box's own `Cargo.lock` names the
same name and version, and then it would have downloaded the same bytes anyway, because crates.io
never serves two different files for one name and version and the depot checked its bytes against
crates.io's checksum at fill. **cargo itself will not check them again** (§6.1), so this rests
entirely on the depot's check, which is why that check is not optional for any class A provider.
That argument needs all three properties of class A. Without an upstream digest it fails, which is class
B. If the fill runs code, it fails again, because the fill itself is the attack, which is class C.

Bounds on the automatic decider, the same shape as the asks queue's (threat model, the asks row):

- at most N outstanding requests per box, and a request over 2 KB is refused;
- automatic fills stop at the depot's budget, and above it every want waits for the owner;
- an approved registry list: a `Cargo.lock` naming a registry other than crates.io is class D
  until the owner approves that registry.

### 6.6 Projection into a box

**The options, against what was measured:**

| projection | works for | fails for |
|---|---|---|
| read-only bind of a whole directory | content a tool only reads: toolchains, agent CLIs, corpora | caches, because the tool must write beside its entries (measured: cargo, Playwright, uv, pip) |
| persistent copy-on-write overlay | — | not available: EINVAL on this substrate |
| `--tmp-overlay` (RAM upper layer) | small, temporary writes (`~/.local` today) | caches: new downloads are lost at restart, and RAM is unbounded (`--size` applies only to `--tmpfs`) |
| **link farm**: a private, writable directory with one link per depot entry | caches whose layout is one directory or file per key: cargo, Playwright, the model hub, npm content | tools with internal, hashed cache layouts (uv, pip) |
| environment variable | pointing a tool at the farm or the bind | nothing by itself |
| `http` index | ecosystems with an index protocol and client-side hash checking | clients that do not check hashes (§7.3), and every offline case |
| `docker load` into the daemon | images | anything else |

**Who builds the farm, and why it is built inside the box.** The farm lives in the box's home, and
the box owns its home. Every write the launcher makes into a path the box controls has needed the
SKEIN-1254, SKEIN-1255 and SKEIN-1287 machinery: refuse a link, write to a temporary name and
rename over it, and hold descriptors. A farm has thousands of entries.

So the farm is not built by the launcher. **It is built by the kit, inside the box's namespace, as
the box.** In there, a link the box planted can only redirect the farm-builder into what the box
could already write, which is its own files. The depot is read-only in the namespace, and every
other box's files are under the cover. The worst outcome of a planted link is that the box breaks
its own cache. That is safe by construction rather than by care, and it means skein never writes
into a box's cache directories from outside.

The kit's farm-builder, for each provider the box's environment includes:

1. It reads the depot's published entries from the read-only bind. It never writes there.
2. For each entry the box's environment selects, it creates the link, if the name is free or already
   a link to a depot entry. A real file or directory at that name is the box's own download and is
   left alone.
3. It removes a link whose target no longer exists. A dangling link is a hard failure for cargo
   (measured), so a farm never keeps one.
4. It writes, into the box's own state, the list of entries it linked. This list is *requested*
   state, advisory only (§6.8 says why GC does not trust it).

It runs at start. Because the depot is a bind of a directory, entries published later are visible
inside a running box, and the box can run the same builder again to pick them up. A tool may be
writing the same directory at that moment. The cargo farm-builder therefore holds cargo's own lock,
`$CARGO_HOME/.package-cache`, while it works, and other providers name their tool's lock, or refuse
to refresh a running box. For additive
caches, that is what binding time `use` means. Toolchains and CLIs are not farms. Their entry is
chosen at start and changes with "restart to update".

**What the start still does.** `skein box-start` makes the depot bind, read-only in every box including
the workshop box, as the toolchain is today. The launcher sets the providers' variables. It reports the binding
digests (task A2). It writes nothing under a box's cache directories.

### 6.7 Container images: what the provider can and cannot do

The `oci` provider fills images by digest and verifies every blob. Two projections:

- **skein runs `docker load`** from the entry into the sandbox's daemon, as the fill's last step. A
  box then runs `image@sha256:…` and gets exactly the published bytes.
- **a pull-through mirror** over `http`. Rejected for the first version: it is a port in the shared
  network namespace, so a box can bind it first (architecture §3's port-squatting point). That is
  harmless for a pull by digest and poisonous for a pull by tag.

What no provider can do is make the daemon read-only. Any box can `docker tag` over a name, and any
box gets a root container. **Image pinning by digest is the only defence the depot adds**, and the
threat model's Docker row stays exactly as true as it is today.

### 6.8 Storage, quotas, GC and accounting

**Budget.** The depot has one declared budget, as a share of the sandbox disk (Q4 asks what it
should be). A fill whose result would exceed the budget, or leave the disk below its free-space
floor, is not started. `docs/decisions/the-volume-is-the-only-thing-that-persists.md` §5 requires a free-space precondition on every operation that
writes. Above the budget, automatic fills stop and wants wait for the owner, with the reason shown.

**References come from reading, not from what a box reports.** An entry is referenced when some
box's farm links to it. skein finds that by walking each box's farm directories from outside with
`readlink` and `lstat`, never following a link, which is the same rule the per-box clean keeps.
The walk is a level signal whose subject is the entry (§4), and it has a cadence and a budget
(`docs/decisions/a-signal-says-where-it-came-from.md` §2.2). A box can make its farm enormous, so the walk is bounded per box, and a box
whose farm exceeds the bound is reported, and its references are read as "unknown". By §2.4 an
unknown blocks GC of anything that box might link. The list the box writes (§6.6 step 4) is used only to report a difference. A
box that lies in it can make the depot keep something, which is bounded by the budget. It cannot
make the depot delete something another box links to.

**What GC may remove** is an entry that satisfies all four of:

1. no box links to it, **running or stopped**. A stopped box restarts with its farm as it left it,
   and the kit's dangling-link pass would recover, but "never delete what a person might need"
   counts stopped boxes;
2. it is not pinned by the owner, and not wanted by any current derived want;
3. it is not the current entry of a `start`-bound provider (a toolchain or CLI version a box is
   running);
4. it has been unreferenced for longer than the retention period.

GC is an Operation of class `destructive`, so it is never driven automatically (§11, Q5). It is
**offered**, as the per-box clean is: a list of every entry and its size, then exactly those
entries, checked again against the four rules at the moment of removal.

**Scrub.** On a cadence, skein recomputes each entry's digest and compares it with `entry.json`. A
mismatch makes the entry quarantined and unreferenceable (it is renamed out of `entries/`, so new
farms do not link it), raises a red signal, and refills the entry from upstream. That fails closed:
a running box whose farm linked the entry gets cargo's hard failure on the dangling link rather
than a build from tampered source, and the farm-builder's next run removes the link. Nothing a box can
do should cause a mismatch. A mismatch means the read-only mount was bypassed, through the Docker
socket or the workshop box. So the scrub is detection for the one path §7.2 says the depot cannot
close.

**Accounting, in the disk view, beside the per-box clean:**

| where | shows |
|---|---|
| fleet disk view | a **depot** row: total size, size per provider, entry count, size unreferenced for longer than the retention period with "Clean…" (the GC offer), the budget, and whether automatic fills are paused |
| a box's settings, the caches line (SKEIN-1341) | split in two: "from the depot: X GB, shared, not counted against this box", and "private downloads: Y GB, counted, can be cleaned". The clean already never follows links, so it frees only the private part, and it can add "N of these are in the depot now, and the next start links them instead" |
| a box's allowance | private overflow counts toward it; depot entries do not. Shared bytes are counted once, fleet-wide, and are never charged to whichever box happened to ask first |
| the doctor | fills owed, fills failing, scrub mismatches, first-seen entries, the budget |

---

## 7. Security

### 7.1 A finding first: the `share_paths` caches are executed

`docs/decisions/a-box-is-covered-not-enumerated.md` §9.2.1 keeps `~/.cargo`, `~/.rustup` and `~/.npm` read-write and shared, on the grounds
that "No entry of `box_path` points into them, so they are not a path another box executes from".
The threat model's row repeats this.

**The premise is false for cargo.** The 2026-10-26 experiment above shows that cargo compiles
whatever is in `registry/src` without checking it against any checksum, and compiling runs that
crate's build script and proc macros. A shared, writable `~/.cargo/registry/src` is a path every
other box executes from at its next build, without being on `PATH`. A shared `~/.rustup` holds
toolchains, which are executed by definition, for any box that still uses it rather than the fleet
toolchain. Whether a shared `~/.npm` is the same is **unmeasured**: npm's cache is content-addressed
by integrity, which may mean npm checks what it reads from it.

**Measured by the coordinator on 2026-10-26, which corrects the paragraph above.** The launcher
binds the sandbox's directory only when it exists (`[ -e "$HOME/$rel" ]` in the `share_paths` loop).
The mountinfo of a box started by this launcher shows `~/.npm` bound read-write and **no** `~/.cargo`
or `~/.rustup` bind. So the sandbox has no `~/.cargo` today, and the cargo path above is latent: it
becomes live the first time anything creates `~/.cargo` in the sandbox itself. **The npm path is
live now, and it does not depend on the cache's integrity checks.** The shared `~/.npm` holds
`_npx/`, where `npx` installs packages and then runs them from on later calls. A box can edit them,
and the next box running the same `npx` command executes that code. That is the SKEIN-963 defect
again, for `npx` instead of `~/.local/bin`. SKEIN-1350 is raised to urgent with this evidence. F1's
remaining job is to repeat the reading from inside an ordinary covered box, since the coordinator's
box is not one.

### 7.2 Threat model deltas

Rows the threat model would gain or change when the depot lands:

| a box… | reach | backed by (to be written) |
|---|---|---|
| the fleet depot, every entry | **read-only**, in every box including the workshop box | a bwrap test: write, `chmod`, rename and hardlink all refused; the workshop box as the control for the bind, not for the cover |
| the depot's staging, leases, wants and first-seen digests | **no**: staging and leases are not bound into a box; wants and first-seen digests are on the volume, under the cover | a bwrap test |
| its own farm | read-write. It can replace a link with its own file, which affects only itself | a bwrap test that a link replaced in one box changes nothing in another |
| another box's farm | **no** (the existing cover) | the existing test |
| filing a want | writes its own `requests/<box>/`, no other box's (the existing drop-box) | the existing test, extended to the depot queue |
| `~/.cargo`, `~/.rustup`, `~/.npm` shared read-write | **row removed** | `share_paths` gone, with a test that a file one box writes into its `~/.cargo` is not visible in another |

The Docker row does not change, and its sentence ("Every 'no' above holds only for a box that does
not use it") now covers the depot too. A box using the Docker socket can write the depot. That is
why §6.8 has a scrub, and why the depot's entries should be owned by skein's own uid as soon as
`docs/decisions/skein-and-its-boxes-share-one-uid.md` R1's uid split exists. With `fs.protected_hardlinks` at 0, ownership by another uid
is what would make the depot safe even through a path the mount misses. Until then, the mount is
the boundary and the scrub is the alarm.

### 7.3 Poisoning, by route

| route | closed by |
|---|---|
| a box writes the depot | the read-only bind (measured); staging is never bound into a box; the scrub as detection for Docker and the workshop box |
| a box swaps bytes between verify and publish | the filler has exited and its PID namespace is gone; staging is unreachable from a box; verify and rename are done by skein |
| a box promotes poisoned bytes | promotion copies names, never bytes; the fill refetches from upstream |
| a box requests a malicious but real upstream package | class A: other boxes use it only if their own lock names the same checksum. Spending the budget is bounded |
| a lockfile names a hostile registry | registries other than the default are class D, owner-approved |
| a repo's derived want for a browser revision | the revision comes from a lockfile-pinned, integrity-checked `playwright-core`; the bytes are first-seen pinned |
| upstream serves different bytes for an immutable key | the digest check (class A) or first-seen (class B) refuses, quarantines and raises it |
| a squatter on an `http` index port | an `http` projection is used only by clients that enforce hashes from a lockfile (uv with `uv.lock`, pip with `--require-hashes`). With hashes, a squatter can only make an install fail. Without them it could choose the bytes, so no such projection is offered |
| planted links in a box's home misdirect skein | skein never writes into a box's cache directories (the farm is built inside the namespace); the reference walk and the clean never follow a link |
| the filler's upstream code (class B, C) reaches skein or a box | the filler namespace covers everything a box's cover does, plus the depot; it has no Docker socket, its own PID namespace, and staging as its only writable path |

### 7.4 TOCTOU, by window

1. **render → click**, on requests: architecture §2.2's rule, unchanged. The decision acts on the
   bytes it rendered and never re-reads by id.
2. **click → fill**: the fill reads the *decision*, written by the approving side, and never the
   request.
3. **fill → verify → publish**: closed in §6.4.
4. **publish → project**: entries are immutable, and an entry a farm links to is never removed.
5. **project → use**: inside the box, between the farm-builder and the tool, there is nothing
   another box can reach.
6. **GC check → GC remove**: the four rules are checked again at the moment of removal, against a
   fresh reference walk, and a box that links an entry in between keeps it. The rename out of
   `entries/` comes first, and the deletion afterwards, so the race costs a dangling link in the
   newcomer's farm, which the next run of the builder removes. **This window is narrower than the
   others, but it is not closed.** §11 lists it as a weakest point.

### 7.5 Provenance

Each entry carries, in `entry.json`: the provider, key and digest; the URL the bytes came from; the
verification method (upstream digest, lock hash, first-seen, owner) and its result; which decider
approved it and from which want (owner pin, request id with box, derived from repo and commit,
promotion); when it was filled; and skein's revision. The cockpit shows it per entry. Owner decisions
go to the warden's audit sink, as every approval does (`docs/decisions/the-volume-is-the-only-thing-that-persists.md` §5).

---

## 8. Delivery plan

Six modules, each a tracker module. The tasks are written to be filed as they stand, and they are
not filed here. Every done-criterion names a test and the change that would make it fail, as
CONTRIBUTING's rule 3 requires.

### Module A — the environment model

**A1. The binding table.** Write each binding of §5 as data: name, scope, family, binding time,
the reason a person reads.
- *A1.1* The table, as one declaration the launcher's reporting and the stale diff both read.
  Done when a test fails for a binding the launcher reports that is not in the table, and for one in
  the table the launcher never reports.
- *A1.2* Architecture §2 gains a row: "a box's environment = bindings; its staleness = a diff".
  Done when `tools/prose-check.py` and `tools/line-cite-check.py` are green.

**A2. One stale diff.** The launcher reports a digest per `start` binding. The placement record
keeps the map. `why_cover_is_stale` becomes a diff of two maps.
- *A2.1* The launcher prints the map beside `SKEIN_LAUNCHER`, and the placement record stores it.
  Done when a fleet test starts a real box and reads every key back.
- *A2.2* Port the five existing keys to the map with no change in what the board says. Done when the
  existing stale-reasons tests pass unchanged, and a sabotage that drops one key's digest fails the
  matching test.
- *A2.3* A record with no map reads as "older", as the launcher revision does today. Done when a test
  of a pre-map record says "restart to apply" and never "current".

**A3. Derived wants.** Read the mirror's default branch, host-side, as data.
- *A3.1* A parser per file kind (`Cargo.lock`, `package-lock.json` plus `browsers.json`,
  `rust-toolchain.toml`, `uv.lock`, `.nvmrc`, `.python-version`), with no subprocess. Done when a
  fixture repo yields exactly the expected keys, a lockfile with a non-default registry yields a
  class D want, and an oversized or malformed lockfile is refused with its name and nothing derived
  from it. These files are pushed by boxes, so skein is parsing hostile input on the host side.
- *A3.2* Re-derive when the mirror's default-branch head moves. Done when a test moves the head and
  sees the want set change once.

### Module B — the depot core

**B1. Layout and schema.** `VERSION`, `entries/`, `staging/`, `leases/`, and `wants.json` and
`first-seen.json` on the volume.
- Done when skein refuses a depot `VERSION` newer than it knows, with a printed recipe (architecture
  §2.1), tested with a fixture.

**B2. The filler namespace.**
- *B2.1* A namespace with the box cover, plus the depot covered, PID unshared, staging writable, and
  no Docker socket. Done when a bwrap test from inside the filler fails to read `.skein/private`, a
  box's home, the depot and `/run/docker.sock`, and fails to write outside staging.
- *B2.2* No process outlives the filler. Done when a test that backgrounds a sleeper from inside the
  filler finds no such process after it returns (counted before and after, per CONTRIBUTING's
  "an absence that was never a presence proves nothing").

**B3. Verify and publish.**
- *B3.1* The staged walk refuses links (except a provider's declared internal relative links), device
  files, FIFOs and paths escaping the entry. Done when a test plants one of each and each is refused
  by name.
- *B3.2* Modes, then an atomic rename, then the record. Done when a test kills the publish between
  any two steps and finds either no entry or a whole one.

**B4. The fill Operation.** Tri-state check, lease, single flight, free-space and budget
preconditions.
- Done when two concurrent wants for one key produce one fill (counted), an unreadable depot gives
  `unknown` and drives nothing, and a fill that would exceed the budget is not started and says why.

**B5. The depot bind in every box.** Read-only, the workshop box included.
- Done when the §7.2 bwrap tests pass, and a sabotage that binds the depot read-write fails each one.

**B6. Scrub.**
- Done when a test changes one byte of a published entry and the next scrub quarantines it, raises
  the signal and owes a refill.

### Module C — providers

Each provider task is done when, with a fixture upstream (no network in the test, per
[`tests-never-reach-a-live-fleet.md`](../decisions/tests-never-reach-a-live-fleet.md)), the provider's
declared fetch, verify, layout and projection produce a box in which the real tool uses the entry,
and a new key overflows privately. One live measurement per provider, from inside an ordinary box,
is recorded in its commit.

- **C1 `rust-toolchain`.** First, *measure*: rustup selecting a non-default toolchain by
  `rust-toolchain.toml` from a read-only `RUSTUP_HOME` holding two toolchains. Then adopt the
  bootstrap's toolchain as the first entry (§9 M3). Done when a box with a `rust-toolchain.toml`
  naming an entry builds with no write to `RUSTUP_HOME`, and one naming an absent toolchain gets the
  shim's message plus a filed want.
- **C2 `playwright`.** Derive from `package-lock.json`; fill by the pinned CLI in the filler; record
  first-seen. Done when a fixture refill with different bytes is refused and raised, and Playwright
  in a box launches the linked browser with its own GC turned off.
- **C3 `cargo`.** Fill from `Cargo.lock` and extract in skein. Done when the experiment of §6.1 is a
  test: a farmed crate builds, a new crate overflows, a tampered entry is caught by the scrub, and a
  dangling link is removed by the farm-builder before cargo sees it.
- **C4 `node`, C5 `python`.** Done as C1, with `SHASUMS256.txt` and the published sha256.
- **C6 `pypi`.** First, *measure* candidates (a) and (b) of §6.3. Choose by the measurement, and
  write it down. Done when the chosen projection installs from the depot with hashes enforced, and a
  squatting fixture without the right bytes makes the install fail rather than succeed.
- **C7 `npm`.** First, *measure* a link farm into `_cacache/content-v2`. Done as C6.
- **C8 `agent-cli`.** Versioned entries; the npm prefix bound from the current one. Done when an
  update publishes a new entry, running boxes keep the old one, and the board says "restart to
  update".
- **C9 `apt` and `npm-global`.** Re-express the existing substrate path as two class C providers on
  the depot queue. Done when every existing `tests/substrate_request.rs` test passes unchanged.
- **C10 `oci`, C11 `model`, C12 `corpus`.** Later. Each is done when it is a provider declaration and
  nothing outside it.

### Module D — wants and deciders

- **D1. The queue's kind becomes a provider name.** The `skein_request_package` tool and the shims
  file depot requests, and the rustup shim files one too. Done when a box's request for a class A
  key is filled with no owner action, and one for a class C key waits on the card.
- **D2. The automatic decider**, per §6.5, with its bounds. Done when tests show, one each: an
  over-budget want waits, a request over the per-box cap is refused, a non-default registry is not
  decided automatically, and turning a provider's automatic decider off makes its wants wait.
- **D3. Owner pins.** The cockpit writes `wants.json` under its lock. Done when two concurrent pins
  both survive (architecture §2.1's declared-state lock).
- **D4. Promotion.** Names from a box's overflow become requests. Done when a box's planted,
  tampered crate directory is promoted as a *name*, and the published entry's digest is upstream's.
- **D5. Audit.** Owner decisions go to the warden's sink. Done when a decision appears in the sink in
  a test with a fake warden.

### Module E — accounting and reclaim

- **E1. Reference walk.** Read farms with `readlink` and never follow a link. Done when a link in a
  box's farm pointing at another box's directory is reported as foreign and never followed (a test
  plants it).
- **E2. Disk view.** The depot row, the per-box split, the doctor lines. Done when browser tests show
  each figure, and a box's allowance excludes depot bytes.
- **E3. The GC offer.** The four rules, a confirmation that names every entry, and a recheck at
  removal. Done when a test that links an entry between listing and confirming finds it kept.

### Module F — hardening and migration

- **F1. Measure which boxes have the shared caches** (§7.1), from inside an ordinary box. Done when
  the result is recorded on SKEIN-1350, as counts and not names.
- **F2. Retire `share_paths`** (SKEIN-1350). Done when a bwrap test shows that a file one box writes
  in `~/.cargo/registry/src` is absent in another, and sabotaging the change by restoring the entry
  fails that test.
- **F3. Correct `docs/decisions/a-box-is-covered-not-enumerated.md` §9.2.1 and the threat model's caches row** with the §7.1 finding. Done
  in the commit that does F2.
- **F4. The `~/.local` lower layer becomes declared** (§5 row 3): its contents listed, each one
  either pinned as a depot want or dropped by the owner. Done when the list is on the tracker item
  and agreed.

---

## 9. Migration order

Each step works on its own, and none needs the next to be safe.

| step | what | why here |
|---|---|---|
| **M0** | measure: F1, plus the rustup measurement of C1 | two premises of the plan are unmeasured, and each changes a later step |
| **M1** | retire `share_paths` (F2, F3) | a security hole that needs nothing else. Its cost is re-downloads into private caches, and M0 says how large that cost is on the live fleet. If almost every box is already private, the cost is close to zero |
| **M2** | depot core (B1 to B6) and the environment model (A1, A2), with no providers yet, plus the accounting row (E2) | the frame, behaviour-preserving: the five stale keys move to the map with no visible change |
| **M3** | `rust-toolchain` adopts SKEIN-1337's toolchain as the first entry. The bind's paths stay where they are through a compatibility path, so a running box sees no change | proves the core on the one provider that already works, and retires the bespoke bind into the generic one |
| **M4** | `playwright` (C2), with E1 and E3 | the largest measured cost (5.3 GB), so GC is needed now |
| **M5** | `cargo` (C3), derived wants (A3), the automatic decider (D2) | the second largest cost (3.4 GB), and the first class A provider |
| **M6** | the queue generalized (D1), `apt` and `npm-global` as providers (C9), pins (D3), promotion (D4), audit (D5) | asking for more becomes one path |
| **M7** | `agent-cli` (C8) | ends in-place updates of what boxes execute |
| **M8** | `node`, `python` (C4, C5) | next toolchains |
| **M9** | `pypi`, `npm` (C6, C7), each after its measurement | smallest cost, least certain projection |
| **M10** | `~/.local` lower layer declared (F4) | needs M6's pins to have somewhere to go |
| later | `oci`, `model`, `corpus` | each one is a provider, and nothing is built for them before then |

**What happens to SKEIN-1337's bind.** At M3, the toolchain directory under `.skein/toolchain` stays
as **skein's own build toolchain**, which `bootstrap.sh` installs before skein exists, so the depot
cannot provide it (`fleet::skein_toolchain_path` points skein's build there). The box-facing
toolchain becomes a depot entry. At first that entry is adopted from the same bytes, verified against
rustup's component hashes. The launcher's toolchain block becomes the `rust-toolchain` provider's
projection. The rustup shim stays, and its message gains "a request has been filed".

---

## 10. What this deliberately does not do

- **It does not make boxes a security boundary from each other's control.** `docs/decisions/a-box-is-covered-not-enumerated.md` §9.2's
  sentence stands: boxes are separated by files, not by control. The depot hardens durability and
  blast radius, which is what R4 says of itself.
- **It does not close the Docker socket.** It detects the depot being changed through it (the scrub).
- **It never builds anything for the fleet.** No sdist, no `cargo build`, no `npm install` that runs
  scripts, no box's code. Build output stays in the worktree.
- **It does not mirror registries.** It holds what was wanted, not everything upstream has.
- **It does not share a box's writes.** Overflow stays private, and promotion re-fetches.
- **It does not GC automatically**, in the first version.
- **It adds no egress policy.** The threat model's open-egress decision is unchanged, and a box
  still downloads whatever it likes into its own overflow.
- **It does not share credentials fleet-wide**, and it does not change the login's upward flow.

---

## 11. Open decisions for the owner

Each one is a specific question, with a recommended answer.

1. **Does the depot survive a fleet rebuild?** *Recommended: no.* The bytes are VM-local and are
   refilled from `wants.json` and `first-seen.json`, which are on the volume. That keeps them off
   the host-mounted volume and out of `docs/decisions/the-volume-is-the-only-thing-that-persists.md` §5's "if the fleet were destroyed right now,
   would losing this hurt?" test.
2. **Does the automatic decider fill class A wants with no owner action, by default?** *Recommended:
   yes, within the budget, with every automatic fill listed in the cockpit, and a switch per provider
   to turn it off.*
3. **Derive wants from which branch?** *Recommended: the mirror's default branch, automatically.* A
   box's own branch only through a request that box files.
4. **What is the depot's budget?** *Recommended: 20% of the sandbox disk.* On this 118 GB disk that is
   about 24 GB (the disk size is `df -h /` in the fleet sandbox on 2026-10-26). The measured per-box
   copies come to roughly 14 GB, and deduplicated they are smaller, so 24 GB leaves room for several
   versions of each browser and toolchain. Above it, automatic fills stop.
5. **Should GC ever run without a person?** *Recommended: not in the first version.* Offer it, as
   the per-box clean does. Revisit automatic GC of class A entries unreferenced for 30 days once the
   reference walk has been in use for a while.
6. **Playwright browsers have no upstream digest. Does the first fill publish on its own?**
   *Recommended: yes, marked "first seen" in the cockpit. A later mismatch blocks and raises.* The
   alternative, an owner look at every revision, adds a prompt where a person has nothing to check.
7. **Retire `share_paths` before the depot exists, accepting re-downloads into private caches?**
   *Recommended: yes, right after F1's measurement*, unless F1 shows that most boxes are on the
   shared copy and the disk cannot take private ones. If so, retire `.cargo` first, because it is
   the one that is executed (§7.1).
8. **Does skein's own build toolchain stay separate from the box-facing one?** *Recommended: yes.*
   The bootstrap's toolchain exists before skein does, and the box-facing one is a depot entry,
   first adopted from the same bytes.
9. **Do agent-CLI updates become versioned entries with "restart to update", instead of in-place?**
   *Recommended: yes.* In-place means a running agent's binary changes mid-session, with no record.
10. **Are container images in scope?** *Recommended: a digest-pinned `oci` provider later, and
    nothing that pretends the daemon is read-only.* Per-box daemons are out of scope.
11. **Is a git commit id enough to verify a git dependency?** *Recommended: yes, for now, stated in
    the provider.* It is SHA-1 with collision detection, and the alternative is to refuse git
    dependencies in the depot, which leaves them private.
12. **May content that needs the person's credential (gated models, private registries) be in the
    depot?** *Recommended: owner-pinned only, filled with the person's own credential, never by the
    automatic decider*, which keeps [`one-identity.md`](../decisions/one-identity.md).
13. **Should the `~/.local` lower layer stay writable from the sandbox at all, once its contents are
    declared?** *Recommended: no.* After F4, installs every box should have become pins, and the
    sandbox's `~/.local` is refilled from them.
14. **Is "artifact" added to `docs/decisions/a-signal-says-where-it-came-from.md` §2.2's subject list (§4)?** *Recommended: yes*, as a use of
    the list's stated openness, recorded in the same commit as the first signal about an entry.

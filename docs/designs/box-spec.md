# A box is built from a spec in Rust (SKEIN-1518)

Checkpoint 6.3: a `BoxSpec` (mounts, environment, limits, versions, reach) is built in Rust and
rendered to the sandbox command, removing the launcher's bash, the printed-line protocol and its
parsers. This is the slice plan. Walls stay within decision 1: nothing here widens what a box
reaches, and each slice is proved by the walls' own tests in `tests/isolation_bwrap/`, run against
real bwrap.

## The launcher, part by part

`src/box-session.sh` as it stands after slice 1 (4,789 lines). Line ranges are approximate and
drift with every edit; the landmark in the third column is what to search for.

| # | Lines | Landmark | What it decides | Inputs |
|---|---|---|---|---|
| A | 55–180 | `export PATH=`, `box_path=` | the launcher's own PATH and the box's | fixed paths, `$HOME` |
| B | 180–390 | `cgroup_mount=`, `apply_fleet_ceilings` | where the cgroup tree is; the fleet's shared ceilings | `SKEIN_CGROUP_ROOT`, `SKEIN_FLEET_LIMITS`, `SKEIN_FLEET_GUARANTEES` |
| C | 387–898 | `request_package`, `request_write`, `--ceilings` | box-side request helpers (not part of a start) | the request queues |
| D | 899–1020 | `inherited_env=(` | which environment variables a box inherits | skein-server's environment |
| E | 1021–1098 | `box="${1:?`, `visiting=""` | positionals; a visiting box's removals | argv, `SKEIN_BOX_VISITING` |
| F | 1098–1306 | `own_dir`, `pin_dir` | the box's own directories, held by descriptor | box root |
| G | 1306–2005 | `seed_paths=`, `merge_login`, `skein_telemetry=` | seeded dotfiles, login merge, `.claude.json` and settings writes | sandbox home, `SKEIN_BOX_TELEMETRY` |
| H | 2005–2165 | `binds=(--bind-fd`, `overlay_paths` | the private home, overlays, read-only paths | box root, `$HOME` |
| I | 2165–2318 | `sudo_real=`, `start_id=` | the sudo shim; a live session kept; the start id | none |
| J | 2318–2421 | `cgroup_root=` | the box's cgroup and ceiling; prints `SKEIN_LIMITS` | `<limits>` positional |
| K | 2421–2458 | `proxy-managed`, drop-boxes, outbox | placeholder key dropped; the box's request drop-boxes | none |
| L | 2458–3057 | `if [ "${SKEIN_BOX_PRIVILEGED-}" != "1" ]` | **the walls**: mount cover, fleet root, state, `private/`, repo caches and tools, `/run`, peer network, shell env file | `SKEIN_BOX_PRIVILEGED`, `SKEIN_FLEET_MOUNTS`, `SKEIN_BOX_STORE`, `SKEIN_BOX_MASTER`, `SKEIN_BOX_KINDS` |
| M | 3057–3061 | `announce="${SKEIN_BOX_NOTICE-}"` | nothing now: prints the spec's notice (slice 1) | `SKEIN_BOX_NOTICE` |
| N | 3061–3478 | `versions_bound=`, `toolchain=`, `browsers=` | agent CLI, Rust toolchain and browser binds; prints `SKEIN_VERSIONS` | `SKEIN_BOX_VERSIONS`, the depot |
| O | 3478–4050 | `{ # the GitHub block` | `NO_PROXY`, the `gh` and `git` shims, ssh-agent cover | `SKEIN_BOX_REPO`, `SKEIN_FLEET_NAME` |
| P | 4050–4385 | `docker_real=` | the Docker shim | none |
| Q | 4385–4477 | `export SKEIN_BOX=` | the box's identity environment | box name, state, `SKEIN_MODEL_SCRATCH` |
| R | 4477–4789 | `tmux_bin=`, `scope_cmd=()`, `exec bwrap` | signal wall, tmux, the anchor; prints `SKEIN_LAUNCHER`, `SKEIN_SIGNALS`, `SKEIN_ANCHOR` | `SKEIN_BOX_PRIVILEGED`, the fleet's `skein` |

## Order, safest first, and how each is proved

1. **What the box is born as** (done, slice 1). Exposure, GitHub scope, telemetry and the notice
   were echoes of skein's own inputs. `BoxSpec::born` and `BoxSpec::notice` decide them; the four
   printed lines, their parsers and the `uncovered` flag are gone, and with them SKEIN-1498's
   channel. Proof: `the_cover_a_spec_names_is_the_cover_bwrap_builds` builds all four births under
   real bwrap from the spec's own inputs and checks the word against what the box reaches.
2. **Identity environment (Q)**. Five exports, all known to skein; rendered from the spec. Proof:
   `tests/fleet_launch/environment.rs` reads the environment back from inside a real box.
3. **Inherited environment (D, E's removals)**. The allow-list becomes a spec field rendered as
   `env -i`, which also removes `place::inherited_env`'s parse of the script's text. Proof: the
   canary test `a_box_session_inherits_only_its_allow_list`.
4. **Versions (N)**. The spec names the depot entries; the record keeps the spec's, not
   `SKEIN_VERSIONS`. Binds are read-only, so the risk is a missing tool, not a wider reach. Proof:
   `tests/fleet_launch/versions.rs`.
5. **Limits (B, J)**. The spec carries ceilings as numbers; the launcher (or skein through the
   sandbox) writes the cgroup. The one fact skein cannot know in advance, whether the write took,
   stays a result in `limits.state` rather than a printed line. Proof: `src/fleet/limits.rs`'s
   launcher tests and `tests/fleet_launch/crosscg.rs`.
6. **Home and login (F, G, H)**. File writes into descriptors pinned against links (SKEIN-1254);
   moved only with the pinning, never as path writes. Proof: `tests/isolation_bwrap/homes.rs`,
   `startscripts.rs`.
7. **Shims (I, O, P)**. Generated scripts become static kit files with spec values rendered in. The
   GitHub block is the reach half of the spec. Proof: `tests/isolation_bwrap/sshagent.rs`,
   `tests/git_write_request.rs`.
8. **The walls (L)**. Last and largest: the spec's mounts become a typed list of bind operations,
   rendered to bwrap arguments in the order the cover needs (ancestors before entitlements).
   Proof: the whole `tests/isolation_bwrap/` suite, unchanged, against the rendered argv.
9. **The session (R)**. With everything else rendered, skein runs bwrap itself and reads the pid,
   so `SKEIN_LAUNCHER` and `SKEIN_ANCHOR` go and the script is gone. C becomes `skein` verbs.

## "Restart to apply" once every slice lands

`PlaceRecord` stores the spec the box was born with, and `why_cover_is_stale` becomes one
comparison of it with `BoxSpec::for_box` now, each differing field a reason key: exposure (and
workshop), scope, telemetry, versions (agent CLI, Rust toolchain), mounts and store (a mount or
repository added since), limits, kinds, the environment, and the identity environment. The launcher
revision stops being needed as a proxy for "the code that built the box changed", because the box
is the spec. Only the kit, which a provision runs after the start, stays a separate comparison.

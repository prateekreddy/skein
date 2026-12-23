#!/usr/bin/env bash
# skein box-session.sh — start one box inside a shared sandbox.
#
# Several boxes live in one sbx sandbox so that memory is a pool they share rather than N
# reservations that sum. A shared VM does not hand out /tmp and the agent's own state per box, so
# this makes them private deliberately, in a bwrap mount namespace.
#
# Without it, two boxes running a suite that writes /tmp/fixture stomp each other — and far worse,
# they share ~/.claude.json (so every box gets the same MCP servers, defeating per-repo work-tracking
# gateways) and ~/.config/sync/env (so two boxes claim work as the SAME agent, silently defeating the
# atomic claim the tracker exists for).
#
# It binds those PATHS rather than the whole of $HOME, and the difference is not a refinement — it is
# the difference between a box that works and one that cannot start. The agent's login is a file in
# $HOME, `~/.claude/.credentials.json`, so a box handed an empty private $HOME has no way to
# authenticate one; the launcher merges the login keys into each box's own copy at every start
# (`skein box-start`, `fleet::boxstart::sync_login`).
#
# The `claude` a box runs is the first file of that name on the box's PATH.
# `place::box_path` puts the box's own `~/.local/bin` first and the npm prefix
# `/usr/local/share/npm-global/bin` second (`BOX_PATH_HEAD`, src/place/crossing.rs), and that
# prefix's `claude` is the depot's copy at the version skein rolled out (`SKEIN_BOX_VERSIONS`, the
# `fleet::binds`; nothing installs one into the sandbox's own prefix since SKEIN-1382). So
# the copy a box runs is that one, unless something sits in front of it in `~/.local/bin`. A box
# can write neither: `~/.local` is a copy-on-write overlay per box and the prefix is bound
# read-only (SKEIN-963, SKEIN-968). The root-owned
# `/usr/local/bin/claude` further down the PATH is not one a box reaches while the prefix has one.
#
# A box shares no part of the sandbox's home read-write (`share_paths` is gone, SKEIN-1350). The
# person's shell and git setup are seeded from the sandbox's copy on first start (`fleet::boxstart::SEED_PATHS`), and
# each box diverges from there.
#
# usage: [SKEIN_FLEET_LIMITS=…] box-session.sh <box> <root> <pidfile> <session> <state> <limits> <cmd…>
#
# Starts the box and RETURNS; the box keeps running. <cmd…> becomes the agent inside tmux session
# <session>, and that tmux server is what holds the namespace open (`fleet::boxsession`).
#
# One server per box, on the box's own socket — matching skein's existing rule that a box has one
# Skein-owned tmux server. Later runtimes add their own session (`skein-agent-<runtime>`) to this
# same server, so the anchor and the server-global tmux options keep applying to all of them.
#
# `root` and `pidfile` must be on paths that are NEITHER under /tmp NOR under $HOME — both are bound
# over from inside, so anything under them is written into the box's private view and is unreadable
# from anywhere else. /boxes/<name> is the intended layout; the shared store is the natural home for
# the pidfile, and skein already reads it host-side.
#
# skein reaches back in with:
#   nsenter --user=/proc/<pid>/ns/user --mount=/proc/<pid>/ns/mnt --preserve-credentials -- …
# Both namespaces must be joined together (mount alone is refused) and credentials preserved (or
# setgroups fails for an unprivileged caller). Getting either wrong reads as a permissions bug
# rather than a missing flag, which is why it is written down here and asserted in
# src/place/argv.rs.
set -uo pipefail

# --- The PATH this script resolves its own commands against ---------------------------------------
#
# Root-owned directories only, and this is the first executable line because everything below it
# runs at FLEET scope — outside any box's mount namespace, where `sudo` works, where `/boxes` is
# whole, and where the fleet agent's token is a readable file.
#
# The PATH inherited from the fleet agent is a login shell's, and on this substrate it begins
# `~/.local/bin:/usr/local/share/npm-global/bin:…`: directories of uid 1000, the uid every box runs
# as. A box that could drop a `sudo`, a `jq`, a `python3` or a `bwrap` into one of them would have
# it run here, at fleet scope, with the real one still behind it on the path. A box cannot write
# either today (`.local` is a copy-on-write overlay per box and the npm prefix is read-only in a box,
# `fleet::binds::OVERLAY_PATHS`, SKEIN-963/968), and this export holds regardless: a fleet-scope script does
# not resolve its commands through anything a box can reach, by construction rather than because of
# today's mounts. One export covers every command this script runs,
# including the ones a later edit adds; resolving one binary at a time against a fixed PATH covers
# only the ones somebody thought of.
#
# The box's own PATH is not this one: `skein box-start --session` sets it inside the namespace
# (`place::box_path`), never here, where it would put a box-writable directory in front of `bwrap`.
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
# --- Why every one of those twelve is `sudo -n` ---------------------------------------------------
#
# Nobody is watching when this runs. skein spawns it through `util::run_bounded`, which hands every
# launcher call `Stdio::null()` for stdin and captures stdout and stderr,
# and the calls that start and repair boxes come from `skein-server` — which itself lives in a
# detached tmux session with nothing attached to it.
#
# A `sudo` with no cached timestamp and no `-n` asks for a password anyway, and it asks on
# `/dev/tty` rather than on stdin, so the null stdin above does not save it and the `2>/dev/null`
# every call below already carries hides the prompt without stopping the wait. What that costs is
# not an error somebody can act on: it is a box start that never returns, until skein's own
# deadline kills it. This is the same defect the test side fixed first, in the probe described at
# the ceiling block of `a_box_lives_and_dies_inside_the_fleet_sandbox`.
#
# `-n` makes the same sudo refuse at once, which is the answer every one of these call sites is
# already written for: each ends `|| true` or `|| return 0`, or is the condition of an `if` whose
# other branch records `uncapped no-cgroup-delegation` and starts the box regardless. None of them
# wants a prompt — a call whose failure is written off with `|| true` is not one worth stopping a
# launch to ask a person about, and what it is asking for is a cgroup ceiling, not the box. Where
# sudo is passwordless `-n` costs nothing; a cached timestamp still counts as one.
#
# Being a comment, this block moves no launcher revision — `revision_of` hashes `cover_text`, which
# drops comment lines. The twelve edited lines do move it, which is right: a sandbox still carrying
# the older copy is genuinely running something else.

# Which cover these bytes apply, stamped in by `fleet::install_launcher` before the script is
# written into the sandbox — `launcher_revision()` in fleet/launcher.rs derives it from this file.
#
# It is stamped rather than passed on the command line because the two answer different questions.
# A value skein handed this script at launch would say what SKEIN was running; what anyone needs to
# know is what the SCRIPT does, and those disagree exactly when it matters — a sandbox still
# carrying a launcher older than the binary talking to it. A box then keeps that older namespace
# for as long as it lives, and nothing later can tell, because there is nothing left to read.
#
# Unstamped is left as the marker itself rather than substituted for something plausible: this file
# is also run straight out of the repo by tests, and a made-up revision there would be a claim.
launcher_revision="@SKEIN_LAUNCHER_REVISION@"

# --- Where the cgroup tree is (SKEIN-1842) ----------------------------------------------------------
#
# Every cgroup this file makes or writes is under `$cgroup_mount`, and the caller names it in
# `SKEIN_CGROUP_ROOT`: `fleet::session_script` and the two `--ceilings` calls pass
# `util::cgroup_root()`, which is the real mount in production and, in a test process, the fixture
# the test pinned or a path where nothing can exist. This file used to spell the mount itself, so a
# fleet test that launched a box on a machine with passwordless `sudo` rewrote the live boxes'
# `memory.min` and the shared ceilings — the one cgroup reach the guard on `util::cgroup_root()`
# (SKEIN-1840) could not see, because it was not in Rust.
#
# **No default.** Unset or empty, every cgroup write below is skipped and the launcher says so on
# stderr; the box still starts, uncapped, and records `uncapped no-cgroup-root`. Falling back to the
# real mount would make a caller that forgot to say indistinguishable from one that meant it.
#
# Read here into a variable that is not exported, and unset, so no box sees it.
cgroup_mount="${SKEIN_CGROUP_ROOT-}"
unset SKEIN_CGROUP_ROOT

# Where under it every box's own cgroup is, `fleet::boxes_cgroup_rel`'s answer (SKEIN-2020): `skein`,
# root's, or beside a rootless Docker the `boxes` child of agent's skein-boxes.service, under the
# same skein.slice as the containers, so one ceiling covers both. skein decides it, nsdelegate
# included (`fleet::boxes_tree`), and this file only follows it; a skein from before it names none,
# which is `skein`. A name that climbs is refused for `skein`, so no spec can aim the writes below
# outside the tree.
boxes_rel="${SKEIN_BOXES_CGROUP:-skein}"
unset SKEIN_BOXES_CGROUP
case "/$boxes_rel/" in */../*|*/./*|*//*) boxes_rel=skein ;; esac
# The boxes in agent's user manager are agent's to write, so every cgroup write below is tried
# directly first and through `sudo -n` after, which is the only way root's `skein` takes it, with
# the same words either way: what the image's sudoers admits is unchanged.
cg_sh() { sh -c "$@" 2>/dev/null || sudo -n sh -c "$@" 2>/dev/null; }
cg_mkdir() { mkdir -p "$1" 2>/dev/null || sudo -n mkdir -p "$1" 2>/dev/null; }

# The ceilings on everything that is not one box — and the ones that actually keep the sandbox
# answering, because a per-box ceiling cannot bound a sum and does not reach inside Docker.
#
# `skein` is the parent of every box's cgroup, so it is the only place the boxes *together* can be
# bounded. That is the ceiling worth having: there is no swap here, so reaching the VM's memory is
# not a slowdown, it is the kernel's global OOM killer picking a victim by badness rather than by
# blame — as readily whatever answers the host as the build that caused it. That is a sandbox that
# stops responding until it is cycled. A bounded cgroup turns the same overshoot into an OOM inside
# the guilty one, which kills a build.
#
# `docker` arrives here too, but as `max/max` — see `fleet_limits` in `fleet/limits.rs` for why it
# is named only in order to be left uncapped. Briefly: that cgroup is not just a box's `docker
# build`, it also holds the sandbox's own init, socat and dockerd, so a ceiling there throttles or
# kills the machinery that answers `sbx exec` rather than the workload that overshot.
#
# Written on every box start, not once: dockerd recreates its cgroup when the sandbox cycles, and
# takes any limit written on it along too.
#
# The numbers arrive as a share of the CONFIGURED fleet size, and this scales them to the memory the
# kernel here actually reports. The two are not always the same: sbx fixes a sandbox's memory when
# it is created, so editing Fleet memory in the cockpit without rebuilding leaves the config
# describing a VM that does not exist — and a ceiling worked out for a machine twice this size is
# not a ceiling. Only ever downward: a sandbox with MORE memory than skein was told about keeps the
# reserve skein intended rather than being handed the surplus nobody asked for.
# The cgroup dockerd is told to put containers in — a CHILD of skein, so the one ceiling on skein
# covers the boxes and the containers they start together. That nesting is the whole point: the two
# share a pool taken first-come rather than holding a reservation each.
#
# Made here rather than left to runc, and made even when no box has started yet, because the
# controller has to be delegated down the chain before a container lands in it: a cgroup whose
# parent has not been handed `memory` cannot have a memory limit, and the container would silently
# be the one thing in the fleet nothing bounds. runc does enable controllers up the path it creates,
# so this is belt to its braces — and it costs two mkdirs on a path that already exists.
#
# `containers` is a name no box can collide with: box names come from git branches, and skein's own
# validation rejects a name that is not a single path component, so nothing else creates it here.
ensure_container_cgroup() {
  # A rootless daemon's containers are in its slices, not here, so only the boxes' parent is made,
  # wherever `$boxes_rel` puts it. Under agent's user manager, the unit's cgroup above it hands the
  # controllers down first: skein-boxes.service is delegated, so that is agent's to write.
  set -- "$cgroup_mount/skein" "$cgroup_mount/skein/containers"
  if [ -n "${containers_slice:-}" ]; then
    set -- "$cgroup_mount/$boxes_rel"
    [ "$boxes_rel" = skein ] \
      || cg_sh 'echo "+memory +pids +cpu" > "$1/cgroup.subtree_control"' _ "${1%/*}" || true
  fi
  # Make each level, THEN delegate it — a controller can only be handed to a cgroup that exists, and
  # only by a parent that was handed it first. Doing these in the wrong order leaves `containers`
  # there but with no memory controller in it, which is worse than not making it at all: dockerd
  # would place containers in a cgroup that cannot hold a limit.
  for c in "$@"; do
    cg_mkdir "$c" || return 0
    # `+cpu` too, and it has to be delegated for the same reason the others do: `cpu.weight` on a
    # child only exists if the parent handed the controller down. Best-effort like the rest — a
    # kernel or a sandbox without the controller is a fleet with no CPU shares, not a fleet that
    # will not start.
    cg_sh 'echo "+memory +pids +cpu" > "$1/cgroup.subtree_control"' _ "$c" || true
  done
}

# --- Where a rootless daemon's containers are (SKEIN-2016) -----------------------------------------
#
# In the fleet image Docker is rootless: agent's own user manager runs it (docker.service in
# /etc/systemd/user), and its systemd cgroup driver puts each box's containers in the box's slice
# under the manager's skein.slice rather than under `skein/containers`. Decided by the same file
# `fleet::docker_rootless` reads, so the launcher and skein never disagree about where a box's
# containers are; a sandbox without it (sbx) keeps the rootful tree.
containers_slice=""
[ -f /etc/systemd/user/docker.service ] && containers_slice=skein-containers.slice
# And with the boxes beside them in skein.slice, the fleet's ceiling, `skein=` below, is that
# slice's rather than root's `skein` cgroup's.
fleet_slice=""
[ -n "$containers_slice" ] && [ "$boxes_rel" != skein ] && fleet_slice=skein.slice

# `slice_ceiling <slice> <high> <max>`: the containers' ceiling on a slice of agent's user manager,
# scaled as `apply_fleet_ceilings` scales its own, with the same half-a-box CPU weight. `max` is
# systemd's `infinity`. Through `systemctl --user set-property --runtime`, so the manager does not
# put back its own idea of the slice's limits the next time it realises it.
slice_ceiling() {
  props=""
  for want in "MemoryHigh $2" "MemoryMax $3"; do
    mib="${want#* }"
    if [ "$mib" = max ]; then
      value=infinity
    else
      mib="${mib%M}"
      [ -n "$scale" ] && mib=$(( mib * actual / planned ))
      value="${mib}M"
    fi
    props="$props ${want%% *}=$value"
  done
  # shellcheck disable=SC2086 # one word per property
  XDG_RUNTIME_DIR="/run/user/$(id -u)" systemctl --user set-property --runtime "$1" $props CPUWeight=50 2>/dev/null \
    || echo "skein: the containers' ceiling could not be written on $1" >&2
}

apply_fleet_ceilings() {
  [ -n "${fleet_limits:-}" ] || return 0
  if [ -z "${cgroup_mount-}" ]; then
    echo "skein: no cgroup root was named (\$SKEIN_CGROUP_ROOT is unset), so the shared ceilings and the boxes' floors were not written" >&2
    return 0
  fi
  ensure_container_cgroup
  planned=""
  for pair in $(printf '%s' "$fleet_limits" | tr ',' ' '); do
    case "$pair" in total=*) planned="${pair#total=}"; planned="${planned%M}" ;; esac
  done
  actual="$(awk '/^MemTotal:/ {print int($2/1024); exit}' /proc/meminfo 2>/dev/null)"
  scale=""
  if [ -n "$planned" ] && [ -n "$actual" ] && [ "$actual" -lt "$planned" ] 2>/dev/null; then
    scale="yes"
    echo "skein: this sandbox has ${actual}M, not the ${planned}M skein is configured for; scaling the shared ceilings to fit" >&2
  fi
  # What the plumbing is GUARANTEED, before the ceilings are narrowed. `memory.min` is a promise
  # that memory under it is never reclaimed, which is the difference between a daemon the kernel
  # leaves alone and one it reaches for first — see `fleet_guarantees()` for why it is half the
  # plumbing share rather than all of it.
  #
  # Its own variable rather than a third field on `docker=max/max`: that spec is `max/high` split on
  # one `/`, and a launcher older than the skein driving it reads whatever it is handed. A ceiling it
  # cannot parse it skips loudly; a *grammar* it cannot parse it would misread as a ceiling. A name
  # an old launcher has never heard of is simply not read, which is the failure mode worth having.
  for pair in $(printf '%s' "${SKEIN_FLEET_GUARANTEES-}" | tr ',' ' '); do
    dir="$cgroup_mount/${pair%%=*}"
    want="${pair#*=}"
    # Same rule as the ceilings below: only ever write over a cgroup that already exists. Creating
    # `docker` would hand dockerd a cgroup it did not make and expects to own. `boxes` is the one
    # name that is not a cgroup; it is handled below.
    [ "${pair%%=*}" = boxes ] || [ -d "$dir" ] || continue
    case "${want%M}" in
      "" | *[!0-9]*)
        echo "skein: ignoring the guarantee on ${dir##*/}: '$want' is not a size this launcher understands" >&2
        continue
        ;;
    esac
    mib="${want%M}"
    [ -n "$scale" ] && mib=$(( mib * actual / planned ))
    # `boxes` is what every box's floor adds up to (`box_floor_budget()` says why it is that size).
    # It is divided here, between the box cgroups that exist now, because only the sandbox can
    # count them. Every box gets the same share and each one is rewritten, so the floors add up to
    # no more than the budget however many boxes there are. A fleet that has grown since the last
    # write has each box's floor shrunk to fit. `containers` is not a box, and its containers have
    # no floor.
    if [ "${pair%%=*}" = boxes ]; then
      boxes_found=0
      for box_cg in "$cgroup_mount/$boxes_rel"/*/; do
        [ -d "$box_cg" ] && [ "$box_cg" != "$cgroup_mount/skein/containers/" ] && boxes_found=$(( boxes_found + 1 ))
      done
      [ "$boxes_found" -gt 0 ] || continue
      for box_cg in "$cgroup_mount/$boxes_rel"/*/; do
        [ -d "$box_cg" ] && [ "$box_cg" != "$cgroup_mount/skein/containers/" ] || continue
        cg_sh 'echo "$1" > "$2"' _ "$(( mib / boxes_found ))M" "${box_cg}memory.min" || true
      done
      continue
    fi
    cg_sh 'echo "$1" > "$2"' _ "${mib}M" "$dir/memory.min" 2>/dev/null || true
  done

  # What a container is worth against a box when both want the machine (docs/decisions/a-box-is-covered-not-enumerated.md, R11).
  #
  # **A weight, not a cap.** A `cpu.max` would idle cores while a container waits, which is the waste
  # the paragraph below rejects for boxes and rejects here for the same reason: when nothing else
  # wants the machine, a container should have all of it. A weight costs nothing while the machine
  # is quiet and decides who yields when it is not.
  #
  # **Half a box, and that is a judgement rather than a derivation.** A box weighs 100 until its
  # granted heavy jobs add theirs (`jobs::cgroup::box_weight`); a box is somebody waiting at a
  # terminal, and a container is work that box started and can wait a little longer for. It is
  # hard-coded here rather than sent from the host because it says what things are worth, not a
  # share of a machine's size — the numbers that scale with the sandbox arrive in the spec above.
  if [ -d "$cgroup_mount/skein/containers" ]; then
    cg_sh 'echo "$1" > "$2"' _ 50 "$cgroup_mount/skein/containers/cpu.weight" 2>/dev/null || true
  fi

  for pair in $(printf '%s' "$fleet_limits" | tr ',' ' '); do
    case "$pair" in total=*) continue ;; esac
    dir="$cgroup_mount/${pair%%=*}"
    spec="${pair#*=}"
    # Only ever narrow what is already there. Creating `docker` ourselves would hand dockerd a
    # cgroup it did not make and expects to own; a sandbox with no inner Docker simply has none.
    [ -d "$dir" ] || continue
    # Both halves are read before EITHER is written, so an unreadable spec leaves the cgroup as it
    # found it. Half a ceiling is worse than none: a `high` with no `max` above it is the shape that
    # throttles forever, which is the failure this pair of limits exists to avoid.
    #
    # A value is either `max` — a ceiling deliberately withheld, WRITTEN rather than skipped so that
    # a fleet an older skein capped has that cap taken back off — or a number of MiB, scaled below.
    # Anything else is a word from a newer skein than this launcher, and the check happens here
    # rather than inside `$(( ))` because arithmetic does not fail on a word it cannot read: under
    # `set -u` it aborts the shell. That is not hypothetical. A skein that began sending
    # `docker=max/max` to sandboxes still carrying the launcher before it took every box in the
    # fleet down — the launcher died before tmux, so each reconnect entered an anchor pid from the
    # last boot and reported `nsenter: cannot open /proc/<pid>/ns/user`, an error about namespaces
    # for a fleet that needed a file copied.
    #
    # A launcher is older than the skein driving it more often than not, because the sandbox keeps
    # whichever copy it was last given. So an unfamiliar ceiling has to be one it skips, not one it
    # dies on: skipping costs this cgroup its limit and says so, and the box still starts.
    readable=yes
    for half in "${spec##*/}" "${spec%%/*}"; do
      case "$half" in
        max) ;;
        *) case "${half%M}" in
             "" | *[!0-9]*)
               echo "skein: ignoring the ceilings on ${dir##*/}: '$half' is not a size this launcher understands — it is older than the skein that sent it" >&2
               readable=""
               ;;
           esac ;;
      esac
    done
    [ -n "$readable" ] || continue
    # A rootless daemon's containers are not under `skein/containers` but in agent's user
    # manager's skein.slice (SKEIN-2016, image/README.md "Docker"), whose ceiling is the manager's
    # to write: the same two numbers, through it.
    if [ "${pair%%=*}" = skein/containers ] && [ -n "${containers_slice:-}" ]; then
      slice_ceiling "$containers_slice" "${spec##*/}" "${spec%%/*}"
      continue
    fi
    # And the fleet's one ceiling, on the slice that holds the boxes and the containers both.
    if [ "${pair%%=*}" = skein ] && [ -n "${fleet_slice:-}" ]; then
      slice_ceiling "$fleet_slice" "${spec##*/}" "${spec%%/*}"
      continue
    fi
    # `high` before `max`, because these are written over a cgroup that may already be busy: the
    # soft limit makes the kernel reclaim, so the hard one lands on a cgroup that has just given
    # back its page cache rather than on one still over the line, which would be killed on the spot.
    for want in "memory.high ${spec##*/}" "memory.max ${spec%%/*}"; do
      file="${want%% *}"
      mib="${want#* }"
      if [ "$mib" = max ]; then
        value=max          # nothing to scale: no ceiling is no ceiling on a VM of any size
      else
        mib="${mib%M}"
        [ -n "$scale" ] && mib=$(( mib * actual / planned ))
        value="${mib}M"
      fi
      cg_sh 'echo "$1" > "$2"' _ "$value" "$dir/$file" 2>/dev/null || true
    done
  done
}

# **What a box asks for is filed by `skein box-request`** (`fleet::boxrequest`, SKEIN-1518). A box
# started before that has these words baked into its shims, or a `skein-mcp` that runs them, so they
# are passed on until no such box runs.
case "${1-}" in
  --request-package | --request-write)
    what="${1#--request-}"
    shift
    exec "${SKEIN_FLEET_ROOT:-/boxes}/.skein/skein" box-request "$what" "$@"
    ;;
  --live-session) exec "${SKEIN_FLEET_ROOT:-/boxes}/.skein/skein" box-request session ;;
esac

# `--ceilings`: apply the shared ceilings and stop, starting nothing. A cgroup limit is live, so
# changing Fleet memory in the cockpit takes effect without restarting a box — and this is the whole
# of what "apply now" means. skein calls back into this file for it rather than carrying a second
# copy of the logic, because the half that matters (scaling to the memory the VM really has) can
# only be done from in here.
if [ "${1-}" = "--ceilings" ]; then
  fleet_limits="${SKEIN_FLEET_LIMITS-}"
  apply_fleet_ceilings
  exit 0
fi

# --- What a box inherits from whoever started it (SKEIN-972) --------------------------------------
#
# Decided before this file runs. skein removes every inherited variable that is not on the box's
# list in front of this launcher: `place::INHERITED_ENV` in src/place/crossing.rs, which gives each
# name its reason, less `place::VISITING_REMOVES` for a visiting box (`BoxSpec::render`, SKEIN-1518).
# A crossing keeps the same list. So everything read from the environment below is on that list or
# was set by skein on this launcher's own command line.

box="${1:?usage: box-session.sh <box> <root> <pidfile> <session> <state> <cmd…>}"
root="${2:?missing box root}"
pidfile="${3:?missing pidfile}"
session="${4:?missing session name}"
# The box's durable state on the HOST (a mounted path). Required rather than optional: if skein
# forgot to pass it the box would still start, and the only symptom would be a conversation that
# vanishes the next time the sandbox dies — the silent-degradation shape this file exists to avoid.
state="${5:?missing host state dir}"
# cgroup limits as key=value pairs, e.g. "max=18G,high=14G,pids=8192". Present but may be empty —
# skein always passes it, and empty means it could not work out a ceiling rather than that it wants
# none, which is why the warning below fires either way.
limits="${6-}"
shift 6
# The ceilings on everything that is NOT one box, as `<cgroup>=<max>/<high>` pairs, e.g.
# "skein=15975M/14377M,docker=7987M/7188M".
#
# In the environment rather than a seventh positional so that skein and this script can be updated
# independently: a sandbox keeps whichever copy of this file was installed when it was built, and an
# argument it did not expect would be read as part of the agent command — every box restart failing
# until something reinstalled the launcher. Unset here so it does not follow the agent into the box.
fleet_limits="${SKEIN_FLEET_LIMITS-}"
unset SKEIN_FLEET_LIMITS

# --- What is decided before this file runs ---------------------------------------------------------
#
# This script is not the start's first program: `skein box-start --launch` is (`fleet::boxstart::run`).
# It refuses a name or a path no box may have, a sandbox with no bwrap or tmux, and a box that is
# already running; makes, checks and holds the box's own directories; writes the start's id; and
# then execs this file, in the same process, with those directories open and their numbers in
# `SKEIN_BOX_HELD`, which `--bwrap` below reads.
#
# What this file runs last, in place of bwrap: the `skein` that held those descriptors.
skein_exec="${SKEIN_BOX_EXEC-}"
unset SKEIN_BOX_EXEC
if [ ! -x "$skein_exec" ]; then
  echo "skein: $box cannot start: it was not started through \`skein box-start\`, which builds the \
start of its mount list and starts bwrap. Starting it from the cockpit or with skein does that." >&2
  exit 1
fi

# `open_new <held dir> <name>`: make a new file beside `<name>` in a directory held open, and
# hold it open for writing in `new_fd`. Made and opened in one call, `set -C` being `O_CREAT|O_EXCL`,
# so there is no moment at which the new name is in the directory and not yet open. `mktemp` and a
# `>` after it reopened, by name, a file `mktemp` had just announced, and a box process watching
# the directory could put a link there in between (SKEIN-1287). Write it with `>&"$new_fd"`, then
# `land_new`; or `drop_new` to give up.
open_new() {
  new_at="$1/.$2.$$.$RANDOM$RANDOM"; new_name="$1/$2"; new_fd=''
  set -C
  { exec {new_fd}>"$new_at"; } 2>/dev/null
  set +C
  [ -n "$new_fd" ] && [ -f "/proc/$$/fd/$new_fd" ] && return 0
  drop_new
  return 1
}
# `land_new <mode>`: give the file `open_new` made its mode, through the descriptor, and rename it
# over its target, which replaces a link there rather than writing through it.
land_new() {
  chmod "$1" "/proc/$$/fd/$new_fd" && mv -fT -- "$new_at" "$new_name" || { drop_new; return 1; }
  exec {new_fd}>&-
}
drop_new() {
  [ -n "${new_fd-}" ] && exec {new_fd}>&-
  rm -f -- "${new_at-}"
  new_fd=''
}

# The box's ceiling, applied HERE — before exec'ing bwrap — for two reasons that both matter.
#
# Privilege: this is still the sandbox, where sudo works. Inside bwrap the box is in an unprivileged
# user namespace and a setuid sudo has nothing to escalate to, so a cgroup written from in there is
# not an option at all.
#
# Inheritance: a process's children start in its cgroup, so putting THIS shell in it means the tmux
# server, the agent, and every compiler it forks are all inside the same ceiling. Moving the anchor
# pid afterwards would move one process and leave its existing children outside — a limit that looks
# applied and holds nothing.
#
# Memory only, and on purpose. CPU stays uncapped: cpu.weight follows each box's granted jobs, so
# they share under contention while a lone box still gets every core — and a cap would idle cores
# while a box waits, which is the waste this design exists to end. Memory cannot be shared that way:
# two boxes wanting 20G do not each get 13 slowly, they hit the wall and the kernel starts killing
# processes — as readily another box's agent as the guilty one.
#
# **Containers are the one exception, and it is a weight rather than a cap.** Every word above is
# right about boxes and none of it transfers: nobody waits at a terminal for a container the way
# somebody waits for an agent, and the daemon a container depends on is not in its weight class — a
# container saturating every core makes dockerd miss its own deadlines, which reads as a crash with
# nothing having died. So `skein/containers` weighs half a box (see `apply_fleet_ceilings`), which
# costs nothing while the machine is quiet and decides who yields when it is not.
#
# **Made whether or not there is a ceiling to write into it.** The cgroup does two jobs and only one
# of them is the ceiling: it is also the box's identity as a *set of processes*, which is what
# `cgroup.kill` needs at stop and what the fleet's accounting is built on. Gating the whole block on
# `$limits` gave a box with no computed limit neither — so the box that most needed containing was
# the one with none, and `2>/dev/null || true` on the kill made that silent.
#
# Under the root skein named (`$cgroup_mount`, SKEIN-1842), and not at all when it named none.
cgroup_root="$cgroup_mount/$boxes_rel"
cg="$cgroup_root/$box"
# Under agent's user manager the boxes' parent is a child of skein-boxes.service, whose cgroup has
# to hand the controllers down before that parent can take them (`ensure_container_cgroup`).
if [ -n "$cgroup_mount" ] && [ "$boxes_rel" != skein ]; then
  cg_sh 'echo "+memory +pids +cpu" > "$1/cgroup.subtree_control"' _ "${cgroup_root%/*}" || true
fi
limits_state="uncapped no-cgroup-delegation"
# A controller is only available in a child if the PARENT delegates it, so the order is: make the
# parent, delegate, then make the leaf. Processes live only in the leaf — cgroup v2 forbids a
# cgroup having both children and processes.
if [ -z "$cgroup_mount" ]; then
  limits_state="uncapped no-cgroup-root"
  echo "skein: no cgroup root was named (\$SKEIN_CGROUP_ROOT is unset), so $box was given no cgroup and runs WITHOUT a memory ceiling" >&2
elif cg_mkdir "$cgroup_root" 2>/dev/null \
  && cg_sh 'echo "+memory +pids" > '"$cgroup_root"'/cgroup.subtree_control' 2>/dev/null \
  && cg_mkdir "$cg" 2>/dev/null; then
  # In a subshell, so that no way this can fail becomes a box that will not start. The guard above
  # closes the one that bit; this closes the shape. `set -u` aborts the shell it runs in, and the
  # spec here comes from a *newer* skein than the launcher reading it, so the next token nobody
  # anticipated would do again exactly what `max` did. A subshell makes the blast radius the
  # ceilings rather than the session. Nothing downstream reads what it sets.
  #
  # Applied whether or not THIS box got a ceiling of its own: these are the fleet's — the boxes'
  # shared parent, docker, and the containers' — and they are the ones that keep the sandbox
  # answering. Making them conditional on one box's per-box limit was never the intent, only where
  # the code happened to sit.
  ( apply_fleet_ceilings ) || echo "skein: the shared ceilings could not be applied for $box; it starts under whatever is already on those cgroups" >&2
  for kv in $(printf '%s' "$limits" | tr ',' ' '); do
    case "$kv" in
      max=*)  cg_sh 'echo "$1" > "$2"' _ "${kv#max=}"  "$cg/memory.max"  2>/dev/null || true ;;
      high=*) cg_sh 'echo "$1" > "$2"' _ "${kv#high=}" "$cg/memory.high" 2>/dev/null || true ;;
      pids=*) cg_sh 'echo "$1" > "$2"' _ "${kv#pids=}" "$cg/pids.max"    2>/dev/null || true ;;
      *) echo "skein: ignoring unknown limit $kv for $box" >&2 ;;
    esac
  done
  # The box's own processes go in a leaf, `box`, so that a granted heavy job can have a cgroup of
  # its own beside them and skein can cap and measure that one job (SKEIN-1419,
  # `src/jobs/cgroup.rs`). cgroup v2 hands a controller to a cgroup's children only while it holds
  # no processes itself, so the box's cgroup holds none: its ceiling, floor, counters and
  # `cgroup.kill` all still cover the whole box, because each of them covers a cgroup's
  # descendants. Each controller is handed on alone and best-effort: one the sandbox lacks, or a
  # box cgroup still holding a process from before, costs the jobs their cgroups (skein then runs
  # them in this one, uncapped, and says why) and never the box its start.
  #
  # The leaf weighs 50 against a job's 100 a core, so a granted job outruns heavy work run here by
  # hand (`BOX_LEAF_WEIGHT` says why those numbers; skein-server writes it again each tick). Its
  # `memory.min` is `max` because the box's floor reaches a child only through the child's own: a
  # leaf at 0 would leave the box with a floor that protects nothing.
  box_leaf="$cg"
  if cg_mkdir "$cg/box" 2>/dev/null; then
    box_leaf="$cg/box"
    for ctl in cpu memory; do
      cg_sh 'echo "+$1" > "$2/cgroup.subtree_control"' _ "$ctl" "$cg" 2>/dev/null || true
    done
    cg_sh 'echo "$1" > "$2/cpu.weight"' _ 50 "$box_leaf" 2>/dev/null || true
    cg_sh 'echo "$1" > "$2/memory.min"' _ max "$box_leaf" 2>/dev/null || true
  fi
  if cg_sh 'echo $1 > "$2"' _ "$$" "$box_leaf/cgroup.procs" 2>/dev/null; then
    # Two different states, and the difference is what somebody can do about it. In the cgroup
    # WITH a ceiling is the intended one. In the cgroup with NO ceiling means the box is contained
    # — a stop reaches it, the fleet accounts for it — and nothing bounds what it can take, which
    # is a skein-side question about the memory plan. Not in a cgroup at all is the sandbox's
    # answer and needs a different fleet.
    if [ -n "$limits" ]; then
      limits_state="capped $limits"
    else
      limits_state="uncapped no-limit-computed"
      echo "skein: no memory ceiling computed for $box; it runs uncapped" >&2
    fi
  else
    limits_state="uncapped could-not-join-cgroup"
    echo "skein: $box could not join its cgroup; it runs without a memory ceiling" >&2
  fi
else
  # Not fatal: an uncapped box still works, and refusing to start one because the image lacks
  # cgroup delegation would be a worse trade. Loud, though — this is the guard that keeps one
  # box's runaway build from killing every other box in the sandbox.
  echo "skein: no cgroup delegation in this sandbox; $box runs WITHOUT a memory ceiling, so a runaway build in it can take the whole fleet down" >&2
fi
# Recorded in the box's host state directory, where skein reads it (`fleet::limits::ceiling_said`,
# SKEIN-1518 slice 5): the one half of the ceiling skein cannot decide in advance, whether the
# write took. Not under `$root`, which every box writes, so a box cannot make itself read as capped;
# `$state` is bound into a covered box read-only, and its path is the same on the host. Renamed
# over its target like every file this launcher writes (SKEIN-1255).
open_new "$state" limits.state && printf '%s\n' "$limits_state" >&"$new_fd" && land_new =rw || drop_new

# Reported over the channel skein opened, beside the anchor below and for the same reason: this is
# the only moment the answer exists. The namespace is about to be made, and afterwards nothing on
# the host can ask which script made it — so it is said here and recorded in the placement.
printf "SKEIN_LAUNCHER %s\n" "$launcher_revision"
# bwrap is exec'd by `skein box-start --bwrap`, which builds the mount list, puts the wall that keeps
# the box's signals in behind it, and has it run the box's session (`fleet::boxstart::exec_bwrap`,
# `fleet::boxsession`). The same process: the descriptors are still open, and the pid skein started
# is bwrap's. So this file is what a start does to cgroups, and nothing else.
exec "$skein_exec" box-start --bwrap "$box" "$root" "$state" "$pidfile" "$session" \
  -- "$@"

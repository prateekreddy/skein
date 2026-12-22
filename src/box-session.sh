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
# `box_path` below puts the box's own `~/.local/bin` first and the npm prefix
# `/usr/local/share/npm-global/bin` second (`BOX_PATH_HEAD`, src/place/crossing.rs), and that
# prefix's `claude` is the depot's copy at the version skein rolled out (`SKEIN_BOX_VERSIONS`, the
# agent CLI section below; nothing installs one into the sandbox's own prefix since SKEIN-1382). So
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
# <session>, and that tmux server is what holds the namespace open (see "the anchor" below).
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
# today's mounts. One export covers every `sudo`, `python3`, `bwrap` and `tmux` this script runs,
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
  # Make each level, THEN delegate it — a controller can only be handed to a cgroup that exists, and
  # only by a parent that was handed it first. Doing these in the wrong order leaves `containers`
  # there but with no memory controller in it, which is worse than not making it at all: dockerd
  # would place containers in a cgroup that cannot hold a limit.
  for c in "$cgroup_mount/skein" "$cgroup_mount/skein/containers"; do
    sudo -n mkdir -p "$c" 2>/dev/null || return 0
    # `+cpu` too, and it has to be delegated for the same reason the others do: `cpu.weight` on a
    # child only exists if the parent handed the controller down. Best-effort like the rest — a
    # kernel or a sandbox without the controller is a fleet with no CPU shares, not a fleet that
    # will not start.
    sudo -n sh -c 'echo "+memory +pids +cpu" > "$1/cgroup.subtree_control"' _ "$c" 2>/dev/null || true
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
[ -f /etc/systemd/user/docker.service ] && containers_slice=skein.slice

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
      for box_cg in "$cgroup_mount"/skein/*/; do
        [ -d "$box_cg" ] && [ "$box_cg" != "$cgroup_mount/skein/containers/" ] && boxes_found=$(( boxes_found + 1 ))
      done
      [ "$boxes_found" -gt 0 ] || continue
      for box_cg in "$cgroup_mount"/skein/*/; do
        [ -d "$box_cg" ] && [ "$box_cg" != "$cgroup_mount/skein/containers/" ] || continue
        sudo -n sh -c 'echo "$1" > "$2"' _ "$(( mib / boxes_found ))M" "${box_cg}memory.min" 2>/dev/null || true
      done
      continue
    fi
    sudo -n sh -c 'echo "$1" > "$2"' _ "${mib}M" "$dir/memory.min" 2>/dev/null || true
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
    sudo -n sh -c 'echo "$1" > "$2"' _ 50 "$cgroup_mount/skein/containers/cpu.weight" 2>/dev/null || true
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
      sudo -n sh -c 'echo "$1" > "$2"' _ "$value" "$dir/$file" 2>/dev/null || true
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

# --- A visiting box (SKEIN-1742, docs/designs/jobs-on-another-machine.md) --------------------------
#
# A box skein made to run another machine's heavy job: code from another machine, so another repo's
# code, and given nothing of this machine's but its namespace, its cgroup, its own tools area and the
# sandbox's network (it may fetch crates and packages, as any box can). So no agent login (the seed
# of `oauthAccount` and the login's move in `skein box-start` skip it), none of the credential proxy's
# placeholder keys, no MCP gateway, no SSH agent or its gateway and no GitHub secret (skein never
# lets those names in: `place::VISITING_REMOVES`), no peer network
# (neither half of it, below) and no Docker socket (an empty file over it, beside the `/run` cover):
# the owner's answer to question 5, which made "no Docker" an agreed exception to "Docker stays on
# for every box". Its empty store already leaves it no store, no `~/shared` and no repo cache. It is
# never the workshop box, whatever else was set. `tests/fleet_launch/visiting.rs` starts one and
# looks for each of these from inside it.
visiting=""
[ "${SKEIN_BOX_VISITING-}" = "1" ] && visiting=1
unset SKEIN_BOX_VISITING
if [ -n "${visiting-}" ]; then
  SKEIN_BOX_PRIVILEGED=0
fi
[ "$#" -gt 0 ] || { echo "skein: no command to run" >&2; exit 2; }

case "$box" in
  */*|*..*|"") echo "skein: refusing box name: $box" >&2; exit 2 ;;
esac

for p in "$root" "$pidfile" "$state"; do
  case "$p" in
    /tmp/*|"$HOME"/*)
      echo "skein: $p is under a path this box binds over; it would be unreadable from outside" >&2
      exit 2 ;;
    /*) ;;
    *) echo "skein: $p must be an absolute path" >&2; exit 2 ;;
  esac
done

command -v bwrap >/dev/null 2>&1 || { echo "skein: bwrap is not installed in this sandbox" >&2; exit 3; }
command -v tmux  >/dev/null 2>&1 || { echo "skein: tmux is not installed in this sandbox" >&2; exit 3; }

home="$root/home"
tmp="$root/tmp"
tree="$root/tree"
# The socket sits in the box root rather than in /tmp: /tmp is bound over, so a socket there would be
# invisible outside, and skein wants to list and attach to boxes from the sandbox without entering
# every namespace first. Same path inside and out.
sock="$root/session.sock"

mkdir -p "$root" "$tree" "$(dirname "$pidfile")" || exit 1

# --- the box's own directories are the box's own directories (SKEIN-1254) ------------------------
#
# Everything under `$root` is writable from inside the box (`--bind "$root" "$root"` below), and
# this script runs at FLEET scope, where every other box's files and the fleet's own are whole. So
# a name under `$root` is only a claim about where something is, made by the box: between one start
# and the next it can become a link to anywhere this uid can reach. Two things here would then act
# on the far end of it. bwrap resolves a bind source out here, so `--bind "$home" "$HOME"` would
# mount whatever `home` points at as the box's HOME (and `tmp`, `vartmp`, `.local/state` likewise);
# and every file the launcher writes below would land wherever its directory points.
#
# So each directory the launcher binds from or writes into is checked before anything uses it: a
# real directory, not a link, owned by this uid. A start that fails it is refused, naming the path,
# rather than repaired: nothing can know whether the real directory was moved aside or never
# existed, and guessing wrong either loses the box's login or mounts the wrong thing.
#
# A check on a name is only as good as the moment it was made, and a box's processes need not stop
# when the box does: nothing here unshares the pid namespace, so a `setsid` or `nohup` from inside
# the box outlives its restart and can swap a checked directory for a link between the check and
# the use. So the check is an open, and the descriptor that opened is what everything after uses: a
# write through `/proc/$$/fd/<n>/<file>`, a bind through `bwrap --bind-fd`. Whatever is at the name
# afterwards is no longer asked (SKEIN-1287). The box's own directories, its tools area and
# `~/.skein-bin` are opened and checked by `skein box-start` before this script runs (below).
# --- The box's own directories, made, checked and held by `skein box-start` (SKEIN-1518, slice 9) --
#
# This script is not the start's first program: skein runs `skein box-start --launch`, which makes
# each of the box's own directories and checks it by opening it, `openat` from the one above with
# `O_NOFOLLOW`, so a link at any of the names is refused before anything is written through it, and
# asks the descriptor whether it is a directory of this uid's. It writes the home's files through
# those descriptors: the seed (`fleet::boxstart::SEED_PATHS`), a new box's empty `.claude` and the
# `oauthAccount` its login belongs to, the login's move in the one direction that cannot be poisoned
# (`fleet::boxstart::sync_login`), the onboarding flag, the tree's trust, `crossSessionInbound` and
# the telemetry setting. It holds the repo's tools area and skein's `~/.skein-bin` the same way. Then
# it execs this script, in the same process, with every one of those descriptors still open and
# their numbers in `SKEIN_BOX_HELD`. Each reason is beside its code in `src/fleet/boxstart.rs`.
#
# So nothing below opens one of these directories by name: `/proc/$$/fd/<n>` is the directory that
# was checked, and bwrap binds it with `--bind-fd`. Whatever a box process left at the name since,
# a link included, is never asked (SKEIN-1287). A start that did not come through `box-start` has
# no such descriptors and is refused: its home would go unchecked and its login unshared.
home_at="" tmp_at="" state_at="" bin_at="" vartmp_at="" tools_at="" skeinbin_at=""
for held_pair in ${SKEIN_BOX_HELD-}; do
  held_fd="${held_pair#*=}"
  case "$held_fd" in "" | *[!0-9]*) continue ;; esac
  [ -d "/proc/$$/fd/$held_fd" ] || continue
  case "${held_pair%%=*}" in
    home | tmp | state | bin | vartmp | tools | skeinbin)
      printf -v "${held_pair%%=*}_at" '/proc/%s/fd/%s' "$$" "$held_fd" ;;
  esac
done
unset held_pair held_fd SKEIN_BOX_HELD
if [ -z "$home_at" ] || [ -z "$tmp_at" ] || [ -z "$state_at" ] || [ -z "$bin_at" ]; then
  echo "skein: $box cannot start: it was not started through \`skein box-start\`, which makes and \
checks the box's own directories, so there is nothing here to bind its home from. Starting it from \
the cockpit or with skein does that." >&2
  exit 1
fi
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
# 0700: this holds the box's tracker token and its agent credentials. Other boxes here are not a
# security boundary, but they are not entitled to read them by accident either.
chmod 700 "$home_at" "$tmp_at" 2>/dev/null || true

# Private by DEFAULT, with a short list of deliberate escapes.
#
# The earlier shape was the other way round — share $HOME, bind over the paths known to matter — and
# that is unsafe for a reason no list can fix: an agent harness keeps state wherever it likes, and
# anything unanticipated was silently SHARED, so two boxes corrupt each other quietly. This way
# round, something unanticipated is merely private: it costs a re-download, not an identity two
# boxes both claim work under.
#
# (A copy-on-write overlay is the honest version of this, and half of it is available here. The
# paragraph that used to sit on this line said it was unavailable outright — "the sandbox root is
# ITSELF overlayfs, and overlayfs refuses an overlayfs upperdir" — which is true of the UPPER layer
# and was read as true of the mechanism. Re-measured on this substrate, bwrap 0.11.1:
#
#     $ bwrap --dev-bind / / --overlay-src LOWER --tmp-overlay DEST -- \
#         sh -c 'echo x > DEST/bin/probe && echo wrote'
#     wrote                                        # and LOWER/bin/probe does not exist outside
#     $ bwrap --dev-bind / / --overlay-src LOWER --overlay /boxes/u/upper /boxes/u/work DEST -- true
#     bwrap: Can't make overlay mount on ... upperdir=/oldroot/boxes/u/upper ...: Invalid argument
#
# The lower layer may live anywhere; the upper layer may not live on overlayfs, and every writable
# filesystem here except tmpfs IS overlayfs — `stat -f -c %T` answers `overlayfs` for /, /boxes,
# /var/tmp and /tmp alike. The one virtiofs mount accepts the upperdir, mounts, and then refuses
# every write with EROFS, which is worse than refusing to mount. So `--tmp-overlay` is what is
# left: bwrap makes the upper layer as a tmpfs INSIDE the namespace, which makes it private to the
# box by construction and gives it exactly the box's lifetime.)
#
# Seeded into the box on first start by `skein box-start` and diverging from there: the person's
# shell and git setup (`fleet::boxstart::SEED_PATHS`). Claude Code's two are not on the list, and the
# next two paragraphs say what reaches a new box from them instead.
#
# **`.claude` and `.claude.json` used to be copied whole, and they were removed on purpose**
# (SKEIN-1235; the owner, 2026-09-29: "Not just login but whatever default stuff added to boxes").
# The sandbox's home is the privileged box's own, so the copy gave every new box that box's state:
# its conversation history and sessions, the auto-memory under `projects/<tree-slug>/` for every tree
# path it had worked in, its plugin installs and skein's markers about them, its own settings and
# personal instructions, and in `.claude.json` its per-project records, device ids and tips. A new
# box that reused an old tree path started with that path's memory. It also started believing its
# sync-plugin question was settled, because the marker `sync-install.sh` keeps beside the plugin
# arrived by copy (SKEIN-1233, one level up). So a new box's Claude Code home now holds what skein
# gives every box and nothing else:
#
#   * the login, `.claude/.credentials.json`: the login keys only, by `fleet::boxstart::sync_login`,
#     which creates the file in a box that has none. The file's `mcpOAuth` grants are per
#     repo and stay where they are, as the login's move has always left them.
#   * the account that login belongs to, `oauthAccount` in `.claude.json`, just after the seed.
#     Claude Code writes it at the same `/login` that writes the credential, so it is part of the
#     login rather than the privileged box's state. The only key copied from that file.
#   * `hasCompletedOnboarding` and the tree's workspace trust in `.claude.json`, `crossSessionInbound`
#     and the telemetry-plugin default in `.claude/settings.json` — all written by `skein box-start`, every start.
#   * the tracker's `SYNC_MCP_URL` in `.claude/settings.json` (`sync-install.sh`), skein's block in
#     `.claude/CLAUDE.md` (the kit's `agent-guide.sh`), and the memory link under `projects/` into the
#     repo's store (`sandbox-bootstrap.sh`) — each written inside the box, by the kit as it starts or
#     by skein's SessionStart hook.
#
# The status line, the hooks and the repo's skills are not in the home at all: they are in the
# tree's `.claude`, from the kit and the plugin. Nothing else under the sandbox's `~/.claude` is
# skein's to hand out. Existing boxes keep everything they have.
#
# **`.local/state` used to be seeded too, and it was removed on purpose** (SKEIN-1234; the owner
# chose "stop copying it", 2026-09-29). It was added so that the boxes SKEIN-963 moved off a shared
# `~/.local` kept the work-tracker stamps they already had. That was needed only once: every start
# since makes the box's own `~/.local/state` (made by `skein box-start`, bound by
# `fleet::binds::own_binds`), so a box that has started once never takes the seed again. After
# that the copy reached only brand-new boxes, and there it did harm. The sandbox's `~/.local/state` belongs to the privileged box, about 660
# files, including a `sync-<slug>.done` for every tree path any box has used. A new box that reused
# an old box's name, and therefore its tree path, arrived "already set up": `sync-install.sh` stopped
# at that stamp before writing its gateway URL or its CLAUDE.md block. SKEIN-1233 was the same leak
# through the plugin marker. So a new box's `~/.local/state` now starts empty and holds only what
# that box writes. Existing boxes keep what they have.
# None of the box's mount list is built here. `skein box-start --bwrap`, which this file runs last in
# place of bwrap, builds all of it (`fleet::boxstart::exec_bwrap`, SKEIN-1518 slice 9 step 4), and
# the reasons for each part are beside it in `fleet::binds`: the box's own directories, the `sudo`
# shim, the walls, what the repo and the fleet give, and the `gh`, `git` and `docker` it runs.

# Starting a box is not the same as adding a session to one. This creates the namespace, so running
# it twice would build a SECOND namespace and server for the same box: the new server takes over the
# socket, the anchor pid moves to it, and the first namespace is stranded with no way left to address
# it. So the test is whether ANY server answers, not whether this session exists — a later runtime
# adds `skein-agent-<runtime>` through the running server, which places it in the namespace for free.
if tmux -S "$sock" ls >/dev/null 2>&1; then
  echo "skein: box $box is already running; add a session with: tmux -S $sock new-session -d -s $session …" >&2
  exit 4
fi
# Only now is unlinking safe: kill-server leaves the socket behind, so a socket nothing answers on is
# a dead box's litter. Unlinking one that IS answering is what strands a namespace.
rm -f "$sock"

# Which START this is, for the provisioning handshake. The box's /tmp is $tmp on disk, and a
# restart keeps it — so the `skein-startup.ready` / `skein-startup.failed` markers the kit writes
# there outlive the start that wrote them. Read bare, the previous start's `ready` satisfies the
# next start's setup wait before its provisioning has done anything (a box whose provisioning timed
# out came up "working"), and a leftover `failed` would refuse every later launch until someone
# deleted a file by hand — which is also why the fix is NOT to delete markers here: the id makes a
# stale marker inert without making a persistent one fatal. The kit suffixes its markers with this
# id and the agent launch waits on the suffixed names, so "ready" can only mean ready for THIS
# start. Written fresh on every launch, before anything that could read it: provisioning and the
# setup wait both run inside the namespace this launcher is about to build.
#
# **And written only past the already-running refusal above, never before it** (SKEIN-1221). A
# second launch of a box that is up is turned away there with exit 4, and the box it was turned
# away from goes on running on the start it already has. Written earlier, the refused launch gave
# that running box a new id: its kit's `skein-startup.ready.<old id>` stopped matching, and the
# setup wait (`setup_wait_script` in src/fleet/start.rs, which reads this file) read a working box
# as not ready.
#
# **Every file this launcher writes under `$root` is written beside its target and renamed over it**
# (SKEIN-1255), here and at every other write in this file. The directory is the box's own (checked
# above), but the NAME in it is the box's to choose: a link left at the target would make a plain `>`
# write, and a `chmod` change, whatever the link points at, at fleet scope. A rename replaces the
# link itself, and the temporary is made by `open_new`, which refuses a name that already exists and
# holds what it made open (SKEIN-1287). `chmod =rw` gives the temporary the mode `>` would have: read
# and write for all, less the umask. `mv -T`, because a link to a directory at the target would
# otherwise take the file INTO that directory.
start_id="$(date -u +%Y%m%d%H%M%S)-$$"
open_new "$tmp_at" skein-start-id && printf '%s\n' "$start_id" >&"$new_fd" && land_new =rw || { drop_new; exit 1; }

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
cgroup_root="$cgroup_mount/skein"
cg="$cgroup_root/$box"
limits_state="uncapped no-cgroup-delegation"
# A controller is only available in a child if the PARENT delegates it, so the order is: make the
# parent, delegate, then make the leaf. Processes live only in the leaf — cgroup v2 forbids a
# cgroup having both children and processes.
if [ -z "$cgroup_mount" ]; then
  limits_state="uncapped no-cgroup-root"
  echo "skein: no cgroup root was named (\$SKEIN_CGROUP_ROOT is unset), so $box was given no cgroup and runs WITHOUT a memory ceiling" >&2
elif sudo -n mkdir -p "$cgroup_root" 2>/dev/null \
  && sudo -n sh -c 'echo "+memory +pids" > '"$cgroup_root"'/cgroup.subtree_control' 2>/dev/null \
  && sudo -n mkdir -p "$cg" 2>/dev/null; then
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
      max=*)  sudo -n sh -c 'echo "$1" > "$2"' _ "${kv#max=}"  "$cg/memory.max"  2>/dev/null || true ;;
      high=*) sudo -n sh -c 'echo "$1" > "$2"' _ "${kv#high=}" "$cg/memory.high" 2>/dev/null || true ;;
      pids=*) sudo -n sh -c 'echo "$1" > "$2"' _ "${kv#pids=}" "$cg/pids.max"    2>/dev/null || true ;;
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
  if sudo -n mkdir -p "$cg/box" 2>/dev/null; then
    box_leaf="$cg/box"
    for ctl in cpu memory; do
      sudo -n sh -c 'echo "+$1" > "$2/cgroup.subtree_control"' _ "$ctl" "$cg" 2>/dev/null || true
    done
    sudo -n sh -c 'echo "$1" > "$2/cpu.weight"' _ 50 "$box_leaf" 2>/dev/null || true
    sudo -n sh -c 'echo "$1" > "$2/memory.min"' _ max "$box_leaf" 2>/dev/null || true
  fi
  if sudo -n sh -c 'echo $1 > "$2"' _ "$$" "$box_leaf/cgroup.procs" 2>/dev/null; then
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

# --- The walls: the spec's covers and binds, applied (SKEIN-1518, slices 8 and 9) ---------------
#
# skein decides the cover (`fleet::walls::cover`) and hands it over in `SKEIN_BOX_WALLS`, and
# `skein box-start --bwrap` applies it, after the sudo shim and before the rest: the
# box's drop-boxes, outbox and reports made, each wall's checks asked of the sandbox, and a box
# with no walls, or walls it cannot read, refused (`fleet::binds::wall_binds`). The reasons for
# every wall are beside it in `fleet::walls`; the reasons for the drop-boxes, in `fleet::binds`, with why a box is walled
# off by a mount and not by a uid of its own.

# **What else `skein box-start --bwrap` does as it runs this start's last step** (`fleet::boxstart`):
# it records which store is the box's in its checkout (`record_store`), decides which of the repo's
# caches the box is pointed at (`repo_kinds`), and says the notice of a box that is not covered on
# stderr and in the box's own pane (`pane_words`).

# How the box reaches GitHub is `skein box-start --bwrap`'s too (`fleet::boxgithub`): it sets
# `SKEIN_GIT_TOKENS`, the proxy and CA names and `NO_PROXY` for the box, records its route in
# `$state/ghbroker.route`, wires the credential helper into its gitconfig, and removes `GH_TOKEN` and
# `SSH_AUTH_SOCK` from its environment.

# Who this box is (SKEIN_BOX, SANDBOX_VM_ID, SKEIN_STATE, SKEIN_IN_BOX, CLAUDE_CODE_TMPDIR) is not
# decided here: skein decides it (`BoxSpec::identity_env`, src/fleet/spec.rs, SKEIN-1518) and sets
# it on this launcher's own command line, so it is in this environment from the first line and
# reaches the agent, its hooks and everything they fork through the tmux server below.

# Reported over the channel skein opened, beside the anchor below and for the same reason: this is
# the only moment the answer exists. The namespace is about to be made, and afterwards nothing on
# the host can ask which script made it — so it is said here and recorded in the placement.
printf "SKEIN_LAUNCHER %s\n" "$launcher_revision"
# bwrap is exec'd by `skein box-start --bwrap`, which builds the mount list, puts the wall that keeps
# the box's signals in behind it, and has it run the box's session (`fleet::boxstart::exec_bwrap`,
# `fleet::boxsession`). The same process: the descriptors are still open, and the pid skein started
# is bwrap's.
exec "$skein_exec" box-start --bwrap "$box" "$root" "$state" "$pidfile" "$session" \
  "${tmp_at##*/}" "${home_at##*/}" "${state_at##*/}" "${vartmp_at##*/}" "${bin_at##*/}" \
  "${tools_at##*/}" "${skeinbin_at##*/}" \
  -- "$@"

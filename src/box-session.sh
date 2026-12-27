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

# --- The box's cgroup and the fleet's ceilings are `skein box-cgroup`'s (SKEIN-1518) --------------
#
# `fleet::boxcgroup` makes the box's cgroup and its leaf, writes the fleet's shared ceilings and the
# boxes' floors and the box's own limits, and moves this shell into the leaf, below, so the tmux
# server, the agent and every compiler it forks are inside the ceiling. What skein named for it is
# kept here and out of the environment, so no box sees it: the cgroup tree (`SKEIN_CGROUP_ROOT`, no
# default, SKEIN-1842), where under it the boxes are (`SKEIN_BOXES_CGROUP`, SKEIN-2020) and the
# floors (`SKEIN_FLEET_GUARANTEES`). The ceilings (`SKEIN_FLEET_LIMITS`) are read with the
# positionals.
box_cgroup_env=(
  "SKEIN_CGROUP_ROOT=${SKEIN_CGROUP_ROOT-}"
  "SKEIN_BOXES_CGROUP=${SKEIN_BOXES_CGROUP-}"
  "SKEIN_FLEET_GUARANTEES=${SKEIN_FLEET_GUARANTEES-}"
)
unset SKEIN_CGROUP_ROOT SKEIN_BOXES_CGROUP SKEIN_FLEET_GUARANTEES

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
# What this file runs last, which runs bwrap: the `skein` that held those descriptors.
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
# nothing having died. So `skein/containers` weighs half a box (see `fleet::boxcgroup`), which
# costs nothing while the machine is quiet and decides who yields when it is not.
#
# **Made whether or not there is a ceiling to write into it.** The cgroup does two jobs and only one
# of them is the ceiling: it is also the box's identity as a *set of processes*, which is what
# `cgroup.kill` needs at stop and what the fleet's accounting is built on. Gating the whole block on
# `$limits` gave a box with no computed limit neither — so the box that most needed containing was
# the one with none, and `2>/dev/null || true` on the kill made that silent.
#
# `skein box-cgroup` does it all and prints what `limits.state` records; a verb that did not run
# at all leaves the box uncapped and says so, as a box that could not join its cgroup always has.
# What it says on the way it says on stderr, as these lines did.
limits_state=$(env "${box_cgroup_env[@]}" "SKEIN_FLEET_LIMITS=$fleet_limits" \
  "$skein_exec" box-cgroup "$box" "$$" "$limits") && [ -n "$limits_state" ] || {
  limits_state="uncapped could-not-join-cgroup"
  # Marked as a notice, which a start that fails is not explained by (NOTICE_MARK in place/run.rs).
  echo "skein-notice: skein: $box could not join its cgroup; it runs without a memory ceiling" >&2
}
unset box_cgroup_env
open_new "$state" limits.state && printf '%s\n' "$limits_state" >&"$new_fd" && land_new =rw || drop_new

# Reported over the channel skein opened, beside the anchor below and for the same reason: this is
# the only moment the answer exists. The namespace is about to be made, and afterwards nothing on
# the host can ask which script made it — so it is said here and recorded in the placement.
printf "SKEIN_LAUNCHER %s\n" "$launcher_revision"
# bwrap is run by `skein box-start --bwrap`, which builds the mount list, puts the wall that keeps
# the box's signals in behind it, and has it run the box's session (`fleet::boxstart::exec_bwrap`,
# `fleet::boxsession`). The same process as this one: the descriptors are still open, and it waits for
# bwrap. So this file is what a start does to cgroups, and nothing else.
exec "$skein_exec" box-start --bwrap "$box" "$root" "$state" "$pidfile" "$session" \
  -- "$@"

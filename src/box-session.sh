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
# (`merge_login` below).
#
# The `claude` a box runs is the first file of that name on the box's PATH (`src/agentpath.rs`).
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
# person's shell and git setup are seeded from the sandbox's copy on first start (`seed_paths`), and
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
# What it replaces: the PATH inherited from the fleet agent, which is a login shell's. On this
# substrate that begins `~/.local/bin:/usr/local/share/npm-global/bin:…`, and both of those are
# uid 1000 — the same uid every box runs as. `.local` was bound read-WRITE into every one of them
# when this was written, so that eleven boxes shared one toolchain instead of paying for it each,
# and a box that dropped a `sudo`, a `jq`, a `python3` or a `bwrap` into `~/.local/bin` had it run
# here, at fleet scope, with the real one still sitting behind it on the path. Nothing about that
# needed an exploit: it was a file copy into a directory the box already wrote.
#
# `.local` is a copy-on-write overlay per box now and `/usr/local/share/npm-global` is read-only in
# a box (`overlay_paths` below, SKEIN-963/968), so neither half of that sentence is still live —
# and this export stays exactly as it is, because the reason it exists is that a fleet-scope script
# must not resolve its commands through anything a box can reach, and "cannot today" is a weaker
# claim than "does not, by construction".
#
# The narrow fix — resolving one binary against a fixed PATH — was already here, for `tmux`, and
# the seventeen `sudo` calls, the two `python3` calls and the `bwrap` below went on resolving through
# the inherited one. A single export is the only spelling that covers the ones nobody thought of,
# including the ones a later edit adds.
#
# It DOES reach inside a box, so the box's own PATH is decided here as well.
#
# This paragraph used to say the opposite: that the `bash -lc` under `exec bwrap` at the end of this
# file "rebuilds PATH from the profile exactly as before", and that a fixed PATH here therefore
# could not reach a box. Every clause of that is false on this substrate, and the measurement is
# here instead of the belief:
#
#   $ ls ~/.profile ~/.bash_profile ~/.bash_login      # in the sandbox, and in every box
#   (nothing: no box's private home under the fleet root has one, and nor does the sandbox's)
#   $ grep -rn PATH /etc/profile /etc/profile.d/
#   (nothing)
#   $ env PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
#       bash -lc 'echo $PATH; command -v claude'
#   /usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
#   /usr/local/bin/claude
#
# An `export` is inherited by that child like any other variable, a login shell rebuilds nothing,
# and a box runs on the PATH it was handed. So the belief was not a harmless simplification: left
# alone it hands every agent session the fixed six, with no `~/.local/bin` in it, which is the very
# thing the old paragraph said must not happen. The `claude` a box ran would be the substrate's
# copy rather than the one the fleet installs and shares. It never bit only because the sandbox was
# carrying an older copy of this file with no `export PATH=` line at all, so the next install of the
# launcher is what would have exposed it (SKEIN-851). `Place::wrap` in `src/place/argv.rs` reached
# the same conclusion one file over, for a crossing, by the same route (SKEIN-832).
#
# `box_path` below is what the session gets instead: the box's own `~/.local/bin`, then the shared
# npm prefix, then exactly the six above. Three things about it are deliberate.
#
#   * It is DERIVED rather than spelled. Its tail is `$PATH` — the line right above it — so the
#     fixed six is written once and both PATHs move together. Its head is `$HOME`, which is also
#     what the box's private home is bound over (`binds=(--bind "$home" "$HOME")` further down), so
#     `$HOME` names the same directory inside the namespace and outside it. An empty `$HOME` is
#     already refused before any of this runs: the `case` that rejects a box root under `"$HOME"/*`
#     collapses to `/*` and turns every absolute path away.
#   * It is the same string a CROSSING carries, and that is not a coincidence to be trusted.
#     `Place::wrap` builds `{home}/.local/bin:/usr/local/share/npm-global/bin:{FLEET_PATH}` from the
#     placement record's `home`, which `fleet::sandbox_home` reads out of this same sandbox's
#     `$HOME`. Two producers, one value — so a box would resolve one agent when skein enters it and
#     another when it starts itself if they ever disagreed.
#     `tests/isolation_bwrap/path.rs::a_box_session_and_a_crossing_into_it_agree_on_the_boxs_path`
#     measures both and fails on the difference.
#   * It is exported INSIDE the block `bwrap` runs, not here and not through `--setenv`. That block
#     was a login shell, and the export was placed after the profile it sourced so that no profile
#     could undo it. It sources no profile at all now (SKEIN-1492, at the foot of this file), so
#     nothing a box writes runs before the export or before the box's tmux server starts. Exporting
#     it here would be worse than useless: it would put a box-writable directory in front of
#     `bwrap` itself, which is the whole of ISO-1.
#
# That export stopped SKEIN's own scripts being one of the things a box can decide. `overlay_paths`
# and the `--ro-bind` beside it finish the other half: neither entry of `box_path` is writable from
# inside a box any more, so the agent one box runs is no longer a file another box can replace.
# Boxes remain one trust domain for their STATE — §9.2 says so and it is still true — but the
# domain's membership is no longer writable from inside it (SKEIN-963, SKEIN-968).
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
# The third entry is the repo's tools area, bound at `~/.repo-tools` in every box of the repo (SKEIN-1431):
# what an agent installs there lasts and reaches the repo's other boxes. It is AFTER the fleet's npm
# prefix because the agent CLIs are skein's, not the repo's: an `npm i -g` of claude into the area
# must not shadow the fleet's for every box of the repo. The fourth is `~/.cargo/bin`, where the
# fleet's shared Rust toolchain is bound read-only (SKEIN-1337). The fifth is `~/.skein-bin`, skein's
# own commands for every agent, bound read-only below (SKEIN-1436). Ahead of the fixed
# six, which end it.
box_path="$HOME/.local/bin:/usr/local/share/npm-global/bin:$HOME/.repo-tools/tools/bin:$HOME/.cargo/bin:$HOME/.skein-bin:$PATH"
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
# Read here, before the environment filter further down removes the name, into a variable that is
# not exported, so no box sees it.
cgroup_mount="${SKEIN_CGROUP_ROOT-}"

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

  # What a container is worth against a box when both want the machine (architecture §9.5).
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

# A FILE THE HOST REPLACES CAN BRIEFLY LOOK MISSING (SKEIN-1553). The state and the request queues
# live on the virtiofs share, where a file being replaced by rename can fail to open for a moment
# (spike 6: 5 in 24,653 opens). A scan that takes that miss as final skips a live request and files
# a duplicate, or reads a live grant as ended. So these look once more, 10 ms later, before they
# believe a file is not there. A file that is really absent costs one more look.
settled_file() { [ -f "$1" ] || { sleep 0.01; [ -f "$1" ]; }; }
settled_exists() { [ -e "$1" ] || { sleep 0.01; [ -e "$1" ]; }; }
settled_jq() { jq -r "$1" "$2" 2>/dev/null || { sleep 0.01; jq -r "$1" "$2" 2>/dev/null; }; }

# Can a request be written here at all: is there a `jq`, and does it RUN? Says which, and why, and
# fails, for the two filing paths below to return 4 on.
#
# Found is not runnable (SKEIN-1903). A `jq` that `command -v` finds and the kernel will not execute
# (a mode-644 file, a binary for another architecture, a wrapper whose interpreter is gone) used to
# pass the first question and fail at the write, whose stderr went to /dev/null, so the launcher
# returned 4 having said nothing and the sudo shim told the agent it "could NOT file the request"
# with no cause at all. What the failed run said is the cause, so it is what gets printed.
jq_will_run() {
  if ! command -v jq >/dev/null 2>&1; then
    echo "skein: jq is missing here, so the request could not be recorded." >&2
    return 1
  fi
  local said rc=0
  said="$(jq -n 1 2>&1 >/dev/null)" || rc=$?
  [ "$rc" -eq 0 ] && return 0
  printf 'skein: jq is found here (%s) but will not run (exit %s: %s), so the request could not be recorded.\n' \
    "$(command -v jq)" "$rc" "${said:-it said nothing}" >&2
  return 1
}

# Where a box files a request for a system package, and where the host reads it back.
#
# The fleet root rather than the shared `.claude` store, and that distinction is the whole point: the
# store is per-repo, while one sandbox holds boxes from several repos and a system package changes
# the toolchain under every one of them. Filing a fleet-wide decision in a per-repo queue would scope
# it to whichever repo happened to ask first, and hide it from the boxes it also affects.
substrate_dir() {
  printf '%s/.skein/substrate' "${SKEIN_FLEET_ROOT:-/boxes}"
}

# Is this a box name, or something that would leave the queue when spelled as a directory?
#
# A request is filed at `<queue>/requests/<box>/<id>.json`, so the box name is a path component
# before it is anything else. Nothing here is a trust check — a box can put any name in this
# variable, and the whole design of the per-box drop-box is that the *mount* answers rather than the
# name. This only stops a traversal turning a refused ask into a write somewhere else, and gives a
# box a sentence about what went wrong instead of an EROFS from a path it did not mean to name.
valid_box() {
  case "$1" in
    "" | -* | *..* | */* | *[!A-Za-z0-9._-]*) return 1 ;;
  esac
  return 0
}

# Is this a name apt or npm could actually be asked for?
#
# This is the boundary that has to hold, not a politeness check. Everything filed here is eventually
# spliced into a `sudo apt-get install` that runs as ROOT in the sandbox, so a name shaped like an
# option or a path traversal must never reach the queue — approving a request must not be a way to
# get an argument of your choosing onto a privileged command line.
#
# `valid_package <kind> <name>`, and the same rule as the host's `package_is_nameable` in
# src/substrate.rs, per kind (SKEIN-1285). It used to admit `/` and `@` anywhere for both kinds,
# which the host refuses, so `./x.deb` or `a/b` was filed and then sat pending as a name nobody
# could approve. `/` is legitimate in one place only, an npm scope: `@scope/name`.
valid_package() {
  local name="$2" scope
  case "$name" in
    "" | -* | .* | *..*) return 1 ;; # empty, shaped like a flag, a hidden or relative path, a climb
  esac
  # A browser for the fleet's store (SKEIN-1341): `<browser>@1.<minor>.<patch>`, the host's
  # `fleet::browsers::want_is_nameable`, which checks it again before anything is fetched.
  if [ "$1" = playwright ]; then
    case "${name%%@*}" in chromium | chromium-headless-shell | firefox | webkit | ffmpeg) ;; *) return 1 ;; esac
    [[ "${name#*@}" =~ ^1\.(2[0-9]|[3-9][0-9]|[1-9][0-9]{2,3})\.(0|[1-9][0-9]{0,3})$ ]]
    return
  fi
  if [ "$1" = npm ] && [ "${name#@}" != "$name" ]; then
    scope="${name#@}"
    case "$scope" in */*) ;; *) return 1 ;; esac
    package_body "${scope%%/*}" && package_body "${scope#*/}"
    return
  fi
  package_body "$name"
}
package_body() {
  case "$1" in
    "" | *[!A-Za-z0-9._+-]*) return 1 ;;
  esac
  return 0
}

# The id of the request a filing call made or found, for the caller that names a file descriptor
# for it in `$SKEIN_REQUEST_ID_FD`: `skein-mcp`'s request tools (SKEIN-1517). They used to find the
# id by matching this script's own sentence, so rewording the sentence would have made every request
# read as not recorded. The sentence is for the agent; the id goes here, and nowhere else is it read.
# Without the variable, as from the shims, this does nothing.
tell_request_id() {
  case "${SKEIN_REQUEST_ID_FD-}" in '' | *[!0-9]*) return 0 ;; esac
  { printf '%s\n' "$1" >&"$SKEIN_REQUEST_ID_FD"; } 2>/dev/null || true
}

# `--request-package <box> <argv…>`: file what a box asked `sudo` to install.
#
# The parsing lives here rather than in the shim it is called from because a shim generated into a
# box's private namespace has nowhere to be tested from, and this is argument handling that ends at
# a root install — exactly the code that should not be written blind. `tests/substrate_request.rs`
# drives this entry point directly.
#
# Exit codes are the shim's whole vocabulary: 0 filed, 2 "not an install command, say the usual
# thing", 3 refused. Anything else is this script failing, which the shim also treats as 2.
request_package() {
  # **Neither of these is evidence, and the queue no longer asks them to be.** This line used to
  # prefer `$SKEIN_BOX` and say it "cannot be argued with"; it is an environment variable of a
  # process the box owns, so `SKEIN_BOX=other-box sudo apt-get install x` filed under `other-box`.
  # What answers "which box is this" is the *directory the file lands in*: the launcher creates
  # `outbox/<box>/` outside the namespace and binds that one read-write, so a name that is not
  # this box's names a path this box cannot write, and the ask fails with the "could not be
  # recorded" message rather than arriving under somebody else's name. The host takes the box from
  # the path, and an envelope has no box field at all (`substrate::request_of`).
  #
  # Argument 1 first, because it is the better *hint* of the two: the sudo shim bakes it in at
  # generation time, outside the namespace, from the launcher's own argv. `$SKEIN_BOX` is the
  # fallback for a call typed by hand inside a box, where the attach shell has it and the caller
  # would otherwise have to know its own name.
  local box="${1:-${SKEIN_BOX:-}}" tool="" verb="" kind="" arg why=""
  shift
  # `--why <text>`: what the box wants it for, from the `skein_request_package` tool (SKEIN-1061).
  # First and only first, so it is never mistaken for one of sudo's own options below. The sudo shim
  # never passes it, and a request without one is filed exactly as before. One line, because the card
  # shows it as one: the tool refuses anything else, and a line break typed here by hand is folded
  # into a space rather than refused, so this path says nothing it was not already saying.
  if [ "${1-}" = "--why" ]; then
    why="${2-}"
    shift 2 2>/dev/null || shift $#
    why="${why//[$'\r\n']/ }"
  fi
  # sudo's own options are not the command's. Everything up to the first bare word belongs to sudo.
  while [ $# -gt 0 ]; do
    case "$1" in -*) shift ;; *) break ;; esac
  done
  tool="${1-}"
  [ $# -gt 0 ] && shift
  case "$tool" in
    apt | apt-get) kind=apt ;;
    npm) kind=npm ;;
    playwright) kind=playwright ;;
    *) return 2 ;;
  esac
  while [ $# -gt 0 ]; do
    case "$1" in -*) shift ;; *) verb="$1"; shift; break ;; esac
  done
  case "$kind/$verb" in
    apt/install | npm/install | npm/i | npm/add | playwright/install) ;;
    *) return 2 ;;
  esac

  local -a packages=()
  for arg in "$@"; do
    case "$arg" in -*) continue ;; esac
    if ! valid_package "$kind" "$arg"; then
      echo "skein: '$arg' is not a package name that can be asked for" >&2
      return 3
    fi
    packages+=("$arg")
  done
  [ "${#packages[@]}" -gt 0 ] || return 2
  if [ "$kind" = playwright ] && [ "${#packages[@]}" -ne 1 ]; then
    echo "skein: ask for one browser at a time, like chromium@1.56.1" >&2
    return 3
  fi

  # 4 is "could not file", and the caller must not tell anyone to try again — see the shim.
  jq_will_run || return 4

  if ! valid_box "$box"; then
    echo "skein: '$box' is not a box name, so there is no queue to file this in." >&2
    return 4
  fi
  # **This box's own outbox** (SKEIN-1517, slice 7 of docs/designs/one-outbox.md). The launcher
  # covers every box's outbox with a read-only tmpfs and binds this box's alone back writable, so
  # where the file lands is the box's identity, and a request filed under another box's name is a
  # write that fails rather than an impersonation that succeeds. An outbox that is there and cannot
  # be written is refused, never passed over for the old drop-box.
  #
  # A box started before it had an outbox has no such directory, and files in its old package
  # drop-box, `requests/<box>/`, which skein moves into its outbox (`substrate::carry_old_requests`).
  local outbox queue dir want old=""
  outbox="${SKEIN_FLEET_ROOT:-/boxes}/.skein/outbox/$box"
  queue="$(substrate_dir)/requests"
  if [ -d "$outbox" ]; then
    dir="$outbox"
  else
    dir="$queue/$box"
    old=1
  fi
  # Writability is asked as well as creation, and that is not belt-and-braces: `mkdir -p` succeeds
  # on a directory that already exists whatever the mount says, so a box naming a NEIGHBOUR's
  # directory got past it and failed two lines later with `mktemp: Permission denied`. Refusing
  # here is what turns that into the sentence the shim's "could NOT file" advice is written against.
  if { [ -n "$old" ] && ! mkdir -p "$dir" 2>/dev/null; } || [ ! -w "$dir" ]; then
    echo "skein: the request could not be recorded — $dir is not writable from inside a box." >&2
    return 4
  fi
  # The identity of a request is what it would install, so the same ask twice from this box is one
  # decision to make rather than a queue that grows every time a stuck agent retries. Sorted, so
  # argument order is not part of that identity. The same ask from another box is the host's to
  # merge (`substrate::merged_cards`): a box no longer reads any other box's requests.
  want="$kind $(printf '%s\n' "${packages[@]}" | LC_ALL=C sort -u | tr '\n' ' ')"

  # **Only this box's own requests, and only skein's answers to them.** A request is still open
  # while skein has not answered it, or has answered `received` or `granted`; once it is
  # installed, not installed, denied, withdrawn, superseded or refused, the same ask files again.
  # The answer is the file skein writes in this box's read-only inbox, named
  # `answer.package.<id>.<state>.json` (`mailbox::write_answer`), never a field of the request: a
  # box writes its own request, and the inbox it cannot. With no inbox to read, nothing is
  # collapsed, so a box is never told "already asked" about an ask skein may have answered.
  local f id state existing open
  for f in "$dir"/*.json; do
    settled_file "$f" || continue
    existing="$(settled_jq 'if .schema then (if .kind == "package" then (.body.manager // "") + " " + ((.body.packages // []) | sort | unique | join(" ")) + " " else "" end) else (.kind // "") + " " + ((.packages // []) | sort | unique | join(" ")) + " " end' "$f")" || continue
    [ "$existing" = "$want" ] || continue
    id="${f##*/}"
    id="${id%.json}"
    open="$(package_answer "$id")" || continue
    printf 'skein: already asked for (%s) — request %s is %s.\n' \
      "${packages[*]}" "$id" "$open"
    tell_request_id "$id"
    return 0
  done

  # One browser request at a time per box (SKEIN-1341): skein fetches them without the owner, so
  # this is what keeps one box from queueing the whole of Playwright's history. The host takes one
  # per box per pass as well, for a box that writes its outbox without coming through here.
  if [ "$kind" = playwright ]; then
    for f in "$dir"/*.json; do
      settled_file "$f" || continue
      [ "$(settled_jq 'if .schema then (if .kind == "package" then .body.manager // "" else "" end) else .kind // "" end' "$f")" = playwright ] || continue
      id="${f##*/}"
      id="${id%.json}"
      package_answer "$id" >/dev/null || continue
      printf 'skein: this box already has a browser request waiting (%s). Ask again once it is answered.\n' \
        "$id" >&2
      return 3
    done
  fi

  local tmp
  if [ -n "$old" ]; then
    id="$(date -u +%Y%m%d-%H%M%S)-$$"
  else
    id="p-$(od -An -N4 -tx1 /dev/urandom 2>/dev/null | tr -d ' \n')"
    [ "${#id}" = 10 ] || id="p-$(date -u +%H%M%S)$$"
  fi
  tmp="$(mktemp "$dir/.tmp.XXXXXX")" || return 4
  # `--args` puts the packages in as a JSON array of strings rather than a string that has to be
  # split again later. Nothing downstream re-parses this, which is the point.
  local said asked rc=0
  asked="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  if [ -n "$old" ]; then
    said="$(jq -n --arg id "$id" --arg box "$box" --arg kind "$kind" --arg why "$why" \
       --arg asked "$asked" \
       '{id:$id, box:$box, kind:$kind, packages:$ARGS.positional, why:$why, asked:$asked}' \
       --args "${packages[@]}" 2>&1 >"$tmp")" || rc=$?
  else
    # The envelope of §2.2: the box's clock in `at`, trusted for nothing.
    said="$(jq -n --arg id "$id" --arg manager "$kind" --arg why "$why" --arg at "$asked" \
       '{schema:1, id:$id, kind:"package", at:$at,
         body:{manager:$manager, packages:$ARGS.positional, why:$why}}' \
       --args "${packages[@]}" 2>&1 >"$tmp")" || rc=$?
  fi
  if [ "$rc" -ne 0 ]; then
    rm -f "$tmp"
    echo "skein: the request could not be recorded — jq could not write it: ${said:-it said nothing}" >&2
    return 4
  fi
  # Named only once it is complete: skein reads this directory, and a half-written request would be
  # refused rather than arrive a moment later. A name starting with a dot is one skein never reads.
  if ! said="$(mv -f "$tmp" "$dir/$id.json" 2>&1)"; then
    rm -f "$tmp"
    echo "skein: the request could not be recorded — it could not be put in place: ${said:-mv said nothing}" >&2
    return 4
  fi
  chmod 644 "$dir/$id.json" 2>/dev/null || true

  if [ "$kind" = playwright ]; then
    printf 'skein: asked the fleet for %s. Request %s is pending.\n' "${packages[*]}" "$id"
    tell_request_id "$id"
    printf 'skein: skein fetches it for every box, with no approval needed. Until then, npx playwright install still downloads it for this box alone.\n'
    return 0
  fi
  printf 'skein: asked the fleet for %s (%s). Request %s is pending approval.\n' \
    "$kind" "${packages[*]}" "$id"
  printf 'skein: it installs for every box once approved in the cockpit; nothing is installed yet.\n'
  tell_request_id "$id"
  return 0
}

# What skein last answered this box's request `<id>` in queue `<queue>` (`package` or `write`),
# printed, when that leaves it open: no answer yet (`waiting`), `received` or `granted`. Fails when
# skein has closed it, and when there is no inbox to read, so the caller files afresh rather than
# collapse onto an ask nobody can see. The state is the answer's file name in the box's read-only
# inbox (`mailbox::write_answer`), one file per request; nothing the box wrote is read.
request_answer() {
  local inbox="${SKEIN_STATE:-}/inbox" a state=waiting
  [ -n "${SKEIN_STATE:-}" ] && [ -d "$inbox" ] && [ -r "$inbox" ] || return 1
  for a in "$inbox/answer.$1.$2".*.json; do
    [ -e "$a" ] || continue
    state="${a##*/answer."$1"."$2".}"
    state="${state%.json}"
  done
  case "$state" in waiting | received | granted) printf '%s' "$state" ;; *) return 1 ;; esac
}

package_answer() { request_answer package "$1"; }

if [ "${1-}" = "--request-package" ]; then
  shift
  request_package "$@"
  exit $?
fi

# Where a box asks for write access to a repository that is not its own.
#
# Beside the package queue and in the fleet root for the same reason: the decision is the fleet
# owner's, the box must be able to write the ask, and the shared `.claude` store is per-repo — which
# is precisely the wrong scope for a question *about* another repo.
gitgate_dir() {
  printf '%s/.skein/gitgate' "${SKEIN_FLEET_ROOT:-/boxes}"
}

# Is this `owner/name`, and nothing else?
#
# The slug reaches a URL and a token request on the host, so a `..` or a slash too many must never
# reach the queue. Mirrors `gitgate::slug_is_nameable`, and is checked again on that side — the queue
# is a directory any box can write to, so what arrived here proves nothing about what wrote it.
valid_slug() {
  case "$1" in
    */*/*) return 1 ;;
    */*) ;;
    *) return 1 ;;
  esac
  local owner="${1%%/*}" name="${1#*/}"
  case "$owner" in '' | -* | *[!A-Za-z0-9._-]*) return 1 ;; esac
  case "$name" in '' | -* | *[!A-Za-z0-9._-]*) return 1 ;; esac
  return 0
}

# `--request-write <box> <owner/name> [reason…]`: ask for write access to another repository.
#
# Filing is all this does. Nothing here grants anything, and nothing here needs to: the box holds a
# token scoped to its own repo and a read-only one for everything else, so a push elsewhere has no
# credential of this box's to make it with, whatever this queue says. The request exists so the
# refusal has somewhere to go. (A bound on the token and not on the box — see the GitHub block
# below, and SKEIN-548.)
request_write() {
  # Defaulted rather than indexed directly: `set -u` is on, and an agent that types this with an
  # argument missing would abort the shell it ran in rather than be told what it forgot.
  #
  # Argument 1 over `$SKEIN_BOX` — see `request_package` for why neither is trusted and what is.
  # **This is the queue where getting it wrong costs the most**: `gitgate::decide` builds the grant
  # from the request's box as well as its repo, and the refresher writes the minted installation
  # token into the box the grant names. A box that could file in somebody else's name could put a
  # live write token in a box of its choosing, off one approval a person read as somebody else's.
  local box="${1:-${SKEIN_BOX:-}}" repo="${2-}"
  if [ -z "$box" ] || [ -z "$repo" ]; then
    echo "usage: box-session.sh --request-write <box> <owner/name> [reason…]" >&2
    return 4
  fi
  shift 2
  local reason="$*"

  # **A box of a repo that lives only on this machine asking for its own repo** (SKEIN-1674). That
  # repo has no GitHub name, so whatever such a box names for it is not `owner/name`: its id, its
  # `origin`, the master copy's path. It already pushes there, and no grant could add anything, so
  # it is told that rather than "not a repository name". A name that IS `owner/name` is a repository
  # on GitHub, and is filed as any box's is. `SKEIN_BOX_MASTER` is in the box's environment because
  # `fleet::session_script` hands it to the launcher for that box alone; a box that sets it on
  # itself only turns away its own ask.
  if [ -n "${SKEIN_BOX_MASTER-}" ] && ! valid_slug "$repo"; then
    printf "skein: this box's repo lives only on this machine, so there is no write access to ask for: the box already pushes to it (\`git push origin\` sends to its master copy at %s). To write to a repository on GitHub, name it as owner/name.\n" \
      "$SKEIN_BOX_MASTER" >&2
    return 3
  fi
  if ! valid_slug "$repo"; then
    echo "skein: '$repo' is not a repository name (expected owner/name)" >&2
    return 3
  fi
  jq_will_run || return 4

  if ! valid_box "$box"; then
    echo "skein: '$box' is not a box name, so there is no queue to file this in." >&2
    return 4
  fi
  # **This box's own outbox** (SKEIN-1517, slice 8 of docs/designs/one-outbox.md) — see
  # `request_package` for why the directory is the identity. A box started before it had an outbox
  # has no such directory, and files in its old drop-box, `requests/<box>/`, which skein carries
  # into its outbox (`gitgate::carry_old_requests`). An outbox that is there and cannot be written
  # is refused, never passed over for the old drop-box.
  local outbox dir old=""
  outbox="${SKEIN_FLEET_ROOT:-/boxes}/.skein/outbox/$box"
  if [ -d "$outbox" ]; then
    dir="$outbox"
  else
    dir="$(gitgate_dir)/requests/$box"
    old=1
  fi
  # Writability is asked as well as creation, and that is not belt-and-braces: `mkdir -p` succeeds
  # on a directory that already exists whatever the mount says, so a box naming a NEIGHBOUR's
  # directory got past it and failed two lines later with `mktemp: Permission denied`. Refusing
  # here is what turns that into the sentence the shim's "could NOT file" advice is written against.
  if { [ -n "$old" ] && ! mkdir -p "$dir" 2>/dev/null; } || [ ! -w "$dir" ]; then
    echo "skein: the request could not be recorded — $dir is not writable from inside a box." >&2
    return 4
  fi

  # One open ask per box and repo. A stuck agent retrying a push must not grow the queue by one
  # decision per attempt — it is the same decision every time.
  #
  # **Only this box's own requests, and only skein's answers to them.** A request is open while
  # skein has not answered it, or has answered `received` or `granted`; once it is denied, revoked,
  # withdrawn, superseded or refused, the same ask files again. The answer is the file skein writes
  # in this box's read-only inbox, named `answer.write.<id>.<state>.json` (`mailbox::write_answer`),
  # never a field of the request: a box writes its own request, and the inbox it cannot. With no
  # inbox to read, nothing is collapsed, so a box is never told "already asked" about an ask skein
  # may have answered.
  #
  # **A `granted` ask counts only while its grant is live here** (SKEIN-1495). The inbox says
  # `granted` until the owner revokes it, and nothing answers again when a 24-hour grant lapses, so
  # counting it unconditionally meant a box whose grant had run out could never ask again, and the
  # old request cannot be answered twice (`gitgate::decide`). What the box can check is what the
  # host keeps true on every refresh, in the box's own read-only state: a token file for the
  # repository (`gitgate::token_file`), or the line saying why a still-live grant has none
  # (`gitgate::token_reason_file`), which the refresher removes once the grant ends. Either means
  # the grant is still wanted, and asking again is the same decision. Neither means it ended, and
  # this files a fresh request. Only presence is asked; no token is read. With no token directory
  # at all (`SKEIN_GIT_TOKENS` unset, an unscoped box) there is nothing to check against, and a
  # granted ask still counts, as it always did.
  local f id state existing tokens="${SKEIN_GIT_TOKENS-}" ended=''
  local token_name="${repo%%/*}%2F${repo#*/}"
  for f in "$dir"/*.json; do
    settled_file "$f" || continue
    existing="$(settled_jq 'if .schema then (if .kind == "write" then .body.repo // "" else "" end) else .repo // "" end' "$f")" || continue
    [ "$existing" = "$repo" ] || continue
    id="${f##*/}"
    id="${id%.json}"
    state="$(request_answer write "$id")" || continue
    if [ "$state" = granted ] && [ -n "$tokens" ] &&
      ! settled_exists "$tokens/$token_name" && ! settled_exists "$tokens/why/$token_name"; then
      ended="$id"
      continue
    fi
    printf 'skein: already asked to write %s — request %s is %s.\n' "$repo" "$id" "$state"
    tell_request_id "$id"
    return 0
  done
  if [ -n "$ended" ]; then
    printf 'skein: request %s for %s was granted, but that grant has ended (expired or revoked) — asking again.\n' \
      "$ended" "$repo"
  fi

  local tmp
  if [ -n "$old" ]; then
    id="$(date -u +%Y%m%d-%H%M%S)-$$"
  else
    id="w-$(od -An -N4 -tx1 /dev/urandom 2>/dev/null | tr -d ' \n')"
    [ "${#id}" = 10 ] || id="w-$(date -u +%H%M%S)$$"
  fi
  tmp="$(mktemp "$dir/.tmp.XXXXXX")" || return 4
  local said asked rc=0
  asked="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  if [ -n "$old" ]; then
    said="$(jq -n --arg id "$id" --arg box "$box" --arg repo "$repo" --arg reason "$reason" \
       --arg asked "$asked" \
       '{id:$id, box:$box, repo:$repo, reason:$reason, asked:$asked}' 2>&1 >"$tmp")" || rc=$?
  else
    # The envelope of §2.2: the box's clock in `at`, trusted for nothing.
    said="$(jq -n --arg id "$id" --arg repo "$repo" --arg reason "$reason" --arg at "$asked" \
       '{schema:1, id:$id, kind:"write", at:$at, body:{repo:$repo, reason:$reason}}' \
       2>&1 >"$tmp")" || rc=$?
  fi
  if [ "$rc" -ne 0 ]; then
    rm -f "$tmp"
    echo "skein: the request could not be recorded — jq could not write it: ${said:-it said nothing}" >&2
    return 4
  fi
  # Named only once complete: skein reads this directory, and a half-written request would be
  # refused rather than arrive a moment later. A name starting with a dot is one skein never reads.
  if ! said="$(mv -f "$tmp" "$dir/$id.json" 2>&1)"; then
    rm -f "$tmp"
    echo "skein: the request could not be recorded — it could not be put in place: ${said:-mv said nothing}" >&2
    return 4
  fi
  chmod 644 "$dir/$id.json" 2>/dev/null || true

  printf 'skein: asked to write %s. Request %s is pending approval in the cockpit.\n' "$repo" "$id"
  tell_request_id "$id"
  return 0
}

if [ "${1-}" = "--request-write" ]; then
  shift
  request_write "$@"
  exit $?
fi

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
# This is the ONE list of environment variables a box's session receives from the process that ran
# this launcher, and every name on it carries its reason. Everything else is removed here, before
# the launcher reads anything, so no later line can depend on a variable a box does not get.
#
# Why a list and not the whole environment. The launcher is run by `skein-server`, which the
# fleet's doorway execs, and a box used to inherit that whole environment. So every variable the
# cockpit was started with was part of every box's contract without anybody deciding it was:
# `SKEIN_HOME` (the cockpit's home, a host path), and `SKEIN_LISTEN_INHERITED_ONLY`, which the
# doorway sets for the cockpit alone and which `apiauth` gives a meaning (SKEIN-962). A deny-list
# would name the two that were noticed and pass the next one; this names what a box needs.
#
# Unaffected by this, on purpose (the owner's decision on SKEIN-972): what the launcher EXPORTS
# after this point (SKEIN_BOX, SKEIN_STATE, PATH, SKEIN_GIT_TOKENS, NO_PROXY and the rest),
# and whatever the box's own login profile sets inside the namespace.
#
# Measured, not guessed. The sandbox half is the names in the fleet's own environment on
# 2026-09-23 — `tmux -S <fleet root>/.skein/private/server.tmux show-environment -g | cut -d= -f1`,
# the session the cockpit runs in — kept where something in a box uses them. The skein half is
# every variable this file and the scripts a box runs (`src/probe/`, `src/kit/`,
# `src/git-credential-skein.sh`) read from their environment. Deliberately NOT here, though that
# environment has them: SKEIN_HOME, SKEIN_LISTEN_INHERITED_ONLY and SKEIN_IN_FLEET (the cockpit's;
# nothing in a box reads them); WORKSPACE_DIR (the sandbox's workspace, which is the cockpit's home;
# nothing in a box reads it); WAYLAND_DISPLAY (its socket is under the `/run` cover, so a box cannot
# reach it); PWD, OLDPWD, SHLVL and `_` (the shell's own, remade by the shell the box starts); and
# TMUX and TMUX_TMPDIR (the outer session's, which would point the box's tmux at the wrong server).
#
# `tests/fleet_launch/environment.rs::a_box_session_inherits_only_its_allow_list` starts a real box
# with a canary in the environment and reads the environment back from inside it.
#
# A CROSSING into a box keeps this same list (SKEIN-1085): `place::inherited_env` in
# `src/place/crossing.rs` reads it out of this file's text, so it is one list rather than two. Keep
# the shape the parse expects: the line `inherited_env=(`, names and `#` comments, then a line of
# just `)`. `place::crossing::tests::the_crossing_list_is_the_launchers_list` fails if the two
# readings differ.
inherited_env=(
  # The sandbox user's home and search path. The launcher needs HOME to know what to bind the box's
  # private home over, and replaces PATH with a fixed one before it runs anything (see the top).
  HOME PATH
  # skein -> launcher: set by `fleet::session_script` on this launcher's own command line, in the
  # environment rather than as positionals so an older launcher ignores them. The launcher unsets
  # the ones a box has no use for as it reads them.
  SKEIN_FLEET_LIMITS SKEIN_FLEET_GUARANTEES SKEIN_BOX_REPO SKEIN_BOX_PRIVILEGED
  SKEIN_MODEL_SCRATCH SKEIN_FLEET_MOUNTS SKEIN_BOX_STORE SKEIN_FLEET_NAME
  # The master copy of a repo that lives only on this machine, for its own boxes (SKEIN-1660).
  SKEIN_BOX_MASTER
  SKEIN_BOX_TELEMETRY SKEIN_BOX_VERSIONS SKEIN_BOX_KINDS
  # A visiting box, and its tools area by name (SKEIN-1742, `repos::visiting`): see `visiting`.
  SKEIN_BOX_VISITING SKEIN_BOX_TOOLS
  # Where the agent CLIs' npm prefix is, for the fleet tests, which cannot write the real one.
  # Unset in production, where it is /usr/local/share/npm-global (SKEIN-1372).
  SKEIN_NPM_PREFIX
  # Where the fleet's own files are. Unset in production (it defaults to /boxes); a test fixture
  # sets it, and then the probes and the request helpers inside its boxes must resolve the
  # fixture's launcher and queues rather than the live fleet's.
  SKEIN_FLEET_ROOT
  # The runtime directory under a name a test can point elsewhere. Unset in production.
  SKEIN_RUNTIME_DIR
  # The sandbox's egress: every request a box makes goes out through the sandbox proxy, and these
  # are how each toolchain is told where it is. Without them a box has no network. The scoped block
  # further down adds the GitHub hosts to NO_PROXY.
  HTTP_PROXY HTTPS_PROXY http_proxy https_proxy NO_PROXY no_proxy NODE_USE_ENV_PROXY JAVA_TOOL_OPTIONS
  # The CA the proxy signs with, so TLS through it verifies: OpenSSL/curl, Python requests, Node.
  SSL_CERT_FILE REQUESTS_CA_BUNDLE NODE_EXTRA_CA_CERTS PROXY_CA_CERT_B64
  # The sandbox's credential proxy: placeholder keys the proxy swaps for the real one, and the mode
  # it runs each provider in. The runtimes a box starts authenticate through these; the launcher
  # drops ANTHROPIC_API_KEY further down in every box when it holds the placeholder (SKEIN-1813).
  ANTHROPIC_API_KEY OPENAI_API_KEY GOOGLE_API_KEY MISTRAL_API_KEY NEBIUS_API_KEY OPENROUTER_API_KEY
  XAI_API_KEY SBX_CRED_ANTHROPIC_MODE SBX_CRED_OPENAI_MODE SBX_CRED_GOOGLE_MODE SBX_CRED_MISTRAL_MODE
  SBX_CRED_NEBIUS_MODE SBX_CRED_OPENROUTER_MODE SBX_CRED_XAI_MODE
  # The sandbox's `github` secret. Every box has it removed in the GitHub block further down
  # (SKEIN-1643), and reads its own-repo token from a file on every call instead.
  GH_TOKEN
  # The sandbox's MCP gateway, which the runtimes' MCP servers are reached through.
  MCP_GATEWAY_URL MCP_SENTINEL_TOKEN_NAME
  # The forwarded ssh-agent and its gateway. Every box has a file bound over the socket in the
  # GitHub block further down (SKEIN-1643); the gateway stays reachable from every box by owner
  # decision (SKEIN-929, docs/threat-model.md).
  SSH_AUTH_SOCK SSH_AUTH_SOCK_GATEWAY
  # Which sandbox this is. Not SANDBOX_VM_ID: a box's is its own name, set beside SKEIN_BOX below.
  SANDBOX_ID SANDBOX_NAME
  # The sandbox's layout: npm's global prefix (where the agent CLI is installed, second on every
  # box's PATH) and the per-user runtime directory the peer network's sockets live in.
  #
  # NOT `BASH_ENV`, and not `ENV`, which were here as "the file every non-interactive bash
  # sources" (SKEIN-1491). In this sandbox that file is `/etc/sandbox-persistent.sh`, owned by the
  # uid every box runs as, so a box that inherited the name ran whatever any other box had written
  # there, in every `bash -c` it started. The file itself is covered further down, at
  # `shell_env_file`, because the sandbox's `/etc/profile.d` names it again for every login shell.
  NPM_CONFIG_PREFIX XDG_RUNTIME_DIR
)
# The sandbox's persistent-environment file, under a name a test can point elsewhere (it must not
# write the real one). Read here, before the filter below removes the name, into a variable that is
# not exported, so no box sees the seam. Unset in production. The cover is at `shell_env_file`
# further down.
shell_env_file="${SKEIN_SHELL_ENV_FILE:-/etc/sandbox-persistent.sh}"
# First the names bash cannot hold as variables, because `unset` cannot reach them: an entry whose
# name is not an identifier — `CARGO_BIN_EXE_skein-server`, or an exported function's
# `BASH_FUNC_<name>%%` — is passed through to every child untouched. None of them can be on the list,
# so this launcher starts itself again without them; `env -u` takes a name, never a value, so no
# value reaches an argv. The second run finds none and goes on.
odd_env=()
while IFS= read -r -d '' entry; do
  name="${entry%%=*}"
  [[ "$name" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || odd_env+=(-u "$name")
done </proc/$$/environ
[ "${#odd_env[@]}" -eq 0 ] || exec env "${odd_env[@]}" "$BASH" "$0" "$@"
for name in $(compgen -e); do
  keep=0
  for want in "${inherited_env[@]}"; do
    [ "$name" = "$want" ] && { keep=1; break; }
  done
  [ "$keep" = 1 ] || unset -v "$name" 2>/dev/null || true
done
unset entry name want keep odd_env inherited_env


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
# of `oauthAccount` and the credential loop below skip it), none of the credential proxy's
# placeholder keys, no MCP gateway, no SSH agent or its gateway, no GitHub secret, no peer network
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
  # One name list per line, never continued: `place::crossing` reads these unsets out of this text,
  # so a crossing into the box takes them from its session (and so carries none of them) too.
  unset ANTHROPIC_API_KEY OPENAI_API_KEY GOOGLE_API_KEY MISTRAL_API_KEY NEBIUS_API_KEY
  unset OPENROUTER_API_KEY XAI_API_KEY GH_TOKEN SSH_AUTH_SOCK SSH_AUTH_SOCK_GATEWAY
  unset SBX_CRED_ANTHROPIC_MODE SBX_CRED_OPENAI_MODE SBX_CRED_GOOGLE_MODE SBX_CRED_MISTRAL_MODE
  unset SBX_CRED_NEBIUS_MODE SBX_CRED_OPENROUTER_MODE SBX_CRED_XAI_MODE
  unset MCP_GATEWAY_URL MCP_SENTINEL_TOKEN_NAME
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
# real directory, not a link, owned by this uid, and resolving to exactly the path it is named by.
# The last is what catches a link further up (`home/.local` swapped while `state` is real). A start
# that fails it is refused, naming the path, rather than repaired: the launcher cannot know whether
# the real directory was moved aside or never existed, and guessing wrong either loses the box's
# login or mounts the wrong thing.
#
# A check on a name is only as good as the moment it was made, and a box's processes need not stop
# when the box does: nothing here unshares the pid namespace, so a `setsid` or `nohup` from inside
# the box outlives its restart and can swap a checked directory for a link between the check and
# the use. So each one is then HELD OPEN (`pin_dir`) and checked again through the descriptor, and
# everything after that reaches it through the descriptor rather than by name: a write through
# `/proc/$$/fd/<n>/<file>`, a bind through `bwrap --bind-fd`. Whatever is at the name afterwards
# is no longer asked (SKEIN-1287).
root_real="$(cd -P -- "$root" 2>/dev/null && pwd -P)" || {
  echo "skein: $box cannot start: its root $root cannot be entered" >&2
  exit 1
}
# Where `$1` really is: a path under `$root` as the root really is, or one under a directory
# already held (`$home_at/.claude`, SKEIN-1287) under where that directory really is.
real_name() {
  local held
  case "$1" in
    "/proc/$$/fd/"*)
      held="${1#"/proc/$$/fd/"}"
      printf '%s/%s' "$(readlink -- "/proc/$$/fd/${held%%/*}" 2>/dev/null)" "${held#*/}" ;;
    *) printf '%s' "$root_real${1#"$root"}" ;;
  esac
}
# Why `$1` is not a directory of this box's own, or nothing when it is.
own_dir_problem() {
  local want got
  want="$(real_name "$1")"
  if [ -L "$1" ]; then
    printf 'is a symbolic link (to %s)' "$(readlink -- "$1" 2>/dev/null)"
  elif [ ! -d "$1" ]; then
    printf 'is not a directory'
  elif [ ! -O "$1" ]; then
    printf 'is owned by uid %s, not by uid %s' "$(stat -c %u -- "$1" 2>/dev/null)" "$(id -u)"
  else
    got="$(cd -P -- "$1" 2>/dev/null && pwd -P)"
    [ "$got" = "$want" ] || printf 'resolves to %s rather than to itself' "${got:-nothing}"
  fi
}
# `own_dir <path under $root> [make]`: refuse the start unless the path is a directory of the box's
# own. With `make`, an absent one is created first; without it, an absent one passes. Parents are
# checked before children by the order of the calls, so `mkdir` without -p never walks through
# anything unchecked.
own_dir() {
  local why
  if [ "${2-}" = make ] && [ ! -e "$1" ] && [ ! -L "$1" ]; then
    mkdir -- "$1" 2>/dev/null
  fi
  [ -e "$1" ] || [ -L "$1" ] || [ "${2-}" = make ] || return 0
  why="$(own_dir_problem "$1")"
  [ -z "$why" ] && return 0
  local named="$1"
  case "$1" in "/proc/$$/fd/"*) named="$(real_name "$1")" ;; esac
  echo "skein: $box cannot start: $named $why. The launcher binds or writes this path at fleet \
scope, so it must be a real directory belonging to the box. If the box's own directory was moved \
aside, move it back to $named; otherwise move this one aside from outside the box and start the box \
again, and an empty one is made." >&2
  exit 1
}
# `pin_dir <var> <path>`: open the directory at the path, refuse the start unless the directory
# that opened is the box's own and is the one the path names, and set `<var>` to a path that reaches
# it through the open descriptor. The path is either under `$root`, or under a directory already
# held (`$home_at/.claude`), in which case it is measured against where that one really is. `/.` so that only a directory opens: a FIFO planted
# at the name would otherwise park the launcher in `open`. The descriptor's number is the last
# component of that path, which is what `bwrap --bind-fd` takes. With `soft`, a directory that fails
# is not held and the call fails, rather than refusing the start.
pin_dir() {
  local fd want got='' shown="$2"
  want="$(real_name "$2")"
  case "$2" in "/proc/$$/fd/"*) shown="$want" ;; esac
  if exec {fd}<"$2/."; then
    got="$(readlink -- "/proc/$$/fd/$fd" 2>/dev/null)"
    if [ "$got" = "$want" ] && [ -O "/proc/$$/fd/$fd" ]; then
      printf -v "$1" '/proc/%s/fd/%s' "$$" "$fd"
      return 0
    fi
    exec {fd}<&-
  fi 2>/dev/null
  [ "${3-}" = soft ] && return 1
  echo "skein: $box cannot start: $shown changed while it was being started (it now leads to \
${got:-nothing that opens}). The launcher binds or writes this path at fleet scope, so it must be a \
real directory belonging to the box; stop whatever in the box is still running and start it again." >&2
  exit 1
}
own_dir "$home" make
own_dir "$tmp" make
own_dir "$home/.local" make
own_dir "$home/.local/state" make
own_dir "$root/bin" make
# `open_new <held dir> <name>`: make a new file beside `<name>` in a directory `pin_dir` holds, and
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
# `land_new <mode> [keep]`: give the file `open_new` made its mode, through the descriptor, and
# rename it over its target, which replaces a link there rather than writing through it. With
# `keep`, `new_fd` stays open for `bwrap --ro-bind-fd`, which binds the file this launcher wrote
# whatever is at its name by then.
land_new() {
  chmod "$1" "/proc/$$/fd/$new_fd" && mv -fT -- "$new_at" "$new_name" || { drop_new; return 1; }
  [ "${2-}" = keep ] || exec {new_fd}>&-
}
drop_new() {
  [ -n "${new_fd-}" ] && exec {new_fd}>&-
  rm -f -- "${new_at-}"
  new_fd=''
}
pin_dir home_at "$home"
pin_dir tmp_at "$tmp"
pin_dir state_at "$home_at/.local/state"
pin_dir bin_at "$root/bin"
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
# Seeded into the box on first start and diverging from there: the person's shell and git setup. Claude Code's two are not on the list, and the next two paragraphs say what reaches
# a new box from them instead.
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
#   * the login, `.claude/.credentials.json`: the login keys only, by `merge_login` in the credential
#     loop below, which creates the file in a box that has none. The file's `mcpOAuth` grants are per
#     repo and stay where they are, as that loop has always left them.
#   * the account that login belongs to, `oauthAccount` in `.claude.json`, just after the seed loop.
#     Claude Code writes it at the same `/login` that writes the credential, so it is part of the
#     login rather than the privileged box's state. The only key copied from that file.
#   * `hasCompletedOnboarding` and the tree's workspace trust in `.claude.json`, `crossSessionInbound`
#     and the telemetry-plugin default in `.claude/settings.json` — all written below, every start.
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
# since makes the box's own `~/.local/state` (the `mkdir` before the private bind below), so a box
# that has started once never takes the seed again. After that the copy reached only brand-new boxes,
# and there it did harm. The sandbox's `~/.local/state` belongs to the privileged box, about 660
# files, including a `sync-<slug>.done` for every tree path any box has used. A new box that reused
# an old box's name, and therefore its tree path, arrived "already set up": `sync-install.sh` stopped
# at that stamp before writing its gateway URL or its CLAUDE.md block. SKEIN-1233 was the same leak
# through the plugin marker. So a new box's `~/.local/state` now starts empty and holds only what
# that box writes. Existing boxes keep what they have.
seed_paths=(".gitconfig" ".bashrc" ".profile")
# **Nothing from the sandbox's home is bound read-write into a box any more** (SKEIN-1350). A list
# called `share_paths` did that, and every entry it ever had was a way for one box to decide what
# another runs. `.local` went first (SKEIN-963): `~/.local/bin` is first on every box's PATH, so a
# binary one box wrote there was what every other box ran next. It is in `overlay_paths` below now.
# `.cargo`, `.rustup` and `.npm` went last. They were kept on the grounds that nothing on `box_path`
# points into them, and that was wrong twice: `npx` installs a package under `~/.npm/_npx` and runs
# it from there on later calls, and cargo compiles whatever is in `~/.cargo/registry/src` without
# checking it again, build scripts included. Both are code one box could plant for another box of
# ANY repo.
#
# Download caches are a repo's now, not the sandbox's: the owner's decision of 2026-10-29
# (`docs/decisions/repos-are-the-trust-boundary.md`). The boxes of one repo share one cache beside
# the repo's store, bound back below with the store and pointed at by the session block, and a box
# of another repo cannot see it. A box with no such store keeps its own caches in its own home.
#
# Not `~/shared` either, though it is the most obviously shared thing here: it is the repo's, not
# the sandbox's, and each box links its own into the repo's store as it is provisioned
# (shared-home.sh). The same reasoning now covers the caches.

# Shared to READ, private to WRITE. Every box sees the sandbox's copy whole; every box's own writes
# land in a tmpfs upper layer that no other box has a name for.
#
# **What this buys, and it is the only thing it buys**: a box can no longer decide what another box
# executes. It does not make a box's writes safe FROM itself, and it is not a sandbox — a box still
# runs whatever the sandbox's `.local/bin` holds, which is what "boxes are one trust domain" has
# always meant and still does. What changes is that the domain's membership stops being writable
# from inside it.
#
# **The cost, stated rather than discovered**: a box's own `pip install --user` lives in RAM and is
# gone at the next `skein restart`. That is the right way round — installs that every box should
# have are made in the SANDBOX, outside any box, where they land in the lower layer and reach every
# box at once. It is also unbounded: `--size` applies only to `--tmpfs`, so nothing here caps what
# a box can push into its own upper layer. A box that installs torch inside itself spends 1 GB of
# the sandbox's memory until it restarts.
#
# **`.local/state` is the exception: it is bound back private from the box's own home, below.**
# `sync-install.sh` gates itself on `$HOME/.local/state/skein/sync-<slug>.done`, and that stamp
# means "this box owns its CLAUDE.md, its memory and its skill now" — the whole point of the gate
# is that a later start must not re-assert over them. An ephemeral upper layer loses the stamp at
# every restart, so the gate would open every time and rewrite a box's own memory on every start.
# Bound back private, the stamps a box writes are its own and survive its restarts. That also closes
# a smaller defect nobody had filed — the stamp directory was SHARED, so one box's stamp answered for
# a box that had never run the install. It is no longer SEEDED as well, because a copy of the
# sandbox's stamps is that same defect again, one copy at a time (SKEIN-1234, beside `seed_paths`).
overlay_paths=(".local")

# `.claude/sessions` was a fifth entry here, and the reason it is not is the whole of SKEIN-572.
#
# It was added to make a box FINDABLE — Claude Code registers each session in
# `~/.claude/sessions/<pid>.json` and `ListAgents` reads that directory — over a comment arguing that
# the other half needed nothing, because "in this fleet the TRANSPORT is already shared and always
# was — every session's inbox socket lands in `/run/user/1000/cc-socks/`, which belongs to the
# sandbox, and nine of them were visible from inside one box when this was measured."
#
# That was true when it was written and false by the time it was read. The `/run` cover further down
# tmpfs'd the whole per-user runtime directory, and a mount beats a comment: measured from a live box
# on 2026-09-07, the shared registry held six sessions, every one advertising a socket, and exactly
# one resolved — the box's own. `ListAgents` still answered, with twenty peers, labelling every one
# `Remote Control`: routed out through Anthropic servers on each box's claude.ai login, which is a
# round trip this fleet should not need to talk to itself and is simply offline for any box whose
# connection has dropped.
#
# Neither comment was careless; they were written months apart, each correct on its own, and never
# read against each other. So the two halves are no longer decided in two places: see "the peer
# network" beside the `/run` cover, which binds BOTH the registry and the socket directory, or
# neither when one cannot be prepared. Discovery without transport is the worst of the three states, because the registry says a
# box is live, peers address it on that word, and nothing on either end reports the loss.

for rel in "${seed_paths[@]}"; do
  mine="$home_at/$rel"
  # A link counts as there, even one that leads nowhere: a copy made onto it would be written
  # wherever it points (SKEIN-1255). And `-T --remove-destination` for one planted after this test
  # (SKEIN-1287): `cp` then refuses a link at the top rather than copying into what it leads to, and
  # unlinks rather than writes through one at a file.
  { [ -e "$mine" ] || [ -L "$mine" ]; } && continue
  [ -e "$HOME/$rel" ] || continue
  cp -aT --remove-destination "$HOME/$rel" "$mine" 2>/dev/null || { echo "skein: could not seed $rel for $box" >&2; exit 1; }
done

# A new box's Claude Code home starts empty and private, rather than as the sandbox's (SKEIN-1235,
# beside `seed_paths`). The credential loop below fills in the login.
[ -e "$home_at/.claude" ] || [ -L "$home_at/.claude" ] || mkdir -m 700 -- "$home_at/.claude" || exit 1
# The agent home is where the login is merged and the agent's settings are written, each through a
# temporary file made in the directory itself, so the directory has to be the box's (SKEIN-1255),
# and is held open from here on like the others (SKEIN-1287).
own_dir "$home_at/.claude"
pin_dir claude_at "$home_at/.claude"

# ...and a new box's `~/.claude.json` starts with the one key of the sandbox's that belongs to the
# login: `oauthAccount`, the account the credential was issued to. First start only, like the seed
# loop: a box that has the file owns it. Everything else in the sandbox's file is the privileged
# box's: its projects, its device and user ids, its tips and caches. Nothing to copy, or no python3
# to copy it with, and the box starts with no file, which Claude Code creates for itself.
if [ -z "${visiting-}" ] && [ ! -e "$home_at/.claude.json" ] && [ -s "$HOME/.claude.json" ] && command -v python3 >/dev/null 2>&1; then
  python3 - "$HOME/.claude.json" "$home_at/.claude.json" 2>/dev/null <<'PY' || true
import json, os, sys, tempfile
src, dst = sys.argv[1], sys.argv[2]
try:
    with open(src) as f:
        account = json.load(f).get("oauthAccount")
except Exception:
    sys.exit(0)
if not isinstance(account, dict) or not account:
    sys.exit(0)
# Through a temporary file and a rename, as the onboarding and trust blocks below write this same
# file. `mkstemp` makes it readable by its owner only, which is how Claude Code keeps it too.
handle, temp = tempfile.mkstemp(dir=os.path.dirname(dst) or ".")
try:
    with os.fdopen(handle, "w") as out:
        json.dump({"oauthAccount": account}, out)
    os.replace(temp, dst)
except Exception:
    try:
        os.unlink(temp)
    except OSError:
        pass
PY
fi

# Credentials seed downward like everything else, but they also flow BACK — the only state here that
# does. Seeding alone is a one-way copy on first start, which answers "log in once" for a box that
# has never run and for nothing else: a login done inside one box would stay there, and a refresh
# that rotates the token would leave the sandbox's copy dead, so every box created afterwards would
# start logged out and need its own login. That is the opposite of once.
#
# Newest wins, in whichever direction. A login anywhere becomes the seed for every box started after
# it. Safe because every box here is the same person — boxes are isolated from each other's *state*,
# not from each other's identity — and the file is written whole, so there is no half-copied token.
#
# But a credentials file is not the same thing as a login, and that is what "newest" cannot see. A
# logged-out agent leaves the file exactly where it was with its tokens blanked — same shape, same
# keys, empty strings — and that husk is NEWER than the working copy it replaced. Newest-wins then
# propagates the logout: the husk flows up on the next box start, every box created afterwards seeds
# from it, and every box that starts pulls it back down over a login that was fine. One logged-out
# box takes the fleet with it, which is precisely the "log in to each box separately" this exists to
# prevent. Observed in the fleet: boxes holding `"accessToken": ""` with the structure intact.
#
# So a file only competes if it carries a login. One that does not never overwrites one that does,
# in either direction, whatever the mtimes say. A logout therefore stays where it happened, and a
# login anywhere still heals everything started after it.
#
# And between two that do, mtime is still the wrong question. It says when a file was WRITTEN; the
# thing being compared is which CREDENTIAL is better, and the answer is in the file — `expiresAt`.
# The two come apart exactly where it hurts: a box that starts rewrites its copy and so holds the
# newer mtime whether or not its token is the older one, and a valid login is then replaced by a
# stale one. Found in the live fleet as boxes sitting on tokens that expired days ago.
#
# Ordering by expiry can only ever prefer the credential that lives longer, so unlike recency it
# cannot cost you a working login. mtime remains the tiebreak for a login that records no expiry
# at all, where there is genuinely nothing better to go on.
#
# Named blocks rather than "a non-empty token anywhere": this same file also carries per-repo MCP
# OAuth, and an MCP token says nothing about whether the agent itself is signed in.
#
# And a REFRESH token that has already expired is not a source, however good the access token beside
# it looks. That is the candidacy question, and it is the one the host's heal asks too (SKEIN-488):
# `refreshTokenExpiresAt` decides whether a copy may be seeded FROM, `expiresAt` decides which of
# the copies that may is best. The two used to be asked in opposite orders on the two sides of this
# boundary, and on the owner's live fleet they elected opposite winners — the launcher choosing the
# working credential and the heal choosing one two boxes were already logged out of.
#
# Prints the epoch-ms this login was last renewed to, or 0 when it carries one that records no
# expiry. Prints nothing, and fails, when the file carries no login that could seed anything — a
# husk, or a credential whose refresh token is spent. Both mean the same thing to every caller:
# there is nothing here to give away, so the vacuum clause below is free to fire.
#
# One side of every comparison is a file the box writes, so it is read only if it is a regular file
# at that name: a link there is not followed, and counts as no login (SKEIN-1303). Followed, a link
# to another login lets a box choose the credential that heals the fleet's copy.
login_life() {
  [ -s "$1" ] || return 1
  python3 - "$1" 2>/dev/null <<'PY'
import json, os, stat, sys, time
try:
    fd = os.open(sys.argv[1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd) as f:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            sys.exit(1)
        data = json.load(f)
except Exception:
    sys.exit(1)
if not isinstance(data, dict):
    sys.exit(1)
NOW = time.time() * 1000
KEYS = ("accessToken", "refreshToken")


def number(value):
    # `bool` is an int in Python and `True` would read as expiry 1 — a login dated 1970.
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    return value


found, best = False, 0
# The agent's own block, never mcpOAuth. Codex's `auth.json` shapes went with it (SKEIN-1511).
for block in (data.get("claudeAiOauth"),):
    if not isinstance(block, dict):
        continue
    if not any(str(block.get(k) or "").strip() for k in KEYS):
        continue
    dies = number(block.get("refreshTokenExpiresAt"))
    if dies is not None and dies <= NOW:
        continue
    found = True
    v = number(block.get("expiresAt"))
    if v is not None and v > 0:
        best = max(best, int(v))
if not found:
    sys.exit(1)
print(best)
PY
}

# Is the first login better than the second? Longer-lived wins; equal expiry (or none recorded on
# either side) falls back to the mtime tiebreak this rule used to apply to everything.
better_login() { # $1 $2 = expiries, $3 $4 = the files they came from
  [ "$1" -gt "$2" ] && return 0
  [ "$1" -lt "$2" ] && return 1
  [ "$3" -nt "$4" ]
}

# Only the login moves, and it is merged rather than copied over.
#
# `.credentials.json` is not just the agent's login: it also holds an `mcpOAuth` block per MCP
# server, keyed by name and a hash of the server's URL. Those are per-repo — a box's work-tracking
# gateway is its repo's, which is the same reason `~/.claude.json` is kept private — so a whole-file
# copy hands one box's MCP grants to another and, worse, DISCARDS whatever the receiving box had.
# Not merged, replaced: a box's own gateway token disappears the first time any other box wins the
# recency race, and the symptom is an MCP server that asks to be authorised again for no reason.
#
# Today every box happens to point at the same gateway, so nothing visibly breaks. The second repo
# with its own gateway is when it would — silently, and a long way from this file.
#
# So: take the login keys, leave everything else in the destination alone. A `null` is skipped for
# the same reason a logout is: an absent credential must never overwrite a present one. The
# destination keeps the source's mtime, as `cp -p` gave it, or the two would take turns being
# "newer" and copy back and forth on every start.
#
# Both files are read only if they are regular files at their names, as `login_life` reads them
# (SKEIN-1303): a link at the box's copy is replaced by the merged file rather than read through,
# so the far end's other keys are not copied into the box.
merge_login() {
  python3 - "$1" "$2" 2>/dev/null <<'PY'
import json, os, stat, sys, tempfile
src, dst = sys.argv[1], sys.argv[2]
# Only the agent's block of the credentials file.
LOGIN = ("claudeAiOauth",)


def own(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd) as f:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            raise OSError(path + " is not a regular file")
        return json.load(f), st


try:
    incoming, src_stat = own(src)
except Exception:
    sys.exit(1)
if not isinstance(incoming, dict):
    sys.exit(1)
try:
    merged = own(dst)[0]
    if not isinstance(merged, dict):
        merged = {}
except Exception:
    merged = {}
moved = False
for key in LOGIN:
    if incoming.get(key) is not None:
        merged[key] = incoming[key]
        moved = True
if not moved:
    sys.exit(1)
where = os.path.dirname(dst) or "."
os.makedirs(where, exist_ok=True)
handle, temp = tempfile.mkstemp(dir=where)
try:
    with os.fdopen(handle, "w") as out:
        json.dump(merged, out)
        # Through the descriptor: the name is in a directory the box writes (SKEIN-1287).
        os.fchmod(out.fileno(), 0o600)
    os.replace(temp, dst)
except Exception:
    try:
        os.unlink(temp)
    except OSError:
        pass
    sys.exit(1)
os.utime(dst, (src_stat.st_atime, src_stat.st_mtime), follow_symlinks=False)
PY
}

# Said once and out loud, because the alternative is a fleet that quietly stops sharing logins. The
# degradation is deliberate: with no way to tell a login from a husk, nothing propagates at all —
# which costs a login per box, where guessing would cost the fleet its credentials.
command -v python3 >/dev/null 2>&1 \
  || echo "skein: no python3 here, so logins cannot be shared between boxes; each will need its own" >&2

# WHICH WAY A LOGIN MOVES, and why it is not symmetric.
#
# It used to be: whichever file claims the later expiry wins, in either direction. The expiry is a
# number inside the file, and the box side of that file is a box's to write. So a box writes a
# credentials file with a far-future expiry and a token of its choosing, wins the comparison, is
# copied UP into the fleet's canonical copy, and every box started afterwards seeds from it. No
# signature, no second opinion, fleet-wide propagation, from one line of JSON. Theft of this
# credential is obvious; poisoning it is not, and poisoning is the worse of the two.
#
# The comparison cannot be fixed by comparing something else. A box legitimately holds the refresh
# token, so anything it can produce honestly it can also produce dishonestly, and no field in a file
# a box writes is evidence about that file.
#
# So the DIRECTION carries the rule instead:
#
#   * the fleet already holds a login  ->  it flows DOWN only. A box takes it when it is better, and
#     keeps its own when its own is better. Nothing a box holds can replace the fleet's copy.
#   * the fleet holds no login at all  ->  a box's login heals it. There is nothing to poison: the
#     alternative is every box logged out, and any login is better than none.
#
# What this costs, stated rather than discovered: a token refreshed inside a box no longer improves
# the fleet's copy, so the canonical login ages until somebody runs `skein login`. That is a
# recoverable inconvenience, announced below. A poisoned fleet-wide credential is neither.
# None for a visiting box (see `visiting`).
login_rels=(".claude/.credentials.json")
[ -n "${visiting-}" ] && login_rels=()
for rel in "${login_rels[@]}"; do
  canon="$HOME/$rel"
  # The box's copy is reached through its held directory (SKEIN-1287).
  mine="$claude_at/${rel#*/}"
  mine_life="$(login_life "$mine")" || mine_life=""
  canon_life="$(login_life "$canon")" || canon_life=""
  if [ -n "$canon_life" ] && [ -n "$mine_life" ]; then
    if better_login "$canon_life" "$mine_life" "$canon" "$mine"; then
      merge_login "$canon" "$mine"
    else
      # Its own is the better one and it keeps it — but it does not write the fleet's copy from
      # here, and that rule is not softening: nothing in a file a box writes is evidence about that
      # file.
      #
      # And the host's tick does not soften it either. `heal_logins` spreads the best copy DOWN
      # and sideways on the file's own claim, because boxes are one trust domain; it replaces the
      # FLEET's copy only when that copy carries no usable login at all — no token, or a refresh
      # token past its expiry — which is the vacuum clause below. (It once also did so when a
      # model call skein made with the fleet's copy came back refused; skein makes no model calls
      # since SKEIN-1802, and that evidence went with them.) So a token refreshed in a box reaches
      # its siblings within the minute and reaches the fleet's canonical copy only once the
      # fleet's has stopped holding a login. Until then the answer is `skein login`.
      #
      # The line says that and no more (SKEIN-1819). A fleet copy that was revoked, or superseded
      # by a refresh, while its refresh token still claims a future expiry reads exactly like a
      # working one, and nothing skein still holds can tell them apart: the box's agent reporting
      # an auth failure is a file in the repo's store every box writes, requested state and never
      # authoritative (architecture §2.1), so it cannot be what unlocks the fleet's copy (ISO-5).
      echo "skein: ${SKEIN_BOX:-this box} has a longer-lived $rel than the fleet's; a box cannot write the fleet's copy, so it reaches the other boxes within the minute and the fleet's own only once the fleet's holds no login or its refresh token has expired. A fleet copy revoked before then is not noticed, so if boxes are being signed out, run \`skein login\` to replace it now" >&2
    fi
  elif [ -n "$canon_life" ]; then
    merge_login "$canon" "$mine"
  elif [ -n "$mine_life" ]; then
    # The vacuum case, and the only way up. Nothing is displaced, because there is nothing there.
    merge_login "$mine" "$canon"
  fi
done

# A BOX SKEIN HAS HANDED A CREDENTIAL TO IS NEVER ASKED TO LOG IN.
#
# Seeding a login and seeding "you have logged in before" are one act, and they came apart. Claude
# Code gates its onboarding screen on `hasCompletedOnboarding` in `~/.claude.json`, not on whether a
# credential exists — so a box that inherited a perfectly good `.credentials.json` a few lines above
# still opened on the login screen, on every box the owner has ever created. Measured across his
# 13-box fleet on 2026-09-19: one refresh-token hash everywhere, `oauthAccount` everywhere, and the
# only key that differed between a box that asks and a box that does not was this one. Nothing in
# skein had ever written it (`grep -rn hasCompletedOnboarding src/ tools/` answered nothing at all),
# so it appeared only where a person had completed onboarding BY HAND — into that box's own private
# `.claude.json`, which never flows back — and every box created afterwards seeded from the same
# un-onboarded copy. That is why it was every new box and only its first launch.
#
# Written HERE, beside the credential, rather than into the copy a box is seeded from. This is the
# only place that knows whether the box ACTUALLY ended up with a login: it may have arrived in the
# seed above, or in the merge above from a login made elsewhere, and either way the answer is the
# file this reads and not what the seed happened to contain. It therefore also holds for every fleet
# whose seed carries no flag at all, which is every fleet that exists today.
#
# `lastOnboardingVersion` is deliberately NOT written. It gates re-onboarding after a Claude Code
# upgrade, which is plausibly wanted, and no onboarded box in this fleet carries it at all — the
# installed Claude Code writes `hasCompletedOnboarding` and no such key — so writing it would be
# suppressing a prompt nothing here has been seen to produce.
#
# READ, MODIFY, WRITE, and never a file from a template. `~/.claude.json` belongs to Claude Code,
# not to skein: it holds that box's project history, its MCP servers and its tips state — 60K of it
# on a box that has been used for a week. So one key is added to whatever is already there, through
# a temporary file and a rename so a crash cannot leave a half-written one. A file that is present
# and unparseable is LEFT ALONE and said out loud: the person is then exactly where they are today,
# one onboarding prompt, rather than one conversation record worse off. An absent or empty file has
# no record to lose and is written.
if command -v python3 >/dev/null 2>&1 && login_life "$claude_at/.credentials.json" >/dev/null 2>&1; then
  onboarding_flag=0
  python3 - "$home_at/.claude.json" <<'PY' || onboarding_flag=$?
import json, os, stat, sys, tempfile

p = sys.argv[1]
# Not through a link or a FIFO at the name: the box writes this file, and what is read here is
# written back into it (SKEIN-1303).
try:
    fd = os.open(p, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd) as f:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            sys.exit(1)
        raw = f.read()
except FileNotFoundError:
    raw = ""
except OSError:
    sys.exit(1)
if raw.strip():
    try:
        data = json.loads(raw)
    except ValueError:
        sys.exit(1)
    if not isinstance(data, dict):
        sys.exit(1)
else:
    data = {}
if data.get("hasCompletedOnboarding") is True:
    sys.exit(0)
data["hasCompletedOnboarding"] = True
try:
    mode = os.stat(p, follow_symlinks=False).st_mode & 0o777
except OSError:
    mode = 0o600
where = os.path.dirname(p) or "."
os.makedirs(where, exist_ok=True)
handle, temp = tempfile.mkstemp(dir=where)
try:
    with os.fdopen(handle, "w") as out:
        json.dump(data, out)
        # Through the descriptor: the name is in a directory the box writes (SKEIN-1287).
        os.fchmod(out.fileno(), mode)
    os.replace(temp, p)
except Exception:
    try:
        os.unlink(temp)
    except OSError:
        pass
    sys.exit(1)
PY
  [ "$onboarding_flag" -eq 0 ] || echo "skein: ${SKEIN_BOX:-this box} has a login, but its ~/.claude.json could not be read or is not JSON this can extend — it is left exactly as it is, so the agent may ask you to onboard once" >&2
  unset onboarding_flag
fi

# THE TREE SKEIN CLONED FOR A BOX IS TRUSTED IN THAT BOX — that tree, and nothing else.
#
# With the login screen gone (above), a new box stopped next on Claude Code's workspace-trust dialog
# for its own tree. Measured across the owner's 14 boxes on 2026-09-19: every box the owner had
# clicked through recorded `projects["/boxes/<box>/tree"].hasTrustDialogAccepted = true` in its own
# private `~/.claude.json` — the key is the absolute path, no trailing slash, which is `$tree` exactly
# (the `cd "$tree"` the session starts with, further down) — and nothing in skein wrote it. The
# question that dialog asks is "do you trust this folder's own `.claude/settings.json` hooks and MCP
# servers to run". For this one folder the person has already answered it: it is the repository they
# registered, cloned by skein into this box. Asking again tells them nothing.
#
# That is the whole of the claim, so it is the whole of the write. Exactly `$tree`: never `/`, never
# a parent, never any other key under `projects` — trust in Claude Code is inherited by every folder
# beneath the one trusted, so a broader key would vouch for things skein did not clone. A new entry is
# `{"hasTrustDialogAccepted": true}` and nothing more: Claude Code fills the rest of an entry from its
# own defaults, and its own runner writes this same one-key shape. An entry already there gains that
# one key and loses nothing.
#
# NOT behind the login guard above, deliberately. The two are different facts: whether this box holds
# a credential, and whether this tree is the one skein cloned. Sharing the guard would mean a box with
# no login shows the login screen and then, once the person has logged in, the trust dialog as well —
# a second prompt for a question whose answer never depended on the first. Standing alone, a box with
# no login shows the login screen and nothing after it.
#
# THE ROOT IS NEVER LEFT TRUSTED (SKEIN-960). Three of the owner's boxes were found with
# `projects["/"].hasTrustDialogAccepted = true`, which skein did not write. Trust is inherited, so
# that one entry vouches for every folder in the box, and an agent working outside a git checkout
# would run that folder's hooks unasked. The owner chose (2026-11-24) that skein turns it off here
# and says so: only that one key of `/`'s entry changes, to false, and the start that changes it is
# the one that prints the line, so it is said once.
#
# Same discipline as the onboarding flag: read, modify, write through a temp file and a rename; absent
# or empty is written; present and unreadable — or a `projects`, or an entry for this tree, that is
# not an object — is LEFT ALONE and said out loud, so the person meets one trust dialog rather than
# losing the record.
if command -v python3 >/dev/null 2>&1 && [ -d "$tree" ]; then
  workspace_trust=0
  python3 - "$home_at/.claude.json" "$tree" <<'PY' || workspace_trust=$?
import json, os, stat, sys, tempfile

p, tree = sys.argv[1], sys.argv[2]
# Not through a link or a FIFO at the name: the box writes this file, and what is read here is
# written back into it (SKEIN-1303).
try:
    fd = os.open(p, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd) as f:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            sys.exit(1)
        raw = f.read()
except FileNotFoundError:
    raw = ""
except OSError:
    sys.exit(1)
if raw.strip():
    try:
        data = json.loads(raw)
    except ValueError:
        sys.exit(1)
    if not isinstance(data, dict):
        sys.exit(1)
else:
    data = {}
projects = data.get("projects")
if projects is None:
    projects = {}
elif not isinstance(projects, dict):
    sys.exit(1)
entry = projects.get(tree)
if entry is None:
    entry = {}
elif not isinstance(entry, dict):
    sys.exit(1)
root = projects.get("/")
untrusted_root = tree != "/" and isinstance(root, dict) and root.get("hasTrustDialogAccepted") is True
if untrusted_root:
    root["hasTrustDialogAccepted"] = False
if entry.get("hasTrustDialogAccepted") is True and not untrusted_root:
    sys.exit(0)
entry["hasTrustDialogAccepted"] = True
projects[tree] = entry
data["projects"] = projects
try:
    mode = os.stat(p, follow_symlinks=False).st_mode & 0o777
except OSError:
    mode = 0o600
where = os.path.dirname(p) or "."
os.makedirs(where, exist_ok=True)
handle, temp = tempfile.mkstemp(dir=where)
try:
    with os.fdopen(handle, "w") as out:
        json.dump(data, out)
        # Through the descriptor: the name is in a directory the box writes (SKEIN-1287).
        os.fchmod(out.fileno(), mode)
    os.replace(temp, p)
except Exception:
    try:
        os.unlink(temp)
    except OSError:
        pass
    sys.exit(1)
sys.exit(3 if untrusted_root else 0)
PY
  case "$workspace_trust" in
    0) ;;
    3) echo "skein: ${SKEIN_BOX:-this box}'s Claude Code trusted the whole filesystem (/), which skein never set; that is turned off, so only $tree is trusted and a folder outside it asks before running its hooks" >&2 ;;
    *) echo "skein: ${SKEIN_BOX:-this box}'s ~/.claude.json could not be read or is not JSON this can extend — it is left exactly as it is, so the agent may ask you once to trust $tree" >&2 ;;
  esac
  unset workspace_trust
fi

# Deliver box-to-box messages instead of holding them for approval — and do it in the BOX's own
# settings, which is user scope.
#
# This was written into the project store first, and that is the wrong scope for it. A repository's
# settings can only ever TIGHTEN this: "your own 'accept' cannot override a repo tightening", in
# Claude Code's own words, so `accept` there grants nothing at all. Measured the expensive way — a
# real message to a fleet box expired unapproved while the store cheerfully said accept.
#
# It is the sibling of sharing `~/.claude/sessions/` above: that makes a box findable, this makes it
# answerable. Without both, a message is delivered to a session that never sees it, and the sender is
# told it arrived — the silent loss the mailbox exists to avoid.
#
# Only when absent, and never over an unparseable file: a box whose user has taken a position on this
# keeps it, including a deliberate `hold`.
if command -v python3 >/dev/null 2>&1; then
  python3 - "$claude_at/settings.json" 2>/dev/null <<'PY' || true
import json, os, stat, sys, tempfile
p = sys.argv[1]
try:
    # Not through a link or a FIFO at the name (SKEIN-1303, as `.claude.json` above).
    fd = os.open(p, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd) as f:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            sys.exit(0)
        data = json.load(f)
    if not isinstance(data, dict):
        sys.exit(0)
except FileNotFoundError:
    data = {}
except Exception:
    sys.exit(0)
if "crossSessionInbound" in data:
    sys.exit(0)
data["crossSessionInbound"] = "accept"
d = os.path.dirname(p) or "."
os.makedirs(d, exist_ok=True)
fd, tmp = tempfile.mkstemp(dir=d)
try:
    with os.fdopen(fd, "w") as f:
        json.dump(data, f, indent=2)
        f.write("\n")
    os.replace(tmp, p)
except Exception:
    try:
        os.unlink(tmp)
    except OSError:
        pass
PY
fi

# Claude Code's built-in `telemetry` plugin, off unless the fleet's setting turned it on (SKEIN-1225).
#
# The plugin is how other built-in plugins log analytics rows (`$.telemetry.log`, `$.telemetry.mark`)
# and how those rows are batched to Anthropic's event-logging endpoint. `enabledPlugins` set to false
# for `telemetry@builtin` stops Claude Code loading its hooks module at all, so nothing is queued or
# sent through it. It turns off THIS PLUGIN and nothing else: Claude Code's own usage statistics
# still go to Anthropic, and its feature flags still evaluate. That is the reason for the setting
# rather than `DISABLE_TELEMETRY`, which also turns feature-flag evaluation off and with it Remote
# Control's transport flags, push notifications and claude.ai plugin sync (the owner, 2026-09-29).
#
# In the box's own USER settings and not anywhere else, because this is the one settings file every
# Claude session in the box reads. The kit's `.claude/settings.local.json` is read only by a session
# whose project is the box's tree, so a `claude` started in a worktree elsewhere would miss it; and
# what skein runs through a crossing (`Place::wrap`), such as a headless `claude --continue --print`,
# carries `HOME` and so reads this file too. A repo that names the plugin in its own project settings
# still wins, as project settings do over user settings.
#
# `false` is skein's value. Off, it is added where the key is absent; on, it is removed where it is
# exactly `false`. Any other value somebody wrote into this box's file stays either way, and so does
# an unparseable file, which is said rather than rewritten.
skein_telemetry="${SKEIN_BOX_TELEMETRY-0}"
if command -v python3 >/dev/null 2>&1; then
  telemetry_rc=0
  python3 - "$claude_at/settings.json" "$skein_telemetry" 2>/dev/null <<'PY' || telemetry_rc=$?
import json, os, stat, sys, tempfile
key = "telemetry@builtin"
p, allowed = sys.argv[1], sys.argv[2] in ("1", "on", "yes", "true")
try:
    fd = os.open(p, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd) as f:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            sys.exit(3)
        data = json.load(f)
except FileNotFoundError:
    data = {}
except Exception:
    sys.exit(3)
if not isinstance(data, dict):
    sys.exit(3)
plugins = data.get("enabledPlugins")
if plugins is None:
    plugins = {}
elif not isinstance(plugins, dict):
    sys.exit(3)
if allowed:
    if key not in plugins or plugins[key] is not False:
        sys.exit(0)
    del plugins[key]
    if plugins:
        data["enabledPlugins"] = plugins
    else:
        data.pop("enabledPlugins", None)
else:
    if key in plugins:
        sys.exit(0)
    plugins[key] = False
    data["enabledPlugins"] = plugins
d = os.path.dirname(p) or "."
os.makedirs(d, exist_ok=True)
fd, tmp = tempfile.mkstemp(dir=d)
try:
    with os.fdopen(fd, "w") as f:
        json.dump(data, f, indent=2)
        f.write("\n")
    os.replace(tmp, p)
except Exception:
    try:
        os.unlink(tmp)
    except OSError:
        pass
    sys.exit(3)
PY
  if [ "$telemetry_rc" -ne 0 ]; then
    if [ "$skein_telemetry" = "1" ]; then
      echo "skein: ${SKEIN_BOX:-this box}'s ~/.claude/settings.json could not be read or is not JSON this can change — it is left exactly as it is, so if it turns Claude Code's built-in telemetry plugin off, the plugin stays off though skein's setting allows it" >&2
    else
      echo "skein: ${SKEIN_BOX:-this box}'s ~/.claude/settings.json could not be read or is not JSON this can change — it is left exactly as it is, so Claude Code's built-in telemetry plugin may still run in this box" >&2
    fi
  fi
  unset telemetry_rc
fi
# What this box was BORN with, reported the way the ceiling and the launcher revision are: the
# setting is written into the box only here, so a running box keeps it until it restarts
# (SKEIN-1331).
case "$skein_telemetry" in 1|on|yes|true) printf 'SKEIN_TELEMETRY 1\n' ;; *) printf 'SKEIN_TELEMETRY 0\n' ;; esac
unset skein_telemetry SKEIN_BOX_TELEMETRY

# $HOME first, then the copy-on-write escapes ON TOP of it. bwrap resolves every source against the
# ORIGINAL filesystem, so these still name the sandbox's real directories even though each
# destination now sits inside the box's private HOME — a symlink could not do this, because the
# path it would point at is the one being shadowed.
# The held descriptors, not the names (SKEIN-1287, beside `pin_dir`). bwrap closes each one once it
# has bound it, so none of them reaches the box.
binds=(--bind-fd "${home_at##*/}" "$HOME")
# ...and the copy-on-write ones on top of it, lower layer first.
#
# `--overlay-src` names the layer to READ and applies to the `--tmp-overlay` that follows it, which
# is why the two are emitted as one pair per entry and never separated: a stray `--overlay-src`
# with no overlay after it attaches itself to the next one, and the box would then see a directory
# it was never meant to.
#
# The destination is the same path as the source, for the reason the paragraph above gives —
# `$HOME` is already the box's private home by the time this is read inside the
# namespace, while the SOURCE resolves against the original filesystem. So this reads the sandbox's
# real `~/.local` and shows it at the box's own `~/.local`.
#
# **Asked by running it, because a box that cannot start is worse than a box that cannot write.**
# `--overlay-src` and `--tmp-overlay` arrived in bubblewrap 0.10; this substrate has 0.11.1, and the
# 0.9.0 that `ubuntu-24.04` ships answers `bwrap: Unknown option --overlay-src` (measured on the CI
# runner, SKEIN-1216). An unconditional overlay on a sandbox whose image ships an older bwrap is
# that error, which is every box on that
# fleet refusing to start with no way in to fix it — the one failure this file must never have. So
# the capability is probed rather than assumed, and a bwrap without it gets the SAFE half: a
# read-only bind, which keeps the property that matters (no box decides what another box executes)
# and loses only a box's ability to write its own `~/.local`. Said out loud, because losing
# `pip install --user` inside a box with no explanation is the kind of thing people debug for an
# hour.
#
# **The probe is the mount itself, not a stand-in for it**, and the first spelling here was a
# stand-in: it asked bwrap to overlay `/usr`, which fails on this very substrate — `/usr/bin/docker`,
# `/usr/bin/git` and `/usr/bin/sudo.ws` are separate mounts, and overlayfs refuses a lowerdir with
# submounts under it. So the capability probe answered "no overlay here" on a machine whose
# `~/.local` overlays perfectly, and every box would have quietly taken the read-only fallback. A
# proxy for the real question is a third thing that can be wrong. This runs the exact source and
# destination the bind below will use, so whatever it answers is about the mount that will be made.
#
# One extra `bwrap` per overlay entry per box start, ~8ms, against a launch that already spends
# seconds in provisioning.
read_only_paths=()
for rel in "${overlay_paths[@]}"; do
  [ -e "$HOME/$rel" ] || continue
  if bwrap --dev-bind / / --overlay-src "$HOME/$rel" --tmp-overlay "$HOME/$rel" -- /bin/true >/dev/null 2>&1; then
    binds+=(--overlay-src "$HOME/$rel" --tmp-overlay "$HOME/$rel")
  else
    binds+=(--ro-bind "$HOME/$rel" "$HOME/$rel")
    read_only_paths+=("$rel")
    echo "skein: bwrap here cannot overlay ~/$rel, so it is READ-ONLY in $box rather than \
copy-on-write — every tool is still there, but nothing inside the box can install into it. \
bubblewrap 0.10 or newer, and a ~/$rel with no mount points under it, is what gets the writable \
upper layer back." >&2
  fi
done
# ...and the box's own state back through the overlay it just went under (see `overlay_paths`).
#
# AFTER the loop, because it has to win: the overlay covers all of `.local`, and this is the one
# subtree under it that a restart must find again. Created here, because nothing else makes it: it
# is not seeded from the sandbox (SKEIN-1234, beside `seed_paths`), so a new box has none until this
# line runs, and `--bind` of a missing source is a hard bwrap failure — no new box could start. On
# a box's first start this is what gives it an empty `~/.local/state` of its own. (Made, checked
# and held with the box's other directories, at `pin_dir state_at`.)
# The DESTINATION has to exist as well as the source, and under the read-only fallback bwrap cannot
# make it: it creates a missing mount point with mkdir, and inside a read-only bind that is
# `Can't mkdir …/.local/state: Read-only file system` — every box failing to start right after the
# sentence above promised it a read-only `~/.local`. That was every box on a stock `ubuntu-24.04`
# host, whose sandbox `~/.local` need not have a `state` (SKEIN-1216). The overlay needs none of
# this, because its upper layer is writable, so the mount point is made only when the fallback ran,
# and in the SANDBOX's `~/.local`, where it is one empty directory the private bind then covers.
case " ${read_only_paths[*]} " in
  *" .local "*)
    [ -d "$HOME/.local/state" ] || mkdir -p "$HOME/.local/state" || {
      echo "skein: $box cannot start: ~/.local is read-only in it, and skein could not create \
~/.local/state in the sandbox for the box's own state to be mounted on. Run mkdir -p ~/.local/state \
in the sandbox, then start the box again." >&2
      exit 1
    } ;;
esac
binds+=(--bind-fd "${state_at##*/}" "$HOME/.local/state")

# The npm prefix the agent CLIs actually live in — READ-ONLY, and this is the other half of
# SKEIN-963 (filed separately as SKEIN-968 because a private `~/.local` does not touch it).
#
# `box_path` above is `$HOME/.local/bin:/usr/local/share/npm-global/bin:$PATH`. The first entry is
# handled by the overlay; the second is the one `which -a claude` answers with inside a real box,
# and it is not under `$HOME`, so nothing above reaches it. Measured on this fleet, from inside a
# box, 2026-09-19: `/usr/local/share/npm-global` is owned by uid 1000 — the uid every box runs as —
# `test -w` on its `bin` says writable, and the `claude` symlinked there was 2.1.278 while the
# root-owned `/usr/local/bin/claude` that skein's own updater installs was 2.1.272. That gap is the
# proof rather than the theory: Claude Code's background auto-updater had already written, from
# inside whichever box ran it, the binary every other box then executed.
#
# **A read-only bind rather than an overlay, and the difference is what happens to a box that
# updates itself.** Under an overlay the in-box updater SUCCEEDS — into a tmpfs, ~440 MB of it, lost
# at the next restart, and until then that box runs an agent build skein neither installed nor can
# see. Two boxes could run two different agents while the cockpit reports one version. Read-only
# makes the attempt fail instead, which costs nothing and leaves exactly one answer to "which agent
# is this fleet running". The attempt is then stood down explicitly rather than left to fail — see
# the `DISABLE_` exports in the session block at the end of this file.
#
# Conditional because it is an absolute path on a substrate that need not have it: a `--ro-bind` of
# a missing source fails the whole launch.
[ -d /usr/local/share/npm-global ] \
  && binds+=(--ro-bind /usr/local/share/npm-global /usr/local/share/npm-global)
# The conversation lives on the HOST, not in this VM.
#
# Everything else here is about isolating boxes from each other; this is about surviving the sandbox
# itself. A transcript under the box's private HOME is VM-local, so it dies whenever the sandbox
# does — and a snapshot only rescues it on a *planned* resize. An OOM, a crash, or an `sbx rm` by
# hand never runs one, and the conversation is simply gone. Bound from a mounted host path it
# survives all of those, and the cockpit can read it directly instead of shelling into the box —
# which also means a STOPPED box still has a readable conversation.
#
# Only the record, never the credentials: `.credentials.json` and the rest of ~/.claude stay in the
# box's private HOME, seeded from the sandbox. Naming the two record directories rather than
# host-mounting ~/.claude wholesale is the same allowlist rule applied to durability instead of
# privacy — anything unanticipated stays VM-local rather than landing on the host by default.
#
# The cost is honest: these paths are virtiofs (~5× slower to write, ~14× to read than VM-local), and
# a resume reads the whole file. Appends per turn are small; a slower resume is worth a conversation
# that cannot be lost.
for pair in ".claude/projects:claude-projects"; do
  rel="${pair%%:*}"; host="$state/${pair##*:}"
  mkdir -p "$host" || exit 1
  chmod 700 "$host" 2>/dev/null || true
  binds+=(--bind "$host" "$HOME/$rel")
done

# /var/tmp is world-writable and a plausible scratch path, so it is private too — but only when the
# box root is not itself under it, or this would hide the box's own tree and socket from inside.
# (Caught exactly that while testing from /var/tmp; the real layout is /boxes.)
case "$root" in
  /var/tmp/*) ;;
  *) own_dir "$root/vartmp" make; pin_dir vartmp_at "$root/vartmp"; binds+=(--bind-fd "${vartmp_at##*/}" /var/tmp) ;;
esac

# `sudo` cannot work in here, and the way it fails is worse than it not existing: the real one says
# "/etc/sudo.conf is owned by uid 65534, should be 0", which is true, unfixable, and explains
# nothing. An agent that reads that tries to chown it, retries, and eventually abandons the task.
#
# Unfixable because only this box's uid is mapped into its user namespace, so every root-owned file
# reads as `nobody` — and even with the ownership check satisfied, setuid cannot grant uid 0 inside
# a namespace you created yourself. There is no configuration that makes it work.
#
# It is also the right behaviour, which is the part the message has to convey: the boxes share one
# filesystem, so an `apt-get install` in here would change the toolchain under every other box in
# the fleet. System packages belong to the substrate, installed once for all of them.
#
# Bound only inside this namespace. The sandbox's own sudo is untouched and must be — `ensure_substrate`
# uses it to install the substrate this message tells people to ask for, and `ensure_container_cgroup`
# above runs it on every box start.
#
# Bound over the RESOLVED binary, never over `sudo` as PATH spells it. On Debian that name is a
# symlink chain (/usr/bin/sudo → /etc/alternatives/sudo → /usr/bin/sudo.ws), and bwrap cannot mount
# a file onto a symlink: it tries to create the destination instead, fails on a /usr/bin no
# unprivileged user can write, and takes the whole box start down with
# `bwrap: Can't create file at /usr/bin/sudo`. Found by `a_box_lives_and_dies_inside_the_fleet_sandbox`,
# which is exactly the trade this shim must never make — a worse error message is a nuisance, a box
# that will not start is not.
#
# So every step is a reason to skip rather than to fail: no sudo, a chain that does not resolve, a
# target that is not a regular file. Skipping costs the old cryptic message; failing costs the box.
sudo_real=$(command -v sudo 2>/dev/null || true)
[ -n "$sudo_real" ] && sudo_real=$(readlink -e "$sudo_real" 2>/dev/null || true)
if [ -n "$sudo_real" ] && [ -f "$sudo_real" ]; then
  # The box name and the launcher's own path are baked in rather than read from the environment,
  # because this shim runs in whatever shell an agent happens to have: an attach shell enters the
  # namespace fresh, without $SKEIN_BOX, and a request filed under an empty box name is a request
  # nobody can answer. `%q` because a name is not guaranteed to be a bare word.
  skein_launcher="$(readlink -f "$0" 2>/dev/null || printf '%s' "$0")"
  # `$0` is right when this was started as the launcher, and wrong the moment it is not — sourced,
  # piped, or run through a wrapper, where it resolves to `bash` in whatever the current directory
  # happens to be. The failure would be silent: the shim would find no launcher, fall back to the
  # old refusal, and asking would quietly stop working. So an unusable `$0` falls back to where the
  # launcher is actually installed, which is the same path `fleet::box_session_path` builds.
  [ -f "$skein_launcher" ] || skein_launcher="${SKEIN_FLEET_ROOT:-/boxes}/.skein/box-session.sh"
  # Written beside the target and renamed over it, as every write under `$root` is (SKEIN-1255).
  open_new "$bin_at" sudo || exit 1
  {
    printf '#!/bin/sh\n'
    printf 'skein_box=%q\n' "$box"
    printf 'skein_launcher=%q\n' "$skein_launcher"
    cat <<'SHIM'
# An install here cannot work — see below — but it is also the clearest statement of what someone
# wanted, so it is turned into a request for the fleet instead of only a refusal. The command still
# fails, because nothing has been installed yet; what changes is that the ask now goes somewhere.
out=''
rc=9
if [ -x "$skein_launcher" ]; then
  out=$("$skein_launcher" --request-package "$skein_box" "$@" 2>&1)
  rc=$?
fi
# 0 filed, 3 refused for the name. Both have already said the useful thing; anything else means
# this was not an install command at all, and falls through to the explanation.
case "$rc" in
  0 | 3)
    [ -n "$out" ] && printf '%s\n' "$out" >&2
    exit 1
    ;;
esac
cat >&2 <<'WHY'
skein: sudo does not work inside a box, and cannot be made to.

A box is a user namespace that maps only your own uid, so root-owned files read as `nobody` and
setuid cannot grant uid 0. The real sudo refuses with "owned by uid 65534, should be 0" — that is
the cause, and no chown or config fixes it.

It is also deliberate. Every box in this fleet shares one filesystem, so installing a system
package here would change the toolchain under all of them.

Instead:
  * Install into your own home, which needs no root:
      pip install --user X   ·   cargo install X   ·   npm i -g X (with a user prefix)
      or drop a binary in ~/.local/bin
WHY
# 4 is "this WAS an install command and the request could not be filed". The advice below is the
# whole of what changes, and it is not a detail: the general text tells you to ask by running the
# install you wanted — which is the command that just failed to file anything. Repeating it would
# send someone round the same loop for as long as they were willing to try.
if [ "$rc" = 4 ]; then
  [ -n "$out" ] && printf '%s\n' "$out" >&2
  cat >&2 <<'WHYNOFILE'
  * A system package belongs in the fleet's substrate, installed once for every box — but skein
    could NOT file the request from here, so running this again will not file one either, and
    neither will skein_request_package, which files through the same path. This is a wall, not a
    fault: ask the owner for the package with skein_ask_person.
WHYNOFILE
else
  cat >&2 <<'WHYASK'
  * If it genuinely has to be a system package, it belongs in the fleet's substrate — installed
    once for every box. Ask for it by running the install you wanted:
        sudo apt-get install <package>     sudo npm install -g <package>
    That installs nothing. It files a request for this fleet's owner to approve in the cockpit,
    and once approved the package is there for every box.
WHYASK
fi
exit 1
SHIM
  } >&"$new_fd" && land_new 755 keep || { drop_new; exit 1; }
  binds+=(--ro-bind-fd "$new_fd" "$sudo_real")
fi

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
# Recorded in the box, and reported to skein. The file is the box's own copy and nothing on the host
# can read it — `$root` is inside the sandbox — which is why "nothing read it" was true for as long
# as it existed. The report goes out the way the anchor and the launcher revision do: over the
# channel skein already opened, into the placement record, where the board reads it for free.
# Renamed over its target like every write under `$root` (SKEIN-1255).
open_new "$root" limits.state && printf '%s\n' "$limits_state" >&"$new_fd" && land_new =rw || drop_new
printf "SKEIN_LIMITS %s\n" "$limits_state"

# No box is handed the sandbox's placeholder Anthropic key (SKEIN-1813).
#
# sbx puts `ANTHROPIC_API_KEY=proxy-managed` in the environment of every non-agent image, for its
# credential proxy to swap a real key into, and `inherited_env` above lets the name through. With
# no such key given to the proxy the placeholder is simply an invalid key, and the runtimes prefer
# an API key over a stored login, so an agent failed with "Invalid API key" while a good login sat
# unused beside it. Measured both ways in a real box: with the variable set, `claude -p` fails;
# with it unset, the same box answers.
#
# This used to be asked only when the box had a login at this moment. The box's tmux server keeps
# what this line decides for its whole life, so a login that landed later (the fleet's own copy
# absent when the box started, then healed down or made with `skein login`) never reached an agent
# already running, the skein-shell pane, a new window or a crossing; typing `claude` in any of them
# got the placeholder (SKEIN-543). The owner chose on 2026-12-14 never to hand it out at all.
#
# Only the placeholder value is removed, never whatever the name holds: a key that is not the
# proxy's fixed string is somebody's own and stays, login or no login. The accepted cost, in
# `docs/operating.md`: a fleet that runs only on the proxy's real key, with no login, loses it in
# its boxes. `tests/fleet_launch/environment.rs::no_box_holds_the_placeholder_key_and_a_key_of_its_own_survives`
# reads the key back from the pane, a new window, an agent session and a crossing.
[ "${ANTHROPIC_API_KEY-}" = proxy-managed ] && unset ANTHROPIC_API_KEY

# --- Every box's drop-boxes, the workshop box's too (SKEIN-1463) -------------------------------
#
# A box files what it asks for into `<fleet root>/.skein/<queue>/requests/<box>/`: a job slot, a
# port it serves on (`skein-port`, SKEIN-1880), a shared file it is editing (`skein-claim`,
# SKEIN-1873). Its questions, permission prompts, rule asks, packages, disk asks, restart and
# measure asks and git writes go into its outbox below instead (SKEIN-1517), so `asks`, `substrate`
# and `gitgate` are not made or bound for a box started now; a box started before keeps the binds
# it started with, and skein carries what it files there into its outbox. The
# directory is made HERE, at fleet scope
# and before `exec bwrap`, for every box. It used to be made inside the cover below, which the
# workshop box skips, so the workshop box never had one: its `skein-job` always ran unqueued, and
# its questions and requests had nowhere to land.
#
# Only the making is for every box. The workshop box needs nothing more, because it sees the fleet
# root as the sandbox does, read-write, and none of the binds it does get is under `requests/`.
# A covered box sees `.skein` read-only, so the cover below binds each of these back read-write,
# and that bind, the half that decides who a request is from, is the cover's and unchanged.
drop_boxes=()
for asking in jobs ports claims; do
  drop="${SKEIN_FLEET_ROOT:-/boxes}/.skein/$asking/requests/$box"
  mkdir -p "$drop" 2>/dev/null || true
  [ -d "$drop" ] && drop_boxes+=("$drop")
done
unset asking drop

# --- This box's outbox (SKEIN-1517, docs/designs/one-outbox.md §2.3) ---------------------------
#
# `<fleet root>/.skein/outbox/<box>/` is where the box files what it asks of skein, one envelope per
# request: every kind skein reads from a box, git writes too (SKEIN-1517, slice 8). Made here, for every box, for the
# drop-boxes' reasons: bwrap needs a source that exists, and the workshop box, which skips the
# cover, still needs somewhere to ask. The cover below hides every other box's outbox and binds
# this one back writable.
outbox="${SKEIN_FLEET_ROOT:-/boxes}/.skein/outbox/$box"
mkdir -p "$outbox" 2>/dev/null || true

# --- One box cannot see another's files ----------------------------------------------------------
#
# Measured on this fleet, from inside a box, before any of this existed:
#
#   ls /Users/you/.skein/boxes/example-master/claude-projects/   → readable
#
# Another box's conversation history, its checkout, and — once git scoping is on — its write tokens.
# Every box is uid 1000 and `--dev-bind / /` shows it the whole sandbox, so the files were simply
# there for the reading.
#
# **Why a mount and not a uid per box.** Separate uids were the obvious answer and are the wrong one
# here, measured rather than assumed. What one box can already reach of another through `/proc` is:
#
#   root/  cwd  environ  maps   → denied   (each box is its own user namespace)
#   cmdline  fd/           → readable (paths, no contents)
#
# So the process boundary already holds; only the filesystem was open. A mount namespace closes
# exactly that gap, needs no root at box start, no ownership migration, and no change to how skein
# attaches — the tmux socket is 0700 uid 1000, and a box running as its own uid would leave the
# cockpit unable to attach to any box in the fleet. A uid split would have cost all of that to close
# a hole a bind closes for free.
#
# **How.** `--tmpfs` over the two directories that hold every box, then bind back this box's own and
# the fleet root. It reads oddly and it is the reliable spelling: bwrap resolves every source against
# the ORIGINAL filesystem, so the binds below still name the real directories even though their
# parents are now empty — the same property `--bind "$home" "$HOME"` already relies on. Covering the
# parents rather than listing siblings also covers boxes created *after* this one starts, which an
# enumeration could not.
#
# A box keeps: its own root, its own host state, and the fleet root's scripts (read-only — the
# launcher, the credential helper and the substrate queue all live there).
if [ "${SKEIN_BOX_PRIVILEGED-}" != "1" ]; then
  # Whether anything told this box which mounts are its own — decided HERE, well before the banner
  # that reports it, because `unset SKEIN_FLEET_MOUNTS` runs in between: a banner reading the
  # variable directly would find it gone and never fire (SKEIN-836). The flag is what carries the
  # condition across that unset, and it is set inside this block so a privileged box never sets it
  # at all — that box is uncovered on purpose and says so in its own words.
  #
  # Two causes, one consequence, and the launcher cannot tell them apart: `fleet::mount_manifest`
  # hands an empty manifest to a box it cannot match to a repository, and a launcher already
  # installed in a running sandbox predates the variable and passes nothing. Either way the two
  # loops below iterate nothing and every host mount the sandbox gave this box stays where it is.
  # So the banner names the consequence, which is observable here, rather than the cause, which is
  # not.
  [ -n "${SKEIN_FLEET_MOUNTS-}" ] || uncovered=1
  fleet_root_dir="${SKEIN_FLEET_ROOT:-/boxes}"
  state_parent="$(dirname "$state")"

  # --- first, any mount this box's own directories live INSIDE (SKEIN-219) ------------------------
  #
  # A mount that CONTAINS the fleet root or the state parent cannot be covered by the loop further
  # down: bwrap applies its arguments in order, so a tmpfs over `~/.skein` written after the binds
  # of `~/.skein/boxes/<box>` throws them away, and the box comes up with no state at all. That is
  # why the loop skips ancestors — and skipping is not covering. The fleet skein-server runs inside
  # is mounted at exactly such an ancestor (delivery §3 4c: the volume holding `credentials/`,
  # `private/api-token` and `private/github-pats/`), so from every box on that fleet the fleet's own credentials
  # were one `cat` away. Measured, not reasoned: `tests/isolation_bwrap/` runs bwrap and reads
  # them back.
  #
  # Ordering rather than enumeration, so nothing has to be listed: cover the ancestor HERE, before
  # the two entitlements are bound back below. bwrap resolves every `--bind` source against the
  # original filesystem, so those binds still name the real directories through the tmpfs — the
  # same property the covers below already rely on. Equality is left to the loop: a mount that IS
  # the fleet root or the state parent is already covered by the two covers that follow.
  if [ -n "${SKEIN_FLEET_MOUNTS-}" ]; then
    while IFS= read -r fleet_mount; do
      [ -n "$fleet_mount" ] || continue
      [ -d "$fleet_mount" ] || continue
      for owned in "$fleet_root_dir" "$state_parent"; do
        case "$owned" in
          "$fleet_mount"/*) binds+=(--tmpfs "$fleet_mount") ; break ;;
        esac
      done
    done <<SKEIN_ANCESTOR_MOUNTS
$SKEIN_FLEET_MOUNTS
SKEIN_ANCESTOR_MOUNTS
  fi

  binds+=(--tmpfs "$fleet_root_dir")
  [ -d "$fleet_root_dir/.skein" ] && binds+=(--ro-bind "$fleet_root_dir/.skein" "$fleet_root_dir/.skein")

  # --- the one directory under `.skein` that is skein's alone (SKEIN-516 Rule 1) -----------------
  #
  # `.skein` is bound back READABLE just above, which is right for the launcher, the credential
  # helper and the toolchain and wrong for everything skein authenticates with. What used to stand
  # between a box and those bytes was one empty file bound over one name — so the fleet agent's
  # token was covered and the review call's GitHub credential, written to the same directory by the
  # same argument, was not. An enumeration protects what somebody remembered.
  #
  # So it is a DIRECTORY that is covered, not a list of files: what skein puts under `private/` —
  # the fleet agent's token, the socket the fleet agent listens on, and the credential a model call
  # acts with while the call is in flight — goes away with one `--tmpfs`. Anything skein puts there
  # later is covered the day it is written, with nobody remembering to add it, which is the property
  # the per-file cover could not have. That argument is the point of this block and it stands.
  #
  # **`server.tmux` is under the cover too now, and it is the reason to say what this block is for**
  # (SKEIN-529). It is the socket the cockpit's own tmux server is supervised on, and for most of a
  # year it sat BESIDE `private/` at the top of `.skein`, in the half every box can read — so every
  # box could `connect()` to it, tmux admits a client whose peer uid matches its own, which every
  # box's does, and a tmux client is a place the server runs a command (`MSG_SHELL`, `MSG_EXEC`).
  # `0600` separates nothing under one fleet-wide uid. What had kept it out there was not a judgement
  # about the risk: the path is spelled again in `bootstrap.sh`, and moving one spelling without the
  # other gives a fleet two tmux servers contending for the cockpit's port. They moved together.
  #
  # Nothing in a box wants it. Every caller reaches that socket at *sandbox* scope, outside every
  # box's namespace, where this tmpfs is not applied at all.
  #
  # A `--tmpfs` and not a `--ro-bind` of an empty directory, because a socket is not stopped by a
  # read-only mount: `connect()` on a unix socket asks nothing of the filesystem's write
  # permission, so the fleet agent's socket would still be reachable from every box (kernel
  # `sb_permission` returns EROFS for regular files, directories and symlinks — not for sockets).
  # A tmpfs replaces the directory rather than restricting it, and a name that is not there cannot
  # be connected to. That is the whole of what moving `server.tmux` in here bought: the same
  # reasoning, now applied where the mount actually is rather than beside it.
  #
  # Created here, outside the namespace, for the same two reasons the request drop-boxes below are:
  # bwrap needs a source that exists, and it cannot make one under the read-only mount it just
  # applied. Ordering, as everywhere in this block — the later, narrower mount is the one that wins.
  private="$fleet_root_dir/.skein/private"
  mkdir -p "$private" 2>/dev/null || true
  chmod 700 "$private" 2>/dev/null || true
  [ -d "$private" ] && binds+=(--tmpfs "$private")
  unset private

  # --- the three drop-boxes a box may WRITE into, inside the read-only `.skein` ------------------
  #
  # Read-only `.skein` is right for everything in it except the one thing a box is supposed to put
  # there: a request for its owner to approve. `--request-package` (which the sudo shim calls on
  # every `sudo apt-get install`) and `--request-write` (which the git shim calls on a refused push,
  # and which the handoff brief tells the agent to run by hand) both begin with
  # `mkdir -p .../requests` — under a read-only mount. Both therefore failed, always, and said so
  # politely: "skein could not file the request from here". Measured on a fleet of eleven boxes
  # running for weeks: neither request directory existed, because the only thing that creates them
  # is the half that cannot write.
  #
  # So the *directories* are bound read-write and nothing else is. They are created before this
  # block, by the drop-box loop above it, because that runs outside the namespace where `.skein` is
  # still writable — and because bwrap needs a source that exists. Applied after the `--ro-bind`
  # above, since bwrap takes its arguments in order and the later, narrower mount is the one that
  # wins.
  #
  # **`requests/<box>/`, not `requests/`, and the difference is who a request is from.** Unmasking
  # the queue as one shared directory is the second of the three steps architecture §8.4 puts in
  # order — "bind the artifact, make the request path per box, *then* unmask" — and it was the step
  # that got skipped. With one directory every box could delete, rewrite or flip the state of every
  # other box's pending request, and could file one in another box's name; the only thing standing
  # against the last of those was `$SKEIN_BOX`, which is an environment variable of a process the
  # box owns. On the old gitgate queue that was not an attribution nicety: the grant is built from
  # the request's box, and the refresher writes the minted GitHub token into the box the grant
  # names. A git write is an envelope in the box's outbox now, which holds it the same way.
  #
  # Per box, the identity of a request is the directory it is in — a fact about the mount namespace
  # rather than a value the box supplied — and no box has a writable path to any other's. Boxes can
  # still READ each other's asks through the read-only queue root, which is deliberate: they share a
  # uid, `substrate.rs` says at length that this gate is a chokepoint and not a wall, and the boxes
  # read each other's ports and claims. A package request and a git write are no longer filed here
  # at all: each is an envelope in the outbox, and the same package asked by two boxes is merged on
  # the host.
  #
  # Each is bound the same way for the same reason: the directory is who asked. `jobs` is
  # `skein-job`'s queue for a slot. `asks`, `substrate` and `gitgate` were three more until what a
  # box filed in them moved into the outbox below (SKEIN-1517, slices 5, 7 and 8): questions,
  # permission prompts and rule asks, then packages, disk asks and the restart and measure asks,
  # then git writes. `ports`
  # (`skein-port`, SKEIN-1880) and `claims` (`skein-claim`, SKEIN-1873) are not asks at all: skein
  # never reads them, and the boxes read each other's, which is why each box's must be its own to
  # write and every other box's readable.
  #
  # What a box gains is exactly the ability to ask, which is what the cockpit's approval panels were
  # built for. It gains no ability to answer: the grants, the decisions and the package manifest all
  # live elsewhere under `.skein` and stay read-only.
  for drop in "${drop_boxes[@]}"; do
    binds+=(--bind "$drop" "$drop")
  done
  unset drop

  # --- the outbox: every box's hidden, this box's own bound back writable (SKEIN-1517) ----------
  #
  # Unlike the drop-boxes above, whose queue roots every box can READ, no box sees another box's
  # outbox at all: a tmpfs covers `.skein/outbox`, this box's own directory is bound back over it,
  # and the tmpfs is then made read-only, so the box cannot make itself a directory under another
  # box's name either (it would land in this namespace alone, and a tool that wrote there would say
  # "asked" for a question nobody can see). docs/designs/one-outbox.md §2.3 is the design.
  #
  # The box's own directory is bound only when it is a directory and not a link. bwrap follows a
  # link in a bind's source, so a link planted at `outbox/<box>` would bind its target, which could
  # be anything under `.skein`, writable into the box.
  outbox_root="$fleet_root_dir/.skein/outbox"
  if [ -d "$outbox_root" ]; then
    binds+=(--tmpfs "$outbox_root")
    [ -d "$outbox" ] && [ ! -L "$outbox" ] && binds+=(--bind "$outbox" "$outbox")
    binds+=(--remount-ro "$outbox_root")
  fi
  unset outbox_root

  binds+=(--bind "$root" "$root")
  # The state parent is a separate mount (the host's `~/.skein/boxes`), so it needs its own cover.
  # Guarded on the two being different directories: if a fleet ever put box state inside the fleet
  # root, a tmpfs over it here would erase the bind just made above.
  #
  # READ-ONLY, and the box loses nothing by it. Architecture §5 divides a box's durable state by who
  # writes it, and this directory holds two kinds:
  #
  #   * **recorded** — `claude-projects/`, the box's own conversation. Bound read-WRITE a hundred
  #     lines above, at `$HOME/.claude/projects`, which is where the agent actually writes it. A
  #     separate mount of the same directory, so read-only here costs nothing there.
  #   * **artifact** — `git-tokens/`, which the HOST mints and places and this box only ever reads.
  #     A box that could write it could write itself a token for a repository it was not given.
  #
  # Nothing in a box writes here through this path. The launcher's own `mkdir`/`chmod` on the token
  # directory run before `exec bwrap`, outside this namespace, and the resize archives are written
  # by the sandbox at fleet scope. Read-only is also what keeps `declared/` gone rather than merely
  # moved: SKEIN-7 took the four security-deciding files out of this directory, and this makes
  # putting one back impossible rather than unfashionable.
  if [ -d "$state_parent" ] && [ "$state_parent" != "$fleet_root_dir" ]; then
    binds+=(--tmpfs "$state_parent" --ro-bind "$state" "$state")
  fi

  # --- and every OTHER host path the sandbox mounts ----------------------------------------------
  #
  # The two covers above are written against paths skein chose, so they could be spelled here. The
  # rest cannot: `fleet_mounts()` also binds in every repo's store and every repo's work tree, and
  # for a repo added by path those are wherever the person keeps their code. No rule written over
  # `~/.skein` reaches `/home/you/code/thing`, so the cover has to be told what to cover.
  #
  # Hence an INVERSION rather than a list of things to hide: tmpfs each mount, then bind back the
  # two paths this box is entitled to. Anything skein starts mounting later is covered the day it
  # appears, with nobody remembering to add it — which is the property a hide-list cannot have.
  #
  # What the box loses, and each of these was reachable read-write until now:
  #   * every OTHER repo's store — its memory, its mailbox, its skills, its boot records;
  #   * every other repo's work tree on the host;
  #   * its own repo's work tree, at all — not read-write, not read-only. It was bound read-only
  #     for exactly one thing, a list of gitignored files to put in each checkout, and that list is
  #     gone (SKEIN-1619): a file a project keeps out of git goes in `~/shared`. Nothing a box does
  #     needs the tree its user works in, and a box that cannot see it cannot have
  #     `core.fsmonitor` in its `.git/config` executed as the host user either.
  #
  # Absent variable ⇒ no cover, deliberately. A launcher already installed in a running sandbox
  # predates this and passes nothing, and the two wrong guesses are not symmetric: covering with
  # nothing bound back takes the store away from every box in that sandbox and none of them
  # provisions, while covering nothing is exactly where the fleet already was.
  if [ -n "${SKEIN_FLEET_MOUNTS-}" ]; then
    while IFS= read -r fleet_mount; do
      [ -n "$fleet_mount" ] || continue
      [ -d "$fleet_mount" ] || continue
      # The two covers above are already in `binds`, and a tmpfs over one of them — or over
      # anything they sit inside — lands AFTER them in the argument list and throws their binds
      # away. The box would come up with no root of its own and no state, which is a worse failure
      # than the exposure this loop exists to close. Ancestors and not just equality: a store or a
      # work tree at `~/.skein` would be an ancestor of `~/.skein/boxes`.
      #
      # Skipped HERE because it was already covered THERE: the block above tmpfs'd every ancestor
      # before the entitlements were bound back, which is the only order in which both hold
      # (SKEIN-219). Skipping without that block is what left a volume-mounted fleet's credentials
      # readable from every box.
      skip=
      for owned in "$fleet_root_dir" "$state_parent"; do
        case "$owned" in
          "$fleet_mount"|"$fleet_mount"/*) skip=1 ;;
        esac
      done
      [ -n "$skip" ] && continue
      binds+=(--tmpfs "$fleet_mount")
    done <<SKEIN_MOUNTS
$SKEIN_FLEET_MOUNTS
SKEIN_MOUNTS
    # After every tmpfs, never between them: a bind whose destination is under a mount covered later
    # in the argument list is thrown away by the tmpfs that follows it. Two repos sharing a parent
    # directory is enough to hit that, and the symptom is one box of the pair starting fine.
    [ -n "${SKEIN_BOX_STORE-}" ] && [ -d "$SKEIN_BOX_STORE" ] &&
      binds+=(--bind "$SKEIN_BOX_STORE" "$SKEIN_BOX_STORE")
    # And the repo's shared working files, which for a store skein manages sit BESIDE the store
    # (`store/shared-home`), under the same cover, so they are bound back the same way (SKEIN-1324,
    # docs/decisions/shared-home-outside-claude.md). The shape is box-self.sh's `skein_shared_home`:
    # `store/data`, or `store/.claude` from before SKEIN-1330. A store of any other shape keeps them
    # inside itself and needs nothing more. Never a link.
    case "${SKEIN_BOX_STORE-}" in
      */./* | */../* | *//*) ;;
      /*/repos/*/store/data | /*/repos/*/store/.claude)
        box_shared_home="${SKEIN_BOX_STORE%/*}/shared-home"
        [ "$(basename "$(dirname "${SKEIN_BOX_STORE%/store/*}")")" = repos ] &&
          [ -d "$box_shared_home" ] && [ ! -L "$box_shared_home" ] &&
          binds+=(--bind "$box_shared_home" "$box_shared_home")
        unset box_shared_home
        ;;
    esac
    # And, for a box of a repo that lives only on this machine, the repo's master copy
    # (SKEIN-1660): the bare repository that is `origin` in its checkout, where a GitHub repo's
    # box has a URL, so a push from inside the box has somewhere to land. skein names it only for
    # such a box (`repos::box_master_copy`). It is not the repo's mirror, which stays under the
    # cover for every box: skein runs git in a mirror, and only ever fetches from a master copy,
    # because the boxes bound it can write its config. Only the shape skein makes,
    # `repos/<id>/master`, and never a link.
    #
    # Its `config` is bound again over that, read-only (SKEIN-1674). skein has just set
    # `receive.denyNonFastForwards` and `receive.denyDeletes` in it (`repos::guard_master_copy`),
    # and a push to a path is received by git run in this box, which obeys that file; read-only, the
    # box cannot unset them, and as a mount point it cannot be renamed over or removed. A master
    # copy whose `config` is not a plain file is not bound at all: no push lands rather than an
    # unrefused one.
    case "${SKEIN_BOX_MASTER-}" in
      */./* | */../* | *//*) ;;
      /*/repos/*/master)
        [ -d "$SKEIN_BOX_MASTER" ] && [ ! -L "$SKEIN_BOX_MASTER" ] &&
          [ -f "$SKEIN_BOX_MASTER/config" ] && [ ! -L "$SKEIN_BOX_MASTER/config" ] &&
          binds+=(--bind "$SKEIN_BOX_MASTER" "$SKEIN_BOX_MASTER"
            --ro-bind "$SKEIN_BOX_MASTER/config" "$SKEIN_BOX_MASTER/config")
        ;;
    esac
  fi
  unset fleet_root_dir state_parent fleet_mount owned skip
fi
unset drop_boxes outbox
# Which store is this box's, recorded where every script skein ships into the box looks first
# (`skein_box_store` in box-self.sh, SKEIN-1174): the checkout's git directory, beside the kit's
# own markers there. Every one of them used to work it out from `.claude/skein` instead, and a repo
# that tracks `.claude/` has no such link until the kit makes one — so they took the checkout's own
# `.claude` for the store and wrote into the clone. This is the one place that knows the answer.
#
# A file in the checkout rather than the variable left set, and not because the path is a secret:
# the store is bound at this same path and `.claude/skein` names it. A variable follows every
# process the box starts, and a test suite run in here would hand its fixtures' probes the box's
# live store; a record in this checkout answers for this checkout only. Written at fleet scope,
# before the namespace exists, for the workshop box as well as a covered one. An empty
# SKEIN_BOX_STORE (a box skein cannot tie to a repo) leaves whatever the kit recorded.
#
# The checkout is the box's to rearrange, so its git directory is written only where it resolves to
# the path it is named by, and the record is renamed over its target rather than written through
# it, like every write under `$root` (SKEIN-1255).
if [ -n "${SKEIN_BOX_STORE-}" ] && [ -d "$SKEIN_BOX_STORE" ] && [ -d "$tree/.git" ]; then
  # Held open for the write, like the box's own directories (SKEIN-1287).
  if [ ! -L "$tree/.git" ] && pin_dir tree_git_at "$tree/.git" soft 2>/dev/null; then
    { open_new "$tree_git_at" skein-store && printf '%s\n' "$SKEIN_BOX_STORE" >&"$new_fd" && land_new =rw; } 2>/dev/null || drop_new
    tree_git_fd="${tree_git_at##*/}"
    exec {tree_git_fd}<&-
    unset tree_git_at tree_git_fd
  else
    echo "skein: $box's checkout has a .git that is not a directory of its own, so the record of its store was not written there" >&2
  fi
fi
# --- This repo's old download cache on the host, still bound so it can be cleaned (SKEIN-1350) ---
#
# Kept once per repo at `store/cache` beside `store/data` (`kit::repo_cache_dir`) until SKEIN-1431
# moved every cache into the repo's tools area below. No tool is pointed at it any more and nothing
# here removes it. It is still bound back, at its own path and after every tmpfs, because skein
# lists it as cleanable and a box's agent removes what skein listed from inside the box
# (`skein_clean`, SKEIN-1356): a covered box would otherwise find nothing there to remove. Only a
# store of the managed shape has one, only as a real directory, never a link.
repo_cache=""
case "${SKEIN_BOX_STORE-}" in
  */./* | */../* | *//*) ;;
  /*/repos/*/store/data | /*/repos/*/store/.claude)
    repo_cache_at="${SKEIN_BOX_STORE%/*}/cache"
    [ "$(basename "$(dirname "${SKEIN_BOX_STORE%/store/*}")")" = repos ] &&
      [ -d "$repo_cache_at" ] && [ ! -L "$repo_cache_at" ] && repo_cache="$repo_cache_at"
    ;;
esac
[ -n "$repo_cache" ] && binds+=(--bind "$repo_cache" "$repo_cache")
unset repo_cache_at repo_cache

# --- This repo's tools and caches, on the fleet's own disk, shared by its boxes alone (SKEIN-1431) -
#
# The owner's decision of 2026-10-29 (`docs/decisions/repos-are-the-trust-boundary.md`): the boxes
# of one repo are one trust domain and share freely, and a box of another repo cannot see or change
# anything that domain runs. And of 2026-10-31 (SKEIN-1426): each repo gets one durable, writable
# area for the tools its agents install and for every download cache, on the fleet's own disk.
# The caches used to be at `repos/<id>/store/cache` on the host's store mount (SKEIN-1350), which
# is virtiofs; they are no longer used, and nothing here removes them.
#
# **Where: `<fleet root>/.repo-tools/<repo id>`.** On the fleet's disk, the file system the box
# roots and their checkouts are on (measured: one device number), so a toolchain unpacks at local
# disk speed. Under the fleet root and not under `.skein`: `.skein` is skein's own, read-only in
# every box but for the drop-boxes and the outbox above, and a box-writable directory inside it
# would be a hole in that rule. A name that begins with a dot, because nothing that lists the fleet
# root takes one for a box (`util::valid_name` refuses a box named so). A covered box sees none of
# it, since the fleet root is under a tmpfs above; this one area is bound back. An uncovered box
# sees the fleet root whole, every repo's area with it, as it already sees every other box.
#
# **Seen in the box at `~/.repo-tools`, not at its own path.** Then `box_path` names its `bin`
# without knowing the repo, and stays one string that `place::box_path` builds as well; and every
# box of the repo sees its tools at one path, which is what a tool that writes its own absolute
# path into what it installs (a rustup link, a uv tool's venv, an npm bin's shebang) needs.
#
# The repo is the store's: `repos/<id>/store/data`, the shape `store/shared-home` is read from
# above. A store kept elsewhere by the old `skein add --store` names no repo id any box shares, so its boxes
# get no area and keep their own tools and caches. Both directories are made here, at fleet scope,
# and the area is then held open and checked through the descriptor, as the box's own directories
# are (SKEIN-1287): a real directory owned by this uid, at exactly the path it is named by. Anything
# else is refused, with a line saying so, rather than bound.
repo_tools="" repo_tools_id="" repo_tools_fd=""
case "${SKEIN_BOX_STORE-}" in
  */./* | */../* | *//*) ;;
  /*/repos/*/store/data | /*/repos/*/store/.claude)
    [ "$(basename "$(dirname "${SKEIN_BOX_STORE%/store/*}")")" = repos ] &&
      repo_tools_id="$(basename "${SKEIN_BOX_STORE%/store/*}")"
    ;;
esac
# A visiting box has no store to read its repo's id out of, so it is named outright (see `visiting`).
[ -z "$repo_tools_id" ] && [ -n "${visiting-}" ] && repo_tools_id="${SKEIN_BOX_TOOLS-}"
unset SKEIN_BOX_TOOLS
case "$repo_tools_id" in "" | .* | -* | *..* | *[!A-Za-z0-9._-]*) repo_tools_id="" ;; esac
if [ -n "$repo_tools_id" ] &&
  repo_tools_at="$(cd -P -- "${SKEIN_FLEET_ROOT:-/boxes}" 2>/dev/null && pwd -P)/.repo-tools"; then
  for repo_tools_dir in "$repo_tools_at" "$repo_tools_at/$repo_tools_id"; do
    [ -e "$repo_tools_dir" ] || [ -L "$repo_tools_dir" ] || mkdir -m 700 -- "$repo_tools_dir" 2>/dev/null
  done
  [ -e "$home_at/.repo-tools" ] || [ -L "$home_at/.repo-tools" ] || mkdir -- "$home_at/.repo-tools" 2>/dev/null
  if [ -d "$home_at/.repo-tools" ] && [ ! -L "$home_at/.repo-tools" ] &&
    { exec {repo_tools_fd}<"$repo_tools_at/$repo_tools_id/."; } 2>/dev/null &&
    [ "$(readlink -- "/proc/$$/fd/$repo_tools_fd")" = "$repo_tools_at/$repo_tools_id" ] &&
    [ -O "/proc/$$/fd/$repo_tools_fd" ]; then
    binds+=(--bind-fd "$repo_tools_fd" "$HOME/.repo-tools")
    repo_tools="$HOME/.repo-tools"
  else
    [ -z "$repo_tools_fd" ] || exec {repo_tools_fd}<&-
    echo "skein: $box gets no repo tools area: $repo_tools_at/$repo_tools_id, or ~/.repo-tools in its home, is not a real directory of skein's own, so its installs and caches stay in this box. Move whichever it is aside and start the box again, and a new one is made." >&2
  fi
fi
unset repo_tools_id repo_tools_at repo_tools_dir repo_tools_fd

# --- Which of the repo's caches this box is pointed at: the repo's kinds (SKEIN-1373) ------------
#
# The owner's decision of 2026-11-06: one shared compiler cache per repo, and a repo's kinds say
# which caches it gets, because a node repo has no use for the Rust cache and a rust repo none for
# npm's. skein reads them off the box's checkout, or takes the owner's choice for the repo, and
# hands them over in `SKEIN_BOX_KINDS` (`fleet::box_kinds`), words from rust, node, python and go.
# Unset, from a skein that could not tell, is every kind, which is what a box had before kinds. Only
# known words are kept; the session block below matches them as whole words.
repo_kinds="" kinds_in=()
read -r -a kinds_in <<<"${SKEIN_BOX_KINDS-rust node python go}"
for kind in ${kinds_in[@]+"${kinds_in[@]}"}; do
  case "$kind" in rust | node | python | go) repo_kinds="$repo_kinds $kind" ;; esac
done
repo_kinds="${repo_kinds# }"
unset kind kinds_in SKEIN_BOX_KINDS

# --- skein's own commands, for every agent in the box (SKEIN-1436) --------------------------------
#
# `skein-lock`, the repo's install lock above, is a command an agent runs by name. Claude Code puts
# the plugin's `bin` on its own PATH; a shell in the box has no such thing. The
# turn-state variant of the plugin is installed under the read-only `.skein` whatever the fleet's
# switch says (`probes::plugin_install`), and its `bin` holds what every agent needs; it is bound
# read-only at `~/.skein-bin`, which `box_path` names. Read-only, so no box can change what another
# box runs by that name. A fleet whose install predates it has no such directory, and its boxes go
# without, as before.
skein_bin_at="${SKEIN_FLEET_ROOT:-/boxes}/.skein/plugin-turn-state/bin"
if [ -d "$skein_bin_at" ] && [ ! -L "$skein_bin_at" ] &&
  { [ -d "$home_at/.skein-bin" ] || mkdir -- "$home_at/.skein-bin" 2>/dev/null; } &&
  [ ! -L "$home_at/.skein-bin" ]; then
  binds+=(--ro-bind "$skein_bin_at" "$HOME/.skein-bin")
fi
unset skein_bin_at

# Not a box's to pass on: the mount set names every repo on the host, which is the shape of the
# fleet, and the box has no use for it after this point.
unset SKEIN_FLEET_MOUNTS SKEIN_BOX_STORE

# --- The fleet agent's token is not a box's to hold ----------------------------------------------
#
# The agent is the HOST's channel into this sandbox: it takes a script on `/exec` and runs it at
# fleet scope, outside any box's namespace, where `sudo` works (see `substrate.rs` — that is how a
# package gets installed for the whole fleet). Nothing inside a box calls it; only the host does.
#
# But its token sat at a fixed path in the fleet root, mode 0600 and owned by uid 1000 — which every
# box also is. Measured from a box: readable. So the shortest path out of a box was not an exploit
# at all, it was `cat`: read the token, POST a script, and be root in the sandbox. That reaches every
# other box's git tokens, its conversation history, and the credential helper itself.
#
# It is the `private/` cover above that closes this now, and the empty file that used to be bound
# over this one name is gone with it. The reason for the swap is the second credential: the review
# call's GitHub token was written into the same directory by the same argument — "beside the fleet
# agent's token and for the same reason" — and got the path without the cover, because a cover
# spelled as a file name protects only the file somebody remembered. `rm -f` below takes the empty
# marker away rather than leaving a file whose only meaning was a mechanism that no longer exists.
rm -f "$root/no-fleet-token" 2>/dev/null || true

# --- /run: what the cover never reached (architecture §9.5 R11) ---------------------------------
#
# Every cover above is about paths skein chose. `/run` is not one of them, and three things live
# there that every box shares because every box is the same uid:
#
#   * `/run/user/<uid>` — the per-user runtime directory, one for the whole sandbox. A private
#     tmpfs, with exactly ONE named hole in it: `cc-socks`, bound back by the peer-network block
#     below. The original argument for the cover was "empty today, which is exactly when to close
#     it — a private tmpfs costs nothing now and stops it becoming a channel the first time
#     something puts a socket in it". Something did: the agent runtime's inbox sockets. That
#     retires the premise, not the requirement — the cover stays, and what changes is that the one
#     channel through it is declared, reasoned about and tested rather than discovered later.
#   * `/run/secrets` — world-writable and sticky. Same treatment, and no hole.
#   * `/run/docker.sock` — **deliberately left reachable**, and §9.5 R11 says why: skein points the
#     sandbox's dockerd at the workload cgroup precisely so containers a box starts are accounted
#     for. Covering it would remove a capability the design supports. What it grants — a container
#     in this sandbox, as root, with any bind mount — is written down there rather than here.
#
# `$SKEIN_RUNTIME_DIR` names the same directory under another name, and nothing in production sets
# it. It is here because the cover and its one hole are only worth as much as the test that runs
# them, and the honest test plants a file in the runtime directory and asks a real bwrap namespace
# whether it is there — which against `/run/user/1000` means writing into the live fleet's own
# runtime directory, beside the inbox sockets of running agents. Named the way `$SKEIN_FLEET_ROOT`
# is, set by the host or by nobody, never by a box: a box cannot reach the launcher's environment
# any more than it can reach `$SKEIN_BOX_PRIVILEGED`. A test in `cockpit.rs` asserts the default is
# still the real path, so the seam cannot quietly become the production value.
runtime_dir="${SKEIN_RUNTIME_DIR:-/run/user/$(id -u 2>/dev/null || echo 0)}"
if [ "${SKEIN_BOX_PRIVILEGED-}" != "1" ]; then
  run_user="$runtime_dir"
  [ -d "$run_user" ] && binds+=(--tmpfs "$run_user")
  [ -d /run/secrets ] && binds+=(--tmpfs /run/secrets)
  unset run_user
fi
# A visiting box reaches no Docker (see `visiting`): an empty read-only file over the socket, as the
# shell-environment file below is covered, so connecting to it is refused.
if [ -n "${visiting-}" ] && [ -S /run/docker.sock ]; then
  exec {docker_fd}</dev/null
  binds+=(--ro-bind-data "$docker_fd" /run/docker.sock)
  unset docker_fd
fi

# --- The peer network: discovery and transport, together, for every box (architecture §9.5 R11) ---
#
# Claude Code's session-to-session messaging is TWO shared paths, and skein controls them
# separately: `ListAgents` finds a session by reading `~/.claude/sessions/<pid>.json` (DISCOVERY),
# and `SendMessage` reaches it over the inbox socket that session opened in the runtime directory's
# `cc-socks/` (TRANSPORT). Both are sandbox-wide, so both are shadowed — discovery by the private
# `$HOME` this box gets, transport by the `/run` cover directly above — unless something binds them
# back. This block is that something, and it is one block on purpose.
#
# **Every box, of every repo, and no switch** (SKEIN-1618, the owner on 2026-12-09). Neither path
# has a repo in it: the registry is the sandbox's and so is the socket directory, so a box of one
# repo finds and reaches a running box of another exactly as it does one of its own. That is the
# one thing that crosses the wall between repos, and the model says so in as many words: a box
# does not see another repo's checkout, store, memory, `~/shared` or tokens, and "messaging between
# boxes stays open" (docs/decisions/repos-are-the-trust-boundary.md). Nothing else comes through
# with it: these two directories hold a registration and a socket per session and nothing of any
# repo's, and `tests/isolation_bwrap/network.rs` asks a real namespace both questions at once.
#
# There was a per-repo switch here, `SKEIN_BOX_PEERS`, which took a repo's boxes off the network.
# It had no control anywhere but a hand-edited file, and it is gone with its variable: an old host
# that still sets it is not read.
#
# **They are never independently bound.** Skein ran the half-open configuration for months:
# registry shared, sockets tmpfs'd away. Every box advertised an inbox nothing could reach, peers
# addressed it because the registry said it was there, and neither end was told — the sender's
# message went out over Anthropic's servers instead, needing a claude.ai login this fleet should not
# need to talk to itself, unavailable on Bedrock, Vertex and Foundry, and offline for any box whose
# connection had dropped. Half-open is worse than either whole state, because the cost lands on a
# sender who did nothing wrong and has no way to find out why. Hence: both binds or neither, and a
# failure to prepare either half leaves the other one unbound rather than advertising.
#
# **What an open peer network costs, stated here rather than discovered later.** Every box in a
# fleet is the same uid, so the socket's own protection — the runtime restricts it to the operating
# system user — separates nothing here. The mount is the only boundary and it is deliberately
# open, and with `crossSessionInbound: accept` seeded above there is no approval gate left between
# boxes: any box can put text of its choosing in front of any other box's agent, and that agent may
# hold credentials the sender does not, a token for another repo among them. What the receiving
# side still does is real but partial — it says the message came from another session rather than
# from you, grants it no approval and no configuration change, and never runs commands out of its
# text. That is why a relayed human review travels as a NOTICE whose authoritative copy stays in
# the read-only owner inbox no box can write (SKEIN-382), and why anything else delivered over this
# socket owes the same split.
#
# Deliberately NOT under the privileged check, unlike every cover above it: the workshop box is on
# the same network as every other box.
peer_socks="$runtime_dir/cc-socks"
# Both sources created before either is bound: bwrap resolves a source against the original
# filesystem and fails the whole namespace on one that is missing, so the first box to start in a
# fresh sandbox would otherwise get discovery and no transport — the exact half-state.
# Neither half for a visiting box (see `visiting`): another machine's code puts no text in front of
# this machine's agents.
if [ -z "${visiting-}" ] && mkdir -p "$HOME/.claude/sessions" 2>/dev/null && mkdir -p "$peer_socks" 2>/dev/null; then
  binds+=(--bind "$HOME/.claude/sessions" "$HOME/.claude/sessions")
  binds+=(--bind "$peer_socks" "$peer_socks")
fi
unset runtime_dir peer_socks

# --- The file the sandbox has every bash source (SKEIN-1491) --------------------------------------
#
# `/etc/sandbox-persistent.sh` belongs to the sandbox, not to skein. `/etc/profile.d` and
# `/etc/bash.bashrc` source it in every login and every interactive shell, and export
# `BASH_ENV` naming it, so every non-interactive bash sources it too. It is owned by the uid every
# box runs as, and `--dev-bind / /` left it writable in every box: one line appended by one box ran
# in every later bash of every box of every repository.
#
# So a box gets an EMPTY, READ-ONLY file there instead of the sandbox's. Empty and not the
# sandbox's own copy read-only, for two reasons. A box started before this cover existed could
# write the real file, and what it wrote is still in it. And a box is given the sandbox's
# environment by `inherited_env` above, a list of names, and this file would be a second way in
# that the list does not govern. Measured in this sandbox on 2026-11-17: the file is 0 bytes, so
# nothing a box has today comes from it.
#
# `--ro-bind-data` copies what the descriptor holds, which is nothing, into a file bwrap keeps
# itself and binds read-only, so there is no source file a box could reach by another path. Only
# where the file exists as a regular file: bwrap would otherwise create the mount point, and with
# `/` bound whole that is a write into the sandbox's own `/etc`. Where it is absent there is
# nothing for a profile to source, and `/etc` is not a directory a box can make it in.
#
# Not for the workshop box, which is given the sandbox as it is (as the `/run` cover above is not).
# `tests/fleet_launch/shellenv.rs` writes to the file from inside a real box and reads it back.
if [ "${SKEIN_BOX_PRIVILEGED-}" != "1" ] && [ -f "$shell_env_file" ] && [ ! -L "$shell_env_file" ]; then
  exec {shell_env_fd}</dev/null
  binds+=(--ro-bind-data "$shell_env_fd" "$shell_env_file")
  unset shell_env_fd
fi
unset shell_env_file

# What this box was actually BORN with, reported the way the ceiling and the launcher revision are.
#
# Each is a switch in skein's own records, and flipping one changes not one byte of this script — so
# `fleet::launcher_revision`, which hashes this file, stays identical and `fleet::cover_is_current`
# would keep answering yes over a box still running what it started with. A decision made only here
# must therefore travel WITH the box rather than be re-read from config (SKEIN-1331). Two of them:
# which cover the box got — the words are `fleet::Exposure::spelled` — and whether it is scoped to its own
# repository on GitHub — which every box is since the fleet-wide GitHub scope went (SKEIN-1643), so a
# record that says `fleet` is a box started by an older launcher and not restarted since.
exposure=covered
[ "${uncovered-}" = "1" ] && exposure=uncovered
[ "${SKEIN_BOX_PRIVILEGED-}" = "1" ] && exposure=workshop
printf 'SKEIN_EXPOSURE %s\n' "$exposure"
printf 'SKEIN_SCOPE repo\n'
unset exposure

# A privileged box says so at every start.
#
# The whole risk of this switch is forgetting which box carries it: a box that can read every other
# box's credentials must never be one you have to check a settings pane to identify.
#
# **This line used to say "on its own terminal", and that was never true** (SKEIN-846). Both
# production callers run this script through `Place::exec`, which pipes stderr and reads it only
# when the launcher EXITS NON-ZERO (`src/place/run.rs`, the `!out.status.success()` branch of
# `bytes`); on the success path every word written here is dropped. Nor is it the box's terminal:
# that is the tmux pane made under `exec bwrap` at the end of this file, a pty this `echo` happens
# long before. So what follows is correct in its wording and not yet delivered, and the delivery is
# SKEIN-846's — it needs the placement and the board, which carry the launcher's STDOUT facts
# already. Left here rather than deleted, because the words are the part that is hard to get right,
# and because a failed start does carry them.
#
# **Three grants, named** (architecture §9.5 R9). The first two were always said; the third and the
# line after it were not, and both are things somebody turning this on cannot discover by using it.
# It holds every secret under `.skein/private/` — the fleet agent's token, the credential a review
# call acts with, the two sockets — because the tmpfs over that directory is skipped here. And
# it is exempt from the mount cover — which is not only its own business: the guards on the git
# token directory and the resize archive both hold *because an ordinary box cannot plant a link
# where the host writes*, and this switch is what turns that off.
#
# Short on purpose. A warning long enough to be skipped is a warning nobody reads, and the reasoning
# belongs in the architecture rather than on a terminal at every start.
#
# **And the box beside it that is uncovered by ACCIDENT says so here too** (SKEIN-836). Two boxes
# can be running without the mount cover and only one of them was chosen: the workshop box, and a
# box no manifest reached (see the flag set at the top of the isolation block). They were
# indistinguishable from inside — the only thing that mentioned the second was one `eprintln!` in
# `fleet::mount_manifest`, on the server's own stderr, which SKEIN-799 established nobody reads.
#
# Deliberately NOT the same sentence. The workshop banner describes a switch somebody threw and
# names where to throw it back; this one describes something that happened TO the box, so it says
# what is reachable and what skein would have to know for it not to be. Two states that read alike
# are two states nobody checks.
#
# It is also narrower than "the whole fleet", and saying so is the point: the covers over the fleet
# root and the state parent are spelled from paths skein chose and still apply, so the other BOXES
# are still gone. What no manifest means is that the *host* mounts stay — every other repo's store
# and work tree, and, on a fleet whose state sits on a mounted volume, the volume holding
# `credentials/`, `private/api-token` and `private/github-pats/` (SKEIN-219).
# **Decided here, DELIVERED three ways below** (SKEIN-846). What follows used to be two `echo … >&2`
# and nothing else, and stderr is the one channel on this path that reaches nobody: both production
# callers run this script through `Place::exec`, which pipes stderr and reads it only when the
# launcher exits NON-ZERO. So the words were right and no one had ever seen them. The banner is a
# string first and a delivery second now, because there are three places it has to arrive and only
# one of them is a stream.
#
# ONE LINE, no newlines in it: the stdout marker below is a line-oriented channel skein greps with
# `strip_prefix`, the same shape as `SKEIN_ANCHOR` and `SKEIN_LIMITS`, and a second line would be
# read as a line the launcher did not write.
announce=""
if [ "${SKEIN_BOX_PRIVILEGED-}" = "1" ]; then
  announce="$box is skein's DEVELOPER box, for developing and debugging skein itself. It sees every box's files, acts at fleet scope, and holds the fleet agent token; the mount cover is off for it. This box's own Box settings → skein developer box turns this off."
elif [ "${uncovered-}" = "1" ]; then
  announce="$box came up UNCOVERED, and nobody chose that. Nothing told it which mounts are its own, so every other repo's store and work tree are readable from here, and so is whatever the fleet's own state sits on. Its own checkout and the other boxes' are still separate. skein can only name a box's mounts when the box's name matches a repository it knows."
fi
if [ -n "$announce" ]; then
  # SURFACE 2 — the skein command that started this box. STDOUT is the channel skein actually reads:
  # `Place::bytes` returns it on success, and `fleet::notices_from_launch` lifts these lines back out
  # for skein to put in front of whoever started the box: `start_box` prints them on the stderr of
  # `skein start`, and `ensure_box_session_telling` hands them to its caller's sink — the stderr of
  # `skein attach`, or, when the cockpit's terminal is what relaunched the box, that terminal's own
  # socket (SKEIN-862), since skein-server's stderr reaches nobody. The anchor pid, the launcher
  # revision and the ceiling all travel this way; this is the same road, not a new one.
  printf 'SKEIN_NOTICE %s\n' "$announce"
  # And stderr as well, unchanged, because the FAILURE path does deliver it: a launcher that exits
  # non-zero has its stderr turned into the error text, which is the one case that always worked.
  echo "skein: $announce" >&2
fi
unset uncovered

# --- the fleet's agent CLIs: each one a version skein fetched, tested and rolled out (SKEIN-1372) --
#
# `fleet::versions` keeps each CLI version as its own immutable npm prefix in the depot,
# `.skein/depot/agent-cli/<runtime>@<version>`, and skein names the rolled-out one for this box in
# `SKEIN_BOX_VERSIONS` (`claude=claude@2.1.314`). When it names any, a
# read-only tmpfs is mounted over the prefix bound above, holding everything of the sandbox's
# own prefix read-only as before, except that each named CLI's package directory is bound from its
# depot entry and its command is the link npm made in that entry. So a box runs exactly the version
# skein rolled out, at the path its PATH already names, and a rollout changes nothing under a running
# box: it changes what the NEXT start binds, and the box is shown "restart to apply". skein starts
# no box with nothing rolled out: a fleet with none makes its first before the launch
# (`versions::ensure_claude`, SKEIN-1382), so a CLI here with no entry named is only what a sandbox
# kept from before, bound read-only and followed live (`share_item` below says why). What was bound
# is reported on the `SKEIN_VERSIONS` line below, and the placement record keeps it.
#
# `SKEIN_NPM_PREFIX` exists for the fleet tests, which cannot write the real prefix; skein never
# sets it, and it names where the projection goes, not anything a box chooses.
npm_prefix="${SKEIN_NPM_PREFIX:-/usr/local/share/npm-global}"
depot="${SKEIN_FLEET_ROOT:-/boxes}/.skein/depot"
# The whole depot read-only in EVERY box, the workshop box included, for the reason the toolchain
# and browser binds below give: a covered box sees `.skein` read-only already, but the workshop box
# and an uncovered one see the fleet root as the sandbox does, and an entry's directory keeps its
# owner's write bit. Made here if missing, so a box started before the first fill still sees it.
if mkdir -p -- "$depot" 2>/dev/null; then
  binds+=(--ro-bind "$depot" "$depot")
fi
versions_bound=""
rustup_home=""
# `box_version <key>`: the entry `SKEIN_BOX_VERSIONS` names for the key, when it is the shape of an
# entry and a real directory of the depot rather than a link; fails otherwise. Read into an array,
# so nothing in the value is globbed.
box_version() {
  local kv entry dir="$depot/agent-cli"
  local -a kvs=()
  read -r -a kvs <<<"${SKEIN_BOX_VERSIONS-}"
  case "$1" in rust | rust-repo) dir="$depot/rust-toolchain" ;; esac
  for kv in "${kvs[@]}"; do
    [ "${kv%%=*}" = "$1" ] || continue
    entry="${kv#*=}"
    case "$entry" in "" | .* | *..* | */* | *[!A-Za-z0-9._@+-]*) return 1 ;; esac
    [ -d "$dir/$entry" ] && [ ! -L "$dir/$entry" ] || return 1
    printf '%s' "$entry"
    return 0
  done
  return 1
}
# The CLIs skein manages, `<runtime> <package> <command>`: `fleet::versions::CLIS`, which a test
# holds to this table.
skein_clis=("claude @anthropic-ai/claude-code claude")
cli_rows=()
for row in "${skein_clis[@]}"; do
  read -r rt pkg cmd <<<"$row"
  entry="$(box_version "$rt")" || continue
  # The command must be the link npm made into the entry's own package, as the entry's test found it.
  link="$(readlink -- "$depot/agent-cli/$entry/bin/$cmd" 2>/dev/null)" || continue
  case "$link" in "../lib/node_modules/$pkg/"*) ;; *) continue ;; esac
  case "$link" in */../*) continue ;; esac
  [ -d "$depot/agent-cli/$entry/lib/node_modules/$pkg" ] || continue
  cli_rows+=("$rt $entry $pkg $cmd $link")
done
if [ -d "$npm_prefix" ] && [ "${#cli_rows[@]}" -gt 0 ]; then
  managed_pkgs=" "; managed_cmds=" "
  for row in "${cli_rows[@]}"; do
    read -r rt entry pkg cmd link <<<"$row"
    managed_pkgs+="$pkg "; managed_cmds+="$cmd "
  done
  binds+=(--tmpfs "$npm_prefix" --dir "$npm_prefix/bin" --dir "$npm_prefix/lib/node_modules")
  # **The sandbox's own items follow the sandbox, live** (SKEIN-1487). The whole prefix is bound
  # read-only at `.skein-sandbox` inside the projection, and each item that is not a rolled-out CLI
  # is a link to its own path there, so it reads whatever the sandbox has now: the same as a box
  # with nothing rolled out, which binds the prefix itself. The first cut copied each item as it
  # was at the box's start, a link as the same link text and a directory as a bind of that one
  # directory. A staged install (`skein_npm_install`) then moves `bin/claude` to a new
  # `lib/.skein-v.*` and removes the old one, and on 2026-11-13 every box started before that
  # install was left with a `claude` naming an emptied directory: the session it was in kept
  # running, and every new one said "waiting for claude" and then "not on this box".
  live_prefix="$npm_prefix/.skein-sandbox"
  binds+=(--ro-bind "$npm_prefix" "$live_prefix")
  # `share_item <path>`: the sandbox's own item, at its own path, as a link to it in the live view.
  share_item() {
    binds+=(--symlink "$live_prefix${1#"$npm_prefix"}" "$1")
  }
  for item in "$npm_prefix"/* "$npm_prefix"/.[!.]*; do
    [ -e "$item" ] || [ -L "$item" ] || continue
    case "${item##*/}" in
      bin)
        for one in "$item"/* "$item"/.[!.]*; do
          [ -e "$one" ] || [ -L "$one" ] || continue
          case "$managed_cmds" in *" ${one##*/} "*) continue ;; esac
          share_item "$one"
        done ;;
      lib)
        for one in "$item"/* "$item"/.[!.]*; do
          [ -e "$one" ] || [ -L "$one" ] || continue
          [ "${one##*/}" = node_modules ] || { share_item "$one"; continue; }
          for mod in "$one"/* "$one"/.[!.]*; do
            [ -e "$mod" ] || [ -L "$mod" ] || continue
            case "${mod##*/}" in
              @*)
                for scoped in "$mod"/*; do
                  [ -e "$scoped" ] || [ -L "$scoped" ] || continue
                  case "$managed_pkgs" in *" ${mod##*/}/${scoped##*/} "*) continue ;; esac
                  share_item "$scoped"
                done ;;
              *)
                case "$managed_pkgs" in *" ${mod##*/} "*) continue ;; esac
                share_item "$mod" ;;
            esac
          done
        done ;;
      *) share_item "$item" ;;
    esac
  done
  unset -f share_item
  for row in "${cli_rows[@]}"; do
    read -r rt entry pkg cmd link <<<"$row"
    binds+=(--ro-bind "$depot/agent-cli/$entry/lib/node_modules/$pkg" "$npm_prefix/lib/node_modules/$pkg")
    binds+=(--symlink "$link" "$npm_prefix/bin/$cmd")
    versions_bound+=" $rt=$entry"
  done
  binds+=(--remount-ro "$npm_prefix")
elif [ -d "$npm_prefix" ] && [ "$npm_prefix" != /usr/local/share/npm-global ]; then
  binds+=(--ro-bind "$npm_prefix" "$npm_prefix")
fi
unset cli_rows row rt pkg cmd entry link item one mod scoped managed_pkgs managed_cmds live_prefix
unset SKEIN_NPM_PREFIX

# --- the fleet's Rust toolchain: on every box's PATH, changed by none of them (SKEIN-1337) ---------
#
# `bootstrap.sh` installs one toolchain under the fleet root's `.skein`, and every box used to say
# "cargo: command not found" and grow a private `~/.rustup` of its own. Its `bin` is bound over the
# box's own `~/.cargo/bin`, which `box_path` carries, so a crossing's PATH is still a function of
# the box's home alone (`place::box_path`); the session block below points `RUSTUP_HOME` at it; and
# `CARGO_HOME` is in the repo's tools area if the box has one (SKEIN-1431), else `~/.cargo`.
# What a box cannot do is `cargo install` into `~/.cargo/bin`, which is the shared one, so the
# session block points `CARGO_INSTALL_ROOT` at the area's `tools`, else `~/.local` (SKEIN-1349).
#
# Read-only in EVERY box: a covered box already sees `.skein` read-only, but the workshop box and an
# uncovered one see the fleet root as the sandbox does, and one box changing the toolchain would
# change it under all of them. Owner's decision on SKEIN-1337.
#
# `rustup` would then fail on a read-only file system with a message about a settings file. The
# shim bound over the box's `~/.cargo/bin/rustup` says why instead, for the subcommands that change
# a toolchain, and runs the real one for everything else (`rustup show`, a bare `rustup default`).
#
# **The shim is also what `cargo`, `rustc` and every other proxy reach** (SKEIN-1379). bootstrap
# makes them relative links to `rustup` in that same `bin`, so in a box each resolves to this shim,
# and rustup decides which tool to be by the name it was run as. The shim used to `exec` rustup by
# its own path, so `cargo --version` in a box printed rustup's version instead. It is bash, to keep
# the name it was called by with `exec -a`, and it refuses only when that name is `rustup`.
#
# **A toolchain the repo pins and the fleet lacks is named by the shim** (SKEIN-1415). skein names
# it as `rust-repo-missing` in `SKEIN_BOX_VERSIONS`, and the shim is what an agent's `cargo` runs,
# so it is the one place that reaches the agent at the moment it matters. Run as a proxy, in this
# box's tree or under it, where the nearest toolchain file names that channel, with no `+…` or
# `RUSTUP_TOOLCHAIN` choosing another, and with no such toolchain in the `RUSTUP_HOME` in force (a
# box may have its own home that holds it, and then rustup runs it), it says which toolchain is
# missing and what happens next, where rustup said only "could not create temp file …: Read-only
# file system". The name is read
# here only in the shape `box_version` allows, and the shim looks at the file with a fixed-string
# grep, so nothing in the box's tree is run or parsed as shell.
#
# **In a box with a repo tools area, rustup's home is the area's `rustup`** (SKEIN-1431), and it is
# writable, so a toolchain the repo pins is installed there once and every box of the repo then
# has it. Which home wins:
#
#   1. The read-only `~/.rustup` below, when the repo pins a toolchain the depot holds
#      (`rust-repo` in `SKEIN_BOX_VERSIONS`, SKEIN-1415): it is there with no download, and SKEIN-1434
#      retires this path once the area has replaced it.
#   2. Else the area's, whenever the box has an area, with or without a fleet default rolled out.
#   3. Else, with no area, what a box had before: `~/.rustup` for a rolled-out default, or the
#      bootstrap's own home.
#
# In the area, the fleet's toolchain is the default, as a toolchain link named `fleet`, so a repo
# with no toolchain file builds with no download: the rolled-out default when there is one, else
# the bootstrap's `stable-<triple>`. The shim makes the link, in the box and so with the box's own
# power, and remakes it when it names another toolchain; `rustup toolchain link` makes exactly
# this, one symbolic link at `toolchains/fleet` (measured with rustup 1.29.0), and the shim makes it
# by a rename so two boxes doing it at once cannot leave it half made. It writes `settings.toml`
# only when there is none, so a default an agent chose stays. rustup refuses `stable` or a version
# as a link's name, so a toolchain file naming one is installed into the area even when it is the
# fleet's own.
#
# **The install lock.** rustup is not safe for two processes on one home (rust-lang/rustup#988),
# and every box of the repo shares this one. So a proxy run with no toolchain resolved yet asks
# rustup whether the toolchain it would use is there (`show active-toolchain` with auto-install off),
# and only when it is not takes the repo's lock at `.locks/tools` in the area, asks again, and
# installs it (`rustup toolchain install`, which reads the toolchain file's components and targets
# too). A build whose toolchain is there never touches the lock. A proxy rustup itself started,
# which it marks with `RUSTUP_TOOLCHAIN_SOURCE`, is skipped: its toolchain was resolved by the
# rustup that started it, and every `rustc` cargo runs is one. One that names its own `+toolchain`
# (a build script running `cargo +nightly fmt`) is not, as rustup resolved nothing for it. `skein-lock` (`src/plugin/bin`) takes
# the same lock for an agent's own installs.
#
# In the area, rustup may change toolchains, so the refusal below is only for `rustup self`. An
# agent's own change (`toolchain install|uninstall`, `update`, `component` or `target add|remove`)
# runs under the same lock, and so does `run --install`; a read (`show`, `which`, `run`) never
# takes it. rustup itself never installs here (`RUSTUP_AUTO_INSTALL=0`, below), so a proxy that
# gets past the shim says the toolchain is missing rather than install it unlocked.
toolchain="${SKEIN_FLEET_ROOT:-/boxes}/.skein/toolchain"
rust_default="$(box_version rust)" || rust_default=""
rust_pinned="$(box_version rust-repo)" || rust_pinned=""
rust_area_tc=""
if [ -n "$repo_tools" ] && [ -z "$rust_pinned" ]; then
  if [ -n "$rust_default" ]; then
    rust_area_tc="$depot/rust-toolchain/$rust_default"
  else
    for tc in "$toolchain/rustup/toolchains"/stable-*; do
      [ -d "$tc" ] && [ ! -L "$tc" ] && { rust_area_tc="$tc"; break; }
    done
  fi
fi
rust_missing="" rust_missing_channel=""
read -r -a rust_kvs <<<"${SKEIN_BOX_VERSIONS-}"
for kv in "${rust_kvs[@]}"; do
  case "$kv" in rust-repo-missing=*) rust_missing="${kv#*=}" ;; esac
done
case "$rust_missing" in "" | .* | *..* | */* | *[!A-Za-z0-9._@+-]*) rust_missing="" ;; esac
if [ -n "$rust_missing" ]; then
  rust_missing_channel="${rust_missing%%[+@]*}"
  case "$rust_missing_channel" in
    nightly-*) rust_missing_channel="${rust_missing_channel:0:18}" ;;
    beta-*) rust_missing_channel="${rust_missing_channel:0:15}" ;;
    *) rust_missing_channel="${rust_missing_channel%%-*}" ;;
  esac
fi
unset rust_kvs kv
if [ -d "$toolchain/cargo/bin" ] && mkdir -p -- "$home_at/.cargo/bin" 2>/dev/null; then
  binds+=(--ro-bind "$toolchain" "$toolchain")
  binds+=(--ro-bind "$toolchain/cargo/bin" "$HOME/.cargo/bin")
  if [ -f "$toolchain/cargo/bin/rustup" ]; then
    open_new "$bin_at" rustup || exit 1
    {
      printf '#!/bin/bash\n'
      printf 'skein_rustup=%q\n' "$toolchain/cargo/bin/rustup"
      printf 'skein_missing=%q skein_missing_at=%q skein_channel=%q skein_tree=%q\n' \
        "$rust_missing" "${rust_missing%%[+@]*}" "$rust_missing_channel" "$tree"
      printf 'skein_area_tc=%q\n' "$rust_area_tc"
      cat <<'RUSTUPSHIM'
called="${0##*/}"
area=""
if [ -n "$skein_area_tc" ] && [ -n "${SKEIN_REPO_TOOLS-}" ] &&
  [ "${RUSTUP_HOME-}" = "$SKEIN_REPO_TOOLS/rustup" ]; then
  area=1
  tcs="$RUSTUP_HOME/toolchains"
  if [ "$(readlink -- "$tcs/fleet" 2>/dev/null)" != "$skein_area_tc" ] && mkdir -p -- "$tcs"; then
    ln -s -- "$skein_area_tc" "$tcs/.fleet.$$" 2>/dev/null && mv -fT -- "$tcs/.fleet.$$" "$tcs/fleet" 2>/dev/null
    rm -f -- "$tcs/.fleet.$$"
  fi
  if [ ! -e "$RUSTUP_HOME/settings.toml" ]; then
    printf 'version = "12"\ndefault_toolchain = "fleet"\nauto_self_update = "disable"\n\n[overrides]\n' \
      >"$RUSTUP_HOME/.settings.$$" 2>/dev/null &&
      ln -- "$RUSTUP_HOME/.settings.$$" "$RUSTUP_HOME/settings.toml" 2>/dev/null
    rm -f -- "$RUSTUP_HOME/.settings.$$"
  fi
  plus=()
  case "${1-}" in +?*) plus=("$1") ;; esac
  if [ "$called" != rustup ] && { [ -z "${RUSTUP_TOOLCHAIN_SOURCE-}" ] || [ "${#plus[@]}" -gt 0 ]; }; then
    have() { RUSTUP_AUTO_INSTALL=0 "$skein_rustup" "${plus[@]}" show active-toolchain >/dev/null 2>&1; }
    if ! have && mkdir -p -- "$SKEIN_REPO_TOOLS/.locks" && exec {lock}>>"$SKEIN_REPO_TOOLS/.locks/tools"; then
      if ! flock -n "$lock"; then
        echo "skein: another box of this repo is installing a Rust toolchain; $called waits for it to finish." >&2
        flock "$lock"
      fi
      if ! have; then
        "$skein_rustup" "${plus[@]}" toolchain install >&2 || exit
      fi
      exec {lock}>&-
    fi
  fi
fi
if [ -z "$area" ] && [ -n "$skein_missing" ] && [ "$called" != rustup ] && [ -z "${RUSTUP_TOOLCHAIN-}" ] &&
  [ ! -d "${RUSTUP_HOME:-$HOME/.rustup}/toolchains/$skein_missing_at" ]; then
  case "${1-}" in
    +*) ;;
    *)
      d="$PWD"
      while [ -n "$d" ]; do
        f=""
        if [ -f "$d/rust-toolchain.toml" ]; then f="$d/rust-toolchain.toml"
        elif [ -f "$d/rust-toolchain" ]; then f="$d/rust-toolchain"; fi
        if [ -n "$f" ]; then
          case "$d/" in
            "$skein_tree"/*)
              if grep -qswF -- "$skein_channel" "$f" 2>/dev/null; then
                echo "skein: this repo's ${f##*/} pins the Rust toolchain $skein_missing, which the fleet does not have yet, so $called cannot run here. skein fetches it on its own and restarts this box onto it once the box is idle. If it does not arrive, ask the person who runs the fleet: skein tries each fetch once. Meanwhile, \`$called +stable ...\` runs with this box's default toolchain." >&2
                exit 1
              fi ;;
          esac
          break
        fi
        d="${d%/*}"
      done ;;
  esac
fi
[ "$called" = rustup ] || exec -a "$called" "$skein_rustup" "$@"
sub=''; arg=''
for a in "$@"; do
  case "$a" in -*|+*) continue ;; esac
  if [ -z "$sub" ]; then sub=$a; else arg=$a; break; fi
done
if [ -n "$area" ]; then
  if [ "$sub" = run ]; then
    for a in "$@"; do [ "$a" = --install ] && arg=--install; done
  fi
  case "$sub:$arg" in
    self:*)
      echo "skein: rustup itself is the fleet's and is read-only, so it cannot update or remove itself here. This repo's toolchains can still be installed and removed, with rustup toolchain install and uninstall." >&2
      exit 1 ;;
    install:*|uninstall:*|update:*|upgrade:*|toolchain:install|toolchain:uninstall|toolchain:remove|component:add|component:remove|target:add|target:remove|run:--install)
      if mkdir -p -- "$SKEIN_REPO_TOOLS/.locks" && exec {lock}>>"$SKEIN_REPO_TOOLS/.locks/tools"; then
        if ! flock -n "$lock"; then
          echo "skein: another box of this repo is changing its Rust toolchains; rustup waits for it to finish." >&2
          flock "$lock"
        fi
      fi ;;
  esac
  exec "$skein_rustup" "$@"
fi
case "$sub:$arg" in
  default:?*|install:*|uninstall:*|update:*|upgrade:*|self:*|set:*|toolchain:install|toolchain:uninstall|toolchain:remove|toolchain:link|component:add|component:remove|target:add|target:remove|override:set|override:unset|override:add|override:remove)
    echo "skein: this box's Rust toolchain is shared by the whole fleet and is read-only, so rustup cannot change it. To use a different toolchain, ask the owner with the skein_ask_person tool." >&2
    exit 1 ;;
esac
exec "$skein_rustup" "$@"
RUSTUPSHIM
    } >&"$new_fd" && land_new 755 keep || { drop_new; exit 1; }
    binds+=(--ro-bind-fd "$new_fd" "$HOME/.cargo/bin/rustup")
    # What the shim was told is reported like a bound entry, so the record says the box knows.
    [ -z "$rust_missing" ] || versions_bound+=" rust-repo-missing=$rust_missing"
  fi
  # **Which toolchains, once skein has rolled one out or the repo pins one (SKEIN-1372,
  # SKEIN-1415).** Each toolchain is then an immutable entry of the depot,
  # `.skein/depot/rust-toolchain/<entry>`, and this box's rustup home is put together here from what
  # `SKEIN_BOX_VERSIONS` names: a read-only tmpfs at `~/.rustup` holding the default toolchain, the
  # box's repo's own toolchain when its `rust-toolchain.toml` pins one skein has fetched, rustup's
  # `settings.toml` naming the default, and the empty `update-hashes` rustup insists on. rustup
  # then picks the repo's toolchain by its file, from a home nothing can write (measured 2026-10-30
  # with rustup 1.29.0: selection by `rust-toolchain.toml` works from a read-only home once
  # `update-hashes` exists). The proxies stay the bootstrap's, bound above.
  #
  # An entry's name is its toolchain plus what it holds beyond the baseline,
  # `1.98.1-<triple>@wasm32-unknown-unknown` (`fleet::versions::toolchain_entry_parts`), and it is
  # bound at the toolchain's own name, the part before any `+` or `@`, which is the directory
  # rustup looks for. The repo's entry takes that name when the default has the same toolchain,
  # since it holds the baseline and more.
  #
  # **The default.** With a fleet default rolled out, it is that one, also under `stable-<triple>`
  # so a repo that says `stable` gets it. With none, it stays what a box had before any of this:
  # the bootstrap's own toolchains are bound in beside the repo's and `settings.toml` names the
  # bootstrap's `stable-<triple>`, so only a build inside the pinning repo changes.
  #
  # `~/.rustup` is made by name only when absent and used only when it is a real directory, so a
  # link the box put there is never followed out of the box.
  #
  # With a repo tools area and no depot pin, none of this is made: the area's home is the box's,
  # and the default reaches it as the `fleet` link above, so it is reported as bound all the same.
  rust_repo="$rust_pinned"
  [ "$rust_repo" != "$rust_default" ] || rust_repo=""
  rust_repo_at="${rust_repo%%[+@]*}"
  rust_default_at="${rust_default%%[+@]*}"
  if [ -z "$rust_default" ] && [ -n "$rust_repo" ]; then
    for tc in "$toolchain/rustup/toolchains"/stable-*; do
      [ -d "$tc" ] && [ ! -L "$tc" ] && { rust_default_at="${tc##*/}"; break; }
    done
    [ -n "$rust_default_at" ] || rust_default_at="$rust_repo_at"
  fi
  if [ -n "$rust_area_tc" ]; then
    rustup_home="$repo_tools/rustup"
    [ -z "$rust_default" ] || versions_bound+=" rust=$rust_default"
  elif [ -n "$rust_default" ] || [ -n "$rust_repo" ]; then
    [ -e "$home_at/.rustup" ] || [ -L "$home_at/.rustup" ] || mkdir -- "$home_at/.rustup" 2>/dev/null
    if [ -d "$home_at/.rustup" ] && [ ! -L "$home_at/.rustup" ] && open_new "$bin_at" rustup-settings.toml; then
      printf 'version = "12"\ndefault_toolchain = "%s"\nprofile = "minimal"\n\n[overrides]\n' \
        "$rust_default_at" >&"$new_fd" && land_new 644 keep || { drop_new; exit 1; }
      rustup_home="$HOME/.rustup"
      binds+=(--tmpfs "$rustup_home" --dir "$rustup_home/update-hashes" --dir "$rustup_home/toolchains")
      if [ -n "$rust_default" ]; then
        [ "$rust_default_at" = "$rust_repo_at" ] ||
          binds+=(--ro-bind "$depot/rust-toolchain/$rust_default" "$rustup_home/toolchains/$rust_default_at")
        case "$rust_default_at" in
          1.*) binds+=(--ro-bind "$depot/rust-toolchain/$rust_default" "$rustup_home/toolchains/stable-${rust_default_at#*-}") ;;
        esac
        versions_bound+=" rust=$rust_default"
      else
        for tc in "$toolchain/rustup/toolchains"/*; do
          [ -d "$tc" ] && [ ! -L "$tc" ] || continue
          case "${tc##*/}" in "$rust_repo_at" | .* | *[!A-Za-z0-9._-]*) continue ;; esac
          binds+=(--ro-bind "$tc" "$rustup_home/toolchains/${tc##*/}")
        done
      fi
      if [ -n "$rust_repo" ]; then
        binds+=(--ro-bind "$depot/rust-toolchain/$rust_repo" "$rustup_home/toolchains/$rust_repo_at")
        versions_bound+=" rust-repo=$rust_repo"
      fi
      binds+=(--ro-bind-fd "$new_fd" "$rustup_home/settings.toml" --remount-ro "$rustup_home")
    fi
  fi
fi
unset toolchain rust_default rust_repo rust_pinned rust_area_tc rust_default_at rust_repo_at rust_missing rust_missing_channel tc
unset -f box_version
unset SKEIN_BOX_VERSIONS

# --- the fleet's Playwright browsers: one copy of each, read by every box, written by none ---------
#
# skein fetches each browser version once, from Playwright's own download, into the fleet root's
# `.skein/browsers` (SKEIN-1341, `fleet::browsers`). Bound read-only into EVERY box, the workshop box
# included, for the toolchain's reason above. The box's own `~/.cache/ms-playwright` holds one link
# per entry, made inside the box by `.skein/skein-link-browsers.sh`: the kit runs it as the box
# starts, and skein runs it in each running box after a fill (SKEIN-1355). The session block below
# names that directory as `PLAYWRIGHT_BROWSERS_PATH`. A version the store lacks still downloads there, privately.
# Made here if missing, so a box started before the first fetch still sees the ones that come later.
browsers="${SKEIN_FLEET_ROOT:-/boxes}/.skein/browsers"
if mkdir -p -- "$browsers" 2>/dev/null; then
  binds+=(--ro-bind "$browsers" "$browsers")
fi
unset browsers

# --- GitHub: one repo to write, everything else to read ------------------------------------------
#
# What this replaces, measured rather than assumed: every box held the same `GH_TOKEN` — a user token
# with `repo`, `admin:public_key`, `gist` and `read:org`, reaching 460 repositories read and write —
# plus a forwarded ssh-agent socket signing for anything that key could reach. Ten boxes, one
# identity, and `admin:public_key` meant a box could add a key to the account: access that outlives
# the sandbox and shows up nowhere in skein.
#
# Now the sandbox-wide `GH_TOKEN` is a read-only PAT, and write is a per-repository App token the
# host mints and drops in this box's state directory. `git-credential-skein` picks between them by
# the repository git is asking about. See `src/gitgate/`.
#
# **Why the credential is not enough on its own, and what the block below does about it (SKEIN-548).**
# The sandbox routes HTTP through a credential-injecting proxy at `$HTTPS_PROXY` that TERMINATES TLS
# for the GitHub hosts (issuer `O=Docker Sandboxes` through it, a real CA direct). Left to the proxy,
# a request with no Authorization header, a deliberately invalid one, or this box's own per-repo
# token all come back authenticated as the fleet ACCOUNT — so the credential this block places would
# narrow what a box's token can DO while the proxy quietly handed the box the whole account's reach.
# Measured from inside a box on 2026-09-06/07/11 and again 2026-09-15: garbage `Bearer` is 200
# through the proxy and 401 direct, and the git wire protocol lists a private repo's refs through the
# proxy with no credential.
#
# So the `SKEIN_GIT_TOKENS` block above puts the GitHub hosts in `NO_PROXY`. git and gh then reach
# GitHub DIRECT, the proxy never sees them, and each presents THIS box's own token and is bounded by
# it server-side — which is the boundary that was missing. That closes the reach for the tools an
# agent actually uses: a push to a repo this box was not granted is refused by GitHub against this
# box's own token; `gh` is handed, per call, the token git would use for the repository it acts on,
# and none where git has none; and the ssh-agent that would have signed for the whole account has a regular file bound over its
# socket.
#
# **What it is still not.** It is not a hard isolation boundary. A process that deliberately routes
# back through the proxy — re-exporting `$HTTPS_PROXY` and clearing `$NO_PROXY` — can still be injected
# as the account, exactly as one can re-export the ssh-agent socket path the block binds a file over:
# a variable anything can set again is not a containment. This narrows the NORMAL path to skein's own
# credential; escaping it takes intent, and the substrate (a deny-by-default egress policy, SKEIN-926)
# is what turns intent away. `docs/architecture.md` §9.5/§9.6 carry the mechanism; `docs/threat-model.md`
# ("GitHub through the sandbox proxy", and the commands under "Checking this page") and
# `tests/github_reach_live.rs` carry the reproduction.
#
# **Every box, with no opt-out** (SKEIN-1643, the owner's decision of 2026-12-10). There was one:
# `SKEIN_GIT_SCOPE=fleet` skipped this block, so the box kept the proxy, the account-wide `GH_TOKEN`
# and the forwarded ssh-agent. Now a box whose repository has no GitHub identity is given no token
# at all, and nothing here hands it the account's instead. One group, not a condition, so the tests
# that run this block lift it whole from its first line to its last
# (`tests/git_write_request.rs`, `tests/isolation_bwrap/sshagent.rs`).
{ # the GitHub block
  export SKEIN_GIT_TOKENS="$state/git-tokens"
  mkdir -p "$SKEIN_GIT_TOKENS" 2>/dev/null || true
  chmod 700 "$SKEIN_GIT_TOKENS" 2>/dev/null || true

  # Route GitHub DIRECT for this scoped box — the line that makes the per-repo boundary REAL
  # (SKEIN-548). Whether `$HTTPS_PROXY` terminates TLS for the GitHub hosts is the substrate's
  # choice, not skein's, and it has already gone both ways: measured from inside a box on
  # 2026-09-06 and again on 2026-09-15, it did, and had the final say on the credential — no token,
  # a garbage token, and this box's own per-repo token were all answered as the fleet ACCOUNT.
  # Measured again on 2026-09-21 it did not: every host tried presented its own real certificate
  # (a plain CONNECT tunnel, MITMing nothing) and a garbage `Bearer` came back 401 where the same
  # request came back 200 six days earlier. Nothing in this tree changed between those dates — the
  # substrate did — and `/usr/local/share/ca-certificates/proxy-ca.crt`
  # (`CN=Docker Sandboxes Proxy CA`) is still installed, so the 2026-09-06/15 behaviour is dormant
  # machinery, not removed machinery, and can return without anything here changing. Do not read
  # this comment for today's answer: `docs/threat-model.md`'s "GitHub through the sandbox proxy"
  # row and the hourly `proxy_injection` health check (`src/health/reach.rs`, SKEIN-927) carry it,
  # because they are re-measured rather than remembered. Everything below (the helper, the own-repo
  # token, the shim) narrows what a box's token can DO regardless of which answer that is. With sbx
  # v0.43.0 a client credential the proxy did not issue is no longer forwarded either, so through
  # the proxy this box's own token is dropped anyway — DIRECT is the only path on which this box's
  # own token is ever seen.
  #
  # So NO_PROXY names exactly the GitHub hosts the proxy has MITMed before and may again — see
  # `docs/threat-model.md` for which is true today rather than a certificate issuer asserted here —
  # and git and gh honour NO_PROXY through libcurl and Go respectively. `localhost`/`127.0.0.1`
  # stay direct too, so the `$SKEIN_GITHUB_API` stub the tests point at loopback keeps working.
  gh_direct="api.github.com,github.com,raw.githubusercontent.com,gist.github.com,copilot.github.com"
  case ",${no_proxy-}," in
    *",github.com,"*) ;;
    *) no_proxy="${no_proxy:+$no_proxy,}$gh_direct" ;;
  esac
  case ",${NO_PROXY-}," in
    *",github.com,"*) ;;
    *) NO_PROXY="${NO_PROXY:+$NO_PROXY,}$gh_direct" ;;
  esac
  export no_proxy NO_PROXY
  unset gh_direct

  # The sandbox-wide GH_TOKEN is dropped FIRST, and this is the line the whole boundary rests on.
  #
  # It holds whatever the sbx `github` secret was set to — for this fleet, a user token reaching 460
  # repositories read and write. Leaving it in place while scoping everything else would mean the
  # isolation held only if its owner had also remembered to swap that secret by hand, and a boundary
  # that depends on a manual step nobody is reminded of is not a boundary.
  #
  # **And nothing is exported in its place** (SKEIN-1332, the owner's decision). This used to export
  # the box's own-repo token as `GH_TOKEN`, and an export is a snapshot: every shell, terminal and
  # agent session in the box descends from the tmux server started at the bottom of this file, and
  # a crossing copies `GH_TOKEN` out of that server's environment (`place::as_the_session_holds`).
  # So a key forgotten or replaced in Settings, or a share that ended, went on working from
  # `$GH_TOKEN` in every running box until it restarted, while git and `gh` had already moved on.
  # git reads the placed file through the credential helper on every call, and `gh` through the
  # shim below; anything else that wants the GitHub API uses `gh api`, which the box's guide says.
  unset GH_TOKEN
  # **`gh` reads the placed tokens on every call, by the same lookup as git** (SKEIN-1240,
  # SKEIN-1601).
  #
  # The host rewrites the box's token files the moment a key is replaced in Settings
  # (`gitgate::refresh_tokens`) and removes them when one is forgotten. The owner's decision on
  # SKEIN-1240: `gh` uses a replaced key straight away, without reopening anything. So this shim,
  # bound over the real `gh` exactly as the git shim below is bound over git, sets `GH_TOKEN` for
  # each invocation and execs the real one. Which token is the credential helper's answer for the
  # repository the call is about — the write token placed for it, else the read token of its
  # owner, else the read-only token — so `gh` reads what this box's identity can read and writes
  # where git can write, and the two never disagree about which file means what. The repository is
  # the one `gh` itself would act on: `GH_REPO`, then `-R`/`--repo`, then a `gh api` path under
  # `repos/<owner>/<name>`, then this directory's `origin`; else this box's own. A call naming none
  # in a box whose own repository is not on GitHub is handed the read token its identity placed
  # (SKEIN-1737). With no answer it unsets `GH_TOKEN`, so `gh` has no credential: the sandbox-wide token dropped above is gone
  # from this namespace and nothing here brings it back.
  #
  # **A `GH_TOKEN` somebody set on purpose still wins.** A review crossing exports the owner's own
  # token for one call (`fleet::credentials`) so that `gh` acts as the reviewer, and a person may
  # export one by hand; overriding either would be skein quietly replacing a credential somebody
  # chose. Nothing in this box is given a `GH_TOKEN` by skein any more, so any value present was
  # set on purpose.
  gh_real=$(command -v gh 2>/dev/null || true)
  [ -n "$gh_real" ] && gh_real=$(readlink -e "$gh_real" 2>/dev/null || true)
  # A box started from inside another box (a test run on a fleet box) finds that box's own shim
  # here, and execing it would hand this box the outer box's token whenever this one has none.
  # So the shim still goes over that path, and the binary behind it is what it execs (SKEIN-1342).
  gh_exec="$gh_real"
  if [ -n "$gh_real" ] && [ -f "$gh_real" ]; then
    gh_inner=$(head -n 2 "$gh_real" 2>/dev/null | tr -d '\0' | sed -n 's/^skein_gh=//p')
    [ -n "$gh_inner" ] && [ -f "$gh_inner" ] && gh_exec="$gh_inner"
    unset gh_inner
  fi
  if [ -n "$gh_real" ] && [ -f "$gh_real" ]; then
    # Same overlap trick as git's: the real binary is bound to a second path FIRST, because
    # binding the shim over it shadows the very thing the shim has to exec.
    # Both written beside their targets and renamed over them (SKEIN-1255).
    open_new "$bin_at" gh.real && land_new =rw 2>/dev/null
    open_new "$bin_at" gh || exit 1
    {
      printf '#!/bin/sh\n'
      printf 'skein_gh=%q\n' "$root/bin/gh.real"
      printf 'skein_gh_helper=%q\n' "${SKEIN_FLEET_ROOT:-/boxes}/.skein/git-credential-skein"
      printf 'skein_gh_own=%q\n' "${SKEIN_BOX_REPO-}"
      cat <<'GHSHIM'
# A GH_TOKEN set on purpose (skein exports none in a scoped box): use it unchanged.
[ -n "${GH_TOKEN-}" ] && exec "$skein_gh" "$@"
# The repository this call is about, as gh would choose it; the box's own when nothing says.
skein_gh_repo="${GH_REPO-}"
if [ -z "$skein_gh_repo" ]; then
  skein_gh_prev=''
  for skein_gh_arg in "$@"; do
    case "$skein_gh_prev" in -R | --repo) skein_gh_repo="$skein_gh_arg"; break ;; esac
    case "$skein_gh_arg" in
      --) break ;;
      --repo=*) skein_gh_repo="${skein_gh_arg#--repo=}"; break ;;
      -R?*) skein_gh_repo="${skein_gh_arg#-R}"; break ;;
    esac
    skein_gh_prev="$skein_gh_arg"
  done
fi
if [ -z "$skein_gh_repo" ] && [ "${1-}" = api ]; then
  for skein_gh_arg in "$@"; do
    case "$skein_gh_arg" in
      # `{owner}/{repo}` is gh's own placeholder for the current directory's repository.
      repos/\{* | /repos/\{*) break ;;
      repos/*/* | /repos/*/*)
        skein_gh_arg="${skein_gh_arg#/}"; skein_gh_arg="${skein_gh_arg#repos/}"
        skein_gh_repo="${skein_gh_arg%%[/?#]*}/$(printf '%s' "${skein_gh_arg#*/}" | sed 's#[/?#].*##')"
        break ;;
    esac
  done
fi
# Nothing named one: the call is about this directory's repository, or about none (`gh api user`).
skein_gh_unnamed=''
[ -z "$skein_gh_repo" ] && skein_gh_unnamed=1
# Then the checkout, as gh itself picks among its remotes: the one `gh repo set-default` marked
# (`remote.<name>.gh-resolved` is `base`), then `upstream`, then `origin`.
if [ -z "$skein_gh_repo" ]; then
  skein_gh_arg=$(git config --get-regexp '^remote\..*\.gh-resolved$' 2>/dev/null \
    | sed -n 's/^remote\.\(.*\)\.gh-resolved base$/\1/p' | head -n 1)
  [ -n "$skein_gh_arg" ] && skein_gh_repo=$(git remote get-url "$skein_gh_arg" 2>/dev/null)
fi
[ -z "$skein_gh_repo" ] && skein_gh_repo=$(git remote get-url upstream 2>/dev/null)
[ -z "$skein_gh_repo" ] && skein_gh_repo=$(git remote get-url origin 2>/dev/null)
[ -z "$skein_gh_repo" ] && skein_gh_repo="$skein_gh_own"
# Down to owner/name: a URL, an scp-style remote, or HOST/OWNER/REPO. Another host has no token.
case "$skein_gh_repo" in
  https://github.com/* | http://github.com/*) skein_gh_repo="${skein_gh_repo#*://github.com/}" ;;
  ssh://git@github.com/*) skein_gh_repo="${skein_gh_repo#ssh://git@github.com/}" ;;
  git@github.com:*) skein_gh_repo="${skein_gh_repo#git@github.com:}" ;;
  github.com/*) skein_gh_repo="${skein_gh_repo#github.com/}" ;;
  *://* | *@*:* | */*/*) skein_gh_repo='' ;;
esac
skein_gh_repo="${skein_gh_repo%.git}"
GH_TOKEN=''
case "$skein_gh_repo" in
  */*)
    [ -x "$skein_gh_helper" ] && GH_TOKEN=$(printf 'protocol=https\nhost=github.com\npath=%s.git\n\n' \
      "$skein_gh_repo" | "$skein_gh_helper" get 2>/dev/null | sed -n 's/^password=//p') ;;
esac
# A call that named no repository, in a box whose own repository is not on GitHub (a machine-only
# one) and a directory with no GitHub remote, is about no repository, so there is nothing to look
# up by. Its token is what this box's identity reads with (SKEIN-1737): the read-only token, else
# the App's read token when it is installed for one owner only. A box given no identity holds
# neither, so it still has none.
if [ -z "$GH_TOKEN" ] && [ -n "$skein_gh_unnamed" ] && [ -z "$skein_gh_repo" ] \
  && [ -z "$skein_gh_own" ] && [ -n "${SKEIN_GIT_TOKENS-}" ]; then
  GH_TOKEN=$(cat "$SKEIN_GIT_TOKENS/read/_any" 2>/dev/null)
  if [ -z "$GH_TOKEN" ]; then
    skein_gh_one=''
    for skein_gh_arg in "$SKEIN_GIT_TOKENS"/read/*; do
      [ -f "$skein_gh_arg" ] || continue
      [ -n "$skein_gh_one" ] && { skein_gh_one=''; break; }
      skein_gh_one="$skein_gh_arg"
    done
    [ -n "$skein_gh_one" ] && GH_TOKEN=$(cat "$skein_gh_one" 2>/dev/null)
  fi
fi
unset skein_gh_repo skein_gh_prev skein_gh_arg skein_gh_unnamed skein_gh_one
if [ -n "$GH_TOKEN" ]; then
  export GH_TOKEN
else
  unset GH_TOKEN
fi
exec "$skein_gh" "$@"
GHSHIM
    } >&"$new_fd" && land_new 755 keep || { drop_new; exit 1; }
    binds+=(--ro-bind "$gh_exec" "$root/bin/gh.real")
    binds+=(--ro-bind-fd "$new_fd" "$gh_real")
  fi
  unset gh_real gh_exec

  # The forwarded agent is account-wide, so leaving it reachable would undo all of the above: any
  # box could sign for any repository the host's key reaches. Unsetting the variable is not enough —
  # the socket path is well known, and anything can export it again — so a regular file goes over it
  # and `connect()` fails on a thing that is not a socket.
  # Bound by the descriptor it was written through, not by name: the name is in the box's root,
  # and a link put there before the bind would mount whatever it leads to (SKEIN-1287).
  if open_new "$root" no-ssh-agent && land_new =rw keep 2>/dev/null; then
    if [ -n "${SSH_AUTH_SOCK-}" ] && [ -S "$SSH_AUTH_SOCK" ]; then
      binds+=(--ro-bind-fd "$new_fd" "$SSH_AUTH_SOCK")
    else
      exec {new_fd}>&-
    fi
  fi
  unset SSH_AUTH_SOCK

  # Wire the helper into the box's own gitconfig. `useHttpPath` is what makes a per-repository answer
  # possible at all: without it git sends only the host, and every GitHub URL looks identical to the
  # helper. `insteadOf` rewrites a GitHub SSH address onto HTTPS — a checkout cloned before skein
  # spoke only HTTPS has `git@github.com:…` as its origin, and skein does not re-point box origins
  # (docs/decisions/https-only.md) — so nothing has to be re-pointed by hand and an old clone keeps
  # working. Fleet-side git sets the same pair (`repos::fleetgit`).
  helper="${SKEIN_FLEET_ROOT:-/boxes}/.skein/git-credential-skein"
  if [ -x "$helper" ] && command -v git >/dev/null 2>&1; then
    # Edited as a copy beside it and renamed over it (SKEIN-1255), because `git config --file`
    # follows a link at the path it is given and rewrites whatever is at the far end. A link that
    # stays inside the box's own home is a dotfiles setup and is honoured: the file it leads to is
    # the one edited. A link that leads anywhere else is replaced by a file of the box's own,
    # started from the sandbox's `~/.gitconfig`, which is what a box's copy is seeded from.
    #
    # And edited in a directory of the launcher's own, then written into the box through `open_new`
    # (SKEIN-1287): `git config --file` reopens the path on every call, so a copy edited in place in
    # the box's home is a name the box can swap for a link between two of them. The box's own file is
    # read through one descriptor, checked to be the regular file at that name, for the same reason.
    gitconfig_dir="$home_at"
    gitconfig_from="$home_at/.gitconfig"
    if [ -L "$home_at/.gitconfig" ]; then
      gitconfig_from="$HOME/.gitconfig"
      linked="$(readlink -f -- "$home_at/.gitconfig" 2>/dev/null || true)"
      home_real="$(readlink -- "$home_at" 2>/dev/null)"
      if [ -n "$home_real" ] && [ -n "$linked" ] && [ -f "$linked" ] && [ -O "$linked" ]; then
        case "$linked" in
          "$home_real"/*)
            # The directory the dotfile is in is held like the box's own directories; one that
            # cannot be is not edited, and the link is replaced as if it led outside.
            linked_dir="${linked%/*}"
            if pin_dir gitconfig_dir "$root${linked_dir#"$root_real"}" soft 2>/dev/null; then
              gitconfig_from="$gitconfig_dir/${linked##*/}"
            fi ;;
        esac
      fi
      [ "$gitconfig_from" = "$HOME/.gitconfig" ] && gitconfig_dir="$home_at" \
        && echo "skein: $box's ~/.gitconfig is a link to something outside its own home; it is replaced by a file of its own, started from the sandbox's ~/.gitconfig" >&2
    fi
    if work="$(mktemp -d)"; then
      edit="$work/gitconfig"
      gitconfig_mode='=rw'
      if [ "$gitconfig_from" = "$HOME/.gitconfig" ]; then
        if [ -f "$gitconfig_from" ]; then cat -- "$gitconfig_from" >"$edit" 2>/dev/null || true; fi
      elif [ -f "$gitconfig_from" ] && { exec {gitconfig_fd}<"$gitconfig_from"; } 2>/dev/null; then
        if [ "$(readlink -- "/proc/$$/fd/$gitconfig_fd")" = "$(readlink -- "$gitconfig_dir")/${gitconfig_from##*/}" ] \
          && [ -f "/proc/$$/fd/$gitconfig_fd" ]; then
          cat <&"$gitconfig_fd" >"$edit" 2>/dev/null || true
          gitconfig_mode="$(stat -L -c %a -- "/proc/$$/fd/$gitconfig_fd" 2>/dev/null || echo =rw)"
        fi
        exec {gitconfig_fd}<&-
      fi
      [ -f "$edit" ] || : >"$edit"
      git config --file "$edit" credential.useHttpPath true 2>/dev/null || true
      git config --file "$edit" credential.helper "$helper" 2>/dev/null || true
      # Cleared then re-added, because `insteadOf` is multi-valued: a plain `git config` sets the
      # first value, so the second call would replace the first rather than join it, and `--add` on
      # every box start would instead grow a duplicate a run. Unset-then-add is the only idempotent
      # spelling of "these two, exactly".
      git config --file "$edit" \
        --unset-all url."https://github.com/".insteadOf 2>/dev/null || true
      git config --file "$edit" \
        --add url."https://github.com/".insteadOf "git@github.com:" 2>/dev/null || true
      git config --file "$edit" \
        --add url."https://github.com/".insteadOf "ssh://git@github.com/" 2>/dev/null || true
      if [ "$gitconfig_from" = "$HOME/.gitconfig" ]; then gitconfig_name=.gitconfig; else gitconfig_name="${gitconfig_from##*/}"; fi
      { open_new "$gitconfig_dir" "$gitconfig_name" && cat -- "$edit" >&"$new_fd" && land_new "$gitconfig_mode"; } 2>/dev/null || drop_new
      rm -rf -- "$work"
    fi
    if [ "$gitconfig_dir" != "$home_at" ]; then
      gitconfig_fd="${gitconfig_dir##*/}"
      exec {gitconfig_fd}<&-
    fi
    unset gitconfig_dir gitconfig_from gitconfig_name gitconfig_mode gitconfig_fd work edit linked linked_dir home_real
  fi
  unset helper

  # A push to a repo this box cannot write comes back from GitHub as a bare 403, and an agent that
  # reads one does not conclude "I should ask" — it retries, re-authenticates, tries SSH, edits the
  # remote, and burns a turn on a thing that was never going to work. This turns that dead end into
  # the request it should have been.
  #
  # **The shim is the message, not the boundary.** It never blocks: it files the ask and then runs
  # the real git anyway, so the push still fails exactly as it would have, with GitHub's own answer.
  # Nothing here is load-bearing for isolation — the token is, and an agent calling the real binary
  # directly gets the same 403. That is why every check below falls through rather than refusing.
  #
  # Unlike `sudo`, git is on every code path in every box, so the shape matters more than the logic:
  # anything that is not a push execs the real binary on the first line, and any surprise on the push
  # path execs it too.
  # `skein_launcher` is resolved inside the sudo shim above, and that block is skipped entirely when
  # a box has no sudo to shim. Under `set -u` an unset one would abort the launch — so it is worked
  # out again here rather than assumed, by the same two steps and for the same reason: `$0` is right
  # only when this was started as the launcher, and falls back to where it is actually installed.
  if [ -z "${skein_launcher-}" ]; then
    skein_launcher="$(readlink -f "$0" 2>/dev/null || printf '%s' "$0")"
    [ -f "$skein_launcher" ] || skein_launcher="${SKEIN_FLEET_ROOT:-/boxes}/.skein/box-session.sh"
  fi
  git_real=$(command -v git 2>/dev/null || true)
  [ -n "$git_real" ] && git_real=$(readlink -e "$git_real" 2>/dev/null || true)
  if [ -n "$git_real" ] && [ -f "$git_real" ]; then
    # Binding the shim over git shadows the very binary the shim has to exec, so the real one is
    # bound to a second path FIRST. bwrap resolves every source against the ORIGINAL filesystem, so
    # both land correctly however they overlap — the same property `--bind "$home" "$HOME"` relies on
    # above. The destination has to be somewhere this box can write: `/run/git.real` was tried and
    # bwrap refused with "Can't create file", exactly as it does for a new file in /usr/bin.
    # Both written beside their targets and renamed over them (SKEIN-1255).
    open_new "$bin_at" git.real && land_new =rw 2>/dev/null
    open_new "$bin_at" git || exit 1
    {
      printf '#!/bin/sh\n'
      printf 'skein_box=%q\n' "$box"
      printf 'skein_launcher=%q\n' "$skein_launcher"
      printf 'skein_git=%q\n' "$root/bin/git.real"
      # The sandbox's name, carried from skein (`fleet::session_script`) so the blocked-egress hint
      # below prints a command a person pastes unedited. Empty when an OLDER launcher started this
      # box — baked in anyway, because the hint tells "not told the name" apart from having one.
      printf 'skein_fleet=%q\n' "${SKEIN_FLEET_NAME-}"
      cat <<'GITSHIM'
# Not a push, or nothing scoped: be git, immediately and with no further thought.
[ -n "${SKEIN_GIT_TOKENS-}" ] || exec "$skein_git" "$@"

# Blocked egress vs an auth answer (SKEIN-548, SKEIN-926). A scoped box reaches GitHub DIRECT (the
# launcher put the GitHub hosts in NO_PROXY), so if the host's deny-by-default network policy blocks
# GitHub the connection never lands and git fails with a bare transport error — which an agent reads
# as "retry", not "ask the person to change a policy". `skein_reach_hint` says the one thing that
# fixes it, and ONLY on a real block: a DIRECT probe that comes back with any HTTP status means
# GitHub answered (a 401/403 is an auth answer, not a block), so `curl` without `-f` exits 0 and no
# hint prints; it exits non-zero only when the transport itself failed to connect. The probe target
# is overridable for tests via `$SKEIN_GITHUB_REACH_URL`, the same seam shape as `$SKEIN_GITHUB_API`.
skein_reach_hint() {
  command -v curl >/dev/null 2>&1 || return 0
  if curl -sS --noproxy '*' -o /dev/null -m 5 --connect-timeout 3 \
      "${SKEIN_GITHUB_REACH_URL:-https://api.github.com/}" >/dev/null 2>&1; then
    return 0
  fi
  # The name is baked in at box start (`skein_fleet`, from $SKEIN_FLEET_NAME) so this command can be
  # pasted unedited. A box started by an OLDER launcher carries no name — then say that plainly. An
  # empty `--sandbox ` would be worse than the placeholder this replaced: it reads as a finished
  # command and is not one.
  if [ -n "${skein_fleet-}" ]; then
    printf '%s\n' "skein: GitHub is blocked by the sandbox's network policy. This is a wall, not a fault, and nothing in this box can lift it: ask the owner with skein_ask_person to run on their host:  sbx policy allow network --sandbox $skein_fleet github.com,api.github.com" >&2
  else
    printf '%s\n' "skein: GitHub is blocked by the sandbox's network policy, and this box was never told its sandbox's name, so skein cannot finish the command. This is a wall, not a fault, and nothing in this box can lift it: ask the owner with skein_ask_person to run 'sbx ls' on their host for the name, then: sbx policy allow network --sandbox THAT-NAME github.com,api.github.com" >&2
  fi
}

# Run the real git, then — only if it failed — add the blocked-egress hint. Used on the paths that
# actually reach GitHub, so a passthrough (`status`, `log`) still execs immediately below and pays
# nothing. Exits with git's own code, so nothing downstream sees a difference on success.
skein_git_run() {
  "$skein_git" "$@"
  rc=$?
  [ "$rc" -ne 0 ] && skein_reach_hint
  exit "$rc"
}

# Find the verb. It is not always $1 — `git -C dir push` and `git -c k=v push` are ordinary, and
# both of those options take a separate argument that must not be mistaken for the verb.
verb=''
skip=0
for arg in "$@"; do
  if [ "$skip" = 1 ]; then skip=0; continue; fi
  case "$arg" in
    -C | -c) skip=1 ;;
    -*) ;;
    *) verb="$arg"; break ;;
  esac
done
# Push falls through to the write-request logic below. The other GitHub-reaching verbs run through
# `skein_git_run`, so a box blocked from GitHub gets the policy hint on a fetch or clone too, not
# only on a push. Everything else is git, immediately.
case "$verb" in
  push) ;;
  fetch | pull | clone | ls-remote | fetch-pack) skein_git_run "$@" ;;
  *) exec "$skein_git" "$@" ;;
esac

# The remote is the first bare word after the verb; absent, whatever this branch pushes to, and
# `origin` if even that is unset. Every one of these resolutions runs the REAL git.
remote=''
seen_verb=0
skip=0
for arg in "$@"; do
  if [ "$skip" = 1 ]; then skip=0; continue; fi
  case "$arg" in
    -C | -c | --repo) skip=1 ;;
    -*) ;;
    *)
      if [ "$seen_verb" = 1 ]; then remote="$arg"; break; fi
      seen_verb=1
      ;;
  esac
done
if [ -z "$remote" ]; then
  branch="$("$skein_git" rev-parse --abbrev-ref HEAD 2>/dev/null || true)"
  remote="$("$skein_git" config --get "branch.$branch.remote" 2>/dev/null || true)"
  [ -n "$remote" ] || remote=origin
fi

# A name becomes a URL; a URL is already one. `get-url` also applies the insteadOf rewrite, so an
# `git@github.com:` remote arrives here in the same shape as an HTTPS one.
case "$remote" in
  *://* | *@*:* | *:*/*) url="$remote" ;;
  *) url="$("$skein_git" remote get-url "$remote" 2>/dev/null || true)" ;;
esac
[ -n "$url" ] || exec "$skein_git" "$@"

# owner/name, and only for github.com — anything else is not ours to have an opinion about.
rest="${url#*://}"
rest="${rest##*@}"
case "$rest" in
  github.com[:/]*) ;;
  *) exec "$skein_git" "$@" ;;
esac
path="${rest#github.com}"
path="${path#:}"
path="${path#/}"
owner="${path%%/*}"
name="${path#*/}"
name="${name%%/*}"
name="${name%.git}"
case "$owner" in '' | *[!A-Za-z0-9._-]* | -*) exec "$skein_git" "$@" ;; esac
case "$name" in '' | *[!A-Za-z0-9._-]* | -*) exec "$skein_git" "$@" ;; esac

# A token for it means this box may write it: nothing to say, get out of the way (but still add the
# blocked-egress hint if the direct push cannot reach GitHub at all).
[ -r "$SKEIN_GIT_TOKENS/${owner}%2F${name}" ] && skein_git_run "$@"

# **One push files one ask, however many shims it passes through** (SKEIN-956). `git_real` is
# whatever `command -v git` found when this box started, and inside a box that is the box's OWN
# shim — so a box started from a box, or skein's tests run in one, wrap this shim around another,
# and each filed an ask under its own box name: two cockpit rows for one push. The shim further out
# has already asked for this repo and named it below, so the one further in is only git.
[ "${SKEIN_GIT_ASKED-}" = "$owner/$name" ] && exec "$skein_git" "$@"

# No token. File the ask — `--request-write` collapses repeats, so a retrying agent does not grow
# the queue — then run the push anyway so GitHub gives its own answer alongside this one. A scoped
# box now reaches GitHub DIRECT (SKEIN-548 closed for the token's own path), so this push is bounded
# by the token: with none for this repo GitHub answers 403/404 against whatever credential the box
# holds, rather than the proxy answering as the account. The message still must NOT promise a
# particular outcome — a repo the box's read token can see still fetches — only that no WRITE grant
# for it exists here.
filed=1
if [ -x "$skein_launcher" ]; then
  branch="$("$skein_git" rev-parse --abbrev-ref HEAD 2>/dev/null || echo '?')"
  out=$("$skein_launcher" --request-write "$skein_box" "$owner/$name" "pushing $branch" 2>&1)
  filed=$?
  [ -n "$out" ] && printf '%s\n' "$out" >&2
fi
cat >&2 <<WHY
skein: this box's GitHub helper hands its token only to this box's own repository, so
nothing here grants you $owner/$name. That is deliberate, not a misconfiguration —
re-authenticating, switching to SSH or editing the remote will not change it.
WHY
# "Approve the request above" is only true if there IS a request above. Filing can fail — the queue
# is read-only from inside a box — and pointing at a request that was never written sends someone
# to look for it in a cockpit that has nothing to show them.
if [ "$filed" = 0 ]; then
  echo "Approve the request above in the cockpit and the access appears within a minute." >&2
  echo "If this push was a mistake, take the request back with skein_withdraw and its id, and the owner is not asked." >&2
else
  echo "skein could not file the request from here, so there is nothing in the cockpit to approve, and skein_request_write files through the same path. This is a wall, not a fault: ask the owner for write access to $owner/$name with skein_ask_person." >&2
fi
SKEIN_GIT_ASKED="$owner/$name"
export SKEIN_GIT_ASKED
skein_git_run "$@"
GITSHIM
    } >&"$new_fd" && land_new 755 keep || { drop_new; exit 1; }
    binds+=(--ro-bind "$git_real" "$root/bin/git.real")
    binds+=(--ro-bind-fd "$new_fd" "$git_real")
  fi
  unset git_real
} # the GitHub block

# The docker shim: whose container is this?
#
# Docker records nothing about which box asked. Every box reaches the same daemon over the same
# socket at the same uid, and the daemon puts every container under one shared cgroup parent —
# which is deliberate, and is what makes a box's containers count against the fleet's ceilings.
# Shared accounting and per-box ownership are different questions, and the second had no answer at
# all: stopping a box left its containers running, with nothing able to say which they were.
#
# So the shim stamps two things onto every container a box makes, and each reaches a case the
# other cannot:
#
#   * a **label**, which is how the box's stop and destroy find them: the stop ends them with
#     `docker stop` and keeps them, for the next start to run again, and the destroy removes them
#     with `docker rm -f` (the owner, 2026-12-15). Either is the daemon's own ending rather than a
#     signal, because killing a container's processes behind the daemon's back is a crash;
#   * a **cgroup under the box's own name**, still inside the shared parent so the fleet ceiling
#     above is untouched, which is what the stop can reach when dockerd is the thing that has
#     stopped answering — and a container that wedged dockerd is one of the ways a box gets here.
#
# `run` and `create` take both as flags. `docker compose` makes its containers through the API
# rather than through this binary, so for `up`, `create`, `run`, `scale` and `watch` the shim adds
# one more compose file, which names every service of the project with the label and the cgroup
# (SKEIN-1520). On 2026-11-22 none of the 16 containers on the fleet's daemon carried a label, and
# every one of them was compose's.
#
# And one box's Docker commands stay off another box's containers (SKEIN-1520). Every box shares
# the daemon, so `docker rm -f $(docker ps -aq)` in one box used to take down every box's databases.
# `rm`, `stop`, `kill`, `restart`, `pause`, `rename` and `update`, and compose's commands that
# change a project, are refused when they name a container that is not this box's, and every
# `prune` is refused unless it is filtered to this box's label: a prune reaches every box. The
# refusal says whose the containers are and prints the command to run once the person has agreed,
# with `SKEIN_DOCKER_ANY_BOX=1` in front of it.
#
# Whose a container is: its label; failing that, the directory compose recorded it was started
# from, when that is inside a box (`com.docker.compose.project.working_dir`, which compose stamps
# on every container it makes, and which is how the stacks started before this shim labelled
# compose are still told apart). A container with neither is no box's, and counts as not this one.
#
# **The shim is a convention, not a boundary**, exactly as the git shim above is. A box holds the
# daemon: it can curl the socket directly and ask for anything, or run `docker.real`, and neither
# carries what this stamps nor meets what this refuses. That is stated where it is decided
# (architecture §9.5 R11) rather than pretended away, and skein's stop names every running container
# it cannot attribute rather than reporting success over the ones it missed. What the shim buys is
# that the ordinary command is neither a leak nor an accident.
#
# Any surprise on the way, a daemon that cannot be asked or a compose project that cannot be read,
# runs the command as it was given: a shim that broke `docker` would be routed around. An explicit
# `--cgroup-parent` from the caller wins over the box's, because a person who asked for one meant
# it; the label goes on anyway.
docker_real=$(command -v docker 2>/dev/null || true)
[ -n "$docker_real" ] && docker_real=$(readlink -e "$docker_real" 2>/dev/null || true)
if [ -n "$docker_real" ] && [ -f "$docker_real" ]; then
  # Same overlap trick as git's: the real binary is bound to a second path FIRST, because binding
  # the shim over it shadows the very thing the shim has to exec.
  # Both written beside their targets and renamed over them (SKEIN-1255).
  open_new "$bin_at" docker.real && land_new =rw 2>/dev/null
  open_new "$bin_at" docker || exit 1
  {
    printf '#!/bin/sh\n'
    printf 'skein_box=%q\n' "$box"
    printf 'skein_docker=%q\n' "$root/bin/docker.real"
    printf 'skein_fleet=%q\n' "${SKEIN_FLEET_ROOT:-/boxes}"
    cat <<'DOCKERSHIM'
# One word as a shell would need it typed: bare when that is safe, single-quoted otherwise.
q() {
  case "$1" in
    '' | *[!A-Za-z0-9_./:=@,+%-]*) printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")" ;;
    *) printf '%s' "$1" ;;
  esac
}

# Find the verb. It is not always $1: `docker -H unix:///…  run` and `docker --context foo run` are
# ordinary, and both of those options take a separate argument that must not be read as the verb.
#
# `docker container run`, `docker system prune` and the rest are spelled through a management
# group, and then the verb is the group and the word after it (SKEIN-1285: missing that let a box's
# `docker container run` go unlabelled and survive its stop). `verb_at` is the position of the word
# that says what is done, which is where flags go; `group_at` is the first word after docker's own
# options, which is where they end.
verb=''
verb_at=0
group_at=0
skip=0
at=0
for arg in "$@"; do
  at=$((at + 1))
  if [ "$skip" = 1 ]; then skip=0; continue; fi
  if [ -n "$verb" ]; then
    case "$arg" in -*) ;; *) verb="$verb $arg"; verb_at=$at; break ;; esac
    continue
  fi
  case "$arg" in
    -H | --host | -c | --context | --config | -l | --log-level) skip=1 ;;
    -*) ;;
    container | image | volume | network | system | builder | buildx) verb=$arg; group_at=$at ;;
    *) verb="$arg"; verb_at=$at; group_at=$at; break ;;
  esac
done

# docker's own options, quoted, so a question asked of the daemon goes to the one the command was
# going to.
globals=''
at=0
for arg in "$@"; do
  at=$((at + 1))
  [ "$at" -lt "$group_at" ] || break
  globals="$globals $(q "$arg")"
done
ask() { eval "\"\$skein_docker\"$globals"' "$@"'; }

# The command as the person typed it, to copy.
typed() {
  printf 'docker'
  for arg in "$@"; do printf ' %s' "$(q "$arg")"; done
}

# Refuse when any of the named containers is not this box's. `$1` is the names, quoted; the rest is
# the command, for the line the refusal ends with. A name docker does not know is left for docker
# to report: it is not a container, so it is nobody's.
keep_to_this_box() {
  [ "${SKEIN_DOCKER_ANY_BOX-}" = 1 ] && return 0
  names=$1
  shift
  owners=$(eval "ask container inspect --format '{{.Name}}|{{index .Config.Labels \"skein.box\"}}|{{index .Config.Labels \"com.docker.compose.project.working_dir\"}}' $names" 2>/dev/null </dev/null)
  others=''
  while IFS='|' read -r name label from; do
    [ -n "$name" ] || continue
    [ "$label" = '<no value>' ] && label=''
    owner=$label
    if [ -z "$owner" ]; then
      case "$from" in "$skein_fleet"/*) owner=${from#"$skein_fleet"/}; owner=${owner%%/*} ;; esac
      case "$owner" in .*) owner='' ;; esac
    fi
    [ "$owner" = "$skein_box" ] && continue
    if [ -n "$owner" ]; then
      others="$others
  ${name#/} (box $owner)"
    else
      others="$others
  ${name#/} (no box: skein cannot tell whose it is)"
    fi
  done <<OWNERS
$owners
OWNERS
  [ -n "$others" ] || return 0
  {
    printf "skein: not run, because some of these containers are not this box's (%s):%s\n" \
      "$skein_box" "$others"
    printf "Every box shares one Docker daemon, so this can break another box's work.\n"
    printf 'Leave them out, or ask the person first. If they agree, run:\n'
    printf '  SKEIN_DOCKER_ANY_BOX=1 %s\n' "$(typed "$@")"
  } >&2
  exit 1
}

case "$verb" in
  rm | stop | kill | restart | pause | rename | update | "container rm" | "container remove" | \
    "container stop" | "container kill" | "container restart" | "container pause" | \
    "container rename" | "container update")
    # The containers are the words after the verb that are not options or an option's value. The
    # options that take a value are few here, except on `update`, where every long one does.
    names=''
    skip=0
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -le "$verb_at" ] && continue
      if [ "$skip" = 1 ]; then skip=0; continue; fi
      case "$arg" in
        --*=*) ;;
        -t | --time | -s | --signal | -m | --memory | -c | --cpu-shares) skip=1 ;;
        --*) case "$verb" in *update) skip=1 ;; esac ;;
        -*) ;;
        *) names="$names $(q "$arg")" ;;
      esac
    done
    [ -n "$names" ] && keep_to_this_box "$names" "$@"
    exec "$skein_docker" "$@"
    ;;
  *" prune")
    # A prune is filtered to this box only when the caller filtered it so; anything else reaches
    # every box's containers, volumes or images.
    mine="label=skein.box=$skein_box"
    prev=''
    for arg in "$@"; do
      case "$prev|$arg" in --filter\|"$mine" | *\|--filter="$mine") exec "$skein_docker" "$@" ;; esac
      prev=$arg
    done
    [ "${SKEIN_DOCKER_ANY_BOX-}" = 1 ] && exec "$skein_docker" "$@"
    {
      printf "skein: not run, because \`docker %s\` reaches every box's Docker, not only this box's (%s).\n" \
        "$verb" "$skein_box"
      printf "Every box shares one Docker daemon, so this can delete another box's containers, volumes or images.\n"
      printf "To remove only this box's stopped containers, run:\n"
      printf '  docker container prune --filter label=skein.box=%s\n' "$skein_box"
      printf 'Or ask the person first. If they agree, run:\n'
      printf '  SKEIN_DOCKER_ANY_BOX=1 %s\n' "$(typed "$@")"
    } >&2
    exit 1
    ;;
  compose)
    # compose's own options come before its subcommand, and some take a value. `-f` and
    # `--project-directory` are kept: they decide which files compose reads, and the label has to
    # go into the same project.
    sub=''
    sub_at=0
    files=0
    piped=0
    dir=''
    skip=''
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -le "$verb_at" ] && continue
      if [ -n "$skip" ]; then
        case "$skip" in
          file) files=1; [ "$arg" = - ] && piped=1 ;;
          dir) dir=$arg ;;
        esac
        skip=''
        continue
      fi
      case "$arg" in
        -f | --file) skip=file ;;
        --file=*) files=1; [ "${arg#*=}" = - ] && piped=1 ;;
        -f?*) files=1 ;;
        --project-directory) skip=dir ;;
        --project-directory=*) dir=${arg#*=} ;;
        -p | --project-name | --profile | --env-file | --ansi | --parallel | --progress) skip=other ;;
        -*) ;;
        *) sub=$arg; sub_at=$at; break ;;
      esac
    done
    # Everything before the subcommand, quoted: docker's options, `compose` and compose's.
    prefix=''
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -lt "$sub_at" ] || break
      prefix="$prefix $(q "$arg")"
    done
    project() { eval "\"\$skein_docker\"$prefix"' "$@"'; }

    # A command that changes a project changes every container in it, so every one of them has to
    # be this box's. compose itself says which they are.
    case "$sub" in
      up | create | scale | watch | down | rm | stop | kill | restart | pause)
        if [ "${SKEIN_DOCKER_ANY_BOX-}" != 1 ]; then
          names=''
          for id in $(project ps -a -q 2>/dev/null </dev/null); do names="$names $(q "$id")"; done
          [ -n "$names" ] && keep_to_this_box "$names" "$@"
        fi
        ;;
    esac

    case "$sub" in up | create | run | scale | watch) ;; *) exec "$skein_docker" "$@" ;; esac

    # The label, as one more compose file. It names each service, since compose has no setting
    # that reaches every service at once, so the services come from compose itself, every profile
    # included: `up svc` starts a service whose profile is off. A service that sets its own
    # cgroup_parent keeps it.
    labelled=''
    if [ "$piped" = 0 ]; then
      body=$(project --profile '*' config 2>/dev/null </dev/null | awk -v box="$skein_box" '
        /^services:/ { in_services = 1; next }
        /^[^ ]/ { in_services = 0 }
        in_services && /^  [^ ]/ { n++; name[n] = substr($0, 3); sub(/:$/, "", name[n]); next }
        in_services && /^    cgroup_parent:/ { own[n] = 1 }
        END {
          if (!n) exit 1
          print "services:"
          for (i = 1; i <= n; i++) {
            printf "  %s:\n    labels:\n      skein.box: \"%s\"\n", name[i], box
            if (!own[i]) printf "    cgroup_parent: /skein/containers/%s\n", box
          }
        }') || body=''
      keep="${XDG_CACHE_HOME:-${HOME:-/tmp}/.cache}/skein/compose"
      if [ -n "$body" ] && mkdir -p "$keep" 2>/dev/null; then
        # Named for its content, so the same project gets the same file every time and compose's
        # record of which files it read does not change from one `up` to the next.
        extra="$keep/labels-$(printf '%s\n' "$body" | cksum | cut -d' ' -f1).yml"
        [ -f "$extra" ] || { printf '%s\n' "$body" >"$extra.$$" && mv -f "$extra.$$" "$extra"; }
      else
        extra=''
      fi
      if [ -z "$extra" ] || [ ! -f "$extra" ]; then
        :
      elif [ "$files" = 1 ]; then
        # Named on the command line: one more `-f`, after the caller's, before the subcommand.
        if project -f "$extra" config -q >/dev/null 2>&1 </dev/null; then
          placed=0
          seen=0
          count=$#
          while [ "$seen" -lt "$count" ]; do
            arg="$1"
            shift
            seen=$((seen + 1))
            if [ "$placed" = 0 ] && [ "$seen" = "$sub_at" ]; then
              set -- "$@" -f "$extra"
              placed=1
            fi
            set -- "$@" "$arg"
          done
          labelled=1
        fi
      else
        # Found by compose: by `$COMPOSE_FILE`, or by the names compose looks for, in the project
        # directory and then each directory above it, with the first override beside the first
        # file. Naming any file turns that search off, so the search is done here and its answer
        # named, in the order compose's own search uses. A `.env` that sets COMPOSE_FILE is a third
        # way, read by compose alone; it is left unlabelled rather than guessed at.
        sep=${COMPOSE_PATH_SEPARATOR:-:}
        list=${COMPOSE_FILE-}
        start=${dir:-$PWD}
        if [ -z "$list" ] && ! grep -qs '^[[:space:]]*COMPOSE_FILE=' "$start/.env"; then
          d=$start
          while [ -n "$d" ]; do
            for n in compose.yaml compose.yml docker-compose.yml docker-compose.yaml; do
              if [ -f "$d/$n" ]; then list="$d/$n"; break 2; fi
            done
            [ "$d" = / ] && break
            d=$(dirname "$d")
          done
          if [ -n "$list" ]; then
            for n in compose.override.yml compose.override.yaml docker-compose.override.yml \
              docker-compose.override.yaml; do
              if [ -f "$d/$n" ]; then list="$list$sep$d/$n"; break; fi
            done
          fi
        fi
        if [ -n "$list" ] &&
          COMPOSE_FILE="$list$sep$extra" project config -q >/dev/null 2>&1 </dev/null; then
          COMPOSE_FILE="$list$sep$extra"
          export COMPOSE_FILE
          labelled=1
        fi
      fi
    fi
    if [ -z "$labelled" ]; then
      printf "skein: could not label this compose project as this box's (skein.box=%s), so stopping the box will not stop its containers. Running it anyway.\n" \
        "$skein_box" >&2
    fi
    exec "$skein_docker" "$@"
    ;;
  run | create | "container run" | "container create") ;;
  *) exec "$skein_docker" "$@" ;;
esac

# The caller's own --cgroup-parent wins. Anything else would be skein quietly overruling a request
# somebody made on purpose, on a flag whose whole point is placement. The label still goes on: it
# says whose the container is, which the caller's placement does not change.
cgroup=1
for arg in "$@"; do
  case "$arg" in --cgroup-parent | --cgroup-parent=*) cgroup=0 ;; esac
done

# Rebuilt rather than prepended to: the stamps have to land AFTER the verb, since docker refuses
# them as global options, and the verb is not always $1.
#
# Rotated rather than accumulated in a variable, because an argument list is not a string: a
# container command with spaces, quotes or newlines in it is ordinary — `docker run img sh -c "a b"`
# — and rebuilding through `$(...)` would split it. Take the first off the front, put it on the
# back, exactly $# times: the order comes back unchanged, with the stamps inserted where the verb
# passed by.
placed=0
seen=0
count=$#
while [ "$seen" -lt "$count" ]; do
  arg="$1"
  shift
  set -- "$@" "$arg"
  seen=$((seen + 1))
  if [ "$placed" = 0 ] && [ "$seen" = "$verb_at" ]; then
    set -- "$@" --label "skein.box=$skein_box"
    [ "$cgroup" = 1 ] && set -- "$@" --cgroup-parent "/skein/containers/$skein_box"
    placed=1
  fi
done
exec "$skein_docker" "$@"
DOCKERSHIM
  } >&"$new_fd" && land_new 755 keep || { drop_new; exit 1; }
  binds+=(--ro-bind "$docker_real" "$root/bin/docker.real")
  binds+=(--ro-bind-fd "$new_fd" "$docker_real")
fi
unset docker_real

# Who this box is, for everything that runs inside it.
#
# The probes record their signals under an identity, and every one of them used to read
# `SANDBOX_VM_ID`. That names the VM. It was also the box name for as long as a box WAS a sandbox,
# and the moment several boxes share one it stops being an identity at all: every box in this
# sandbox reports the same string, so they all write one another's status file and the board, which
# looks for each box by name, finds nothing and calls them all stale. Measured on the first migrated
# box — it showed `stale` on the board while visibly working.
#
# Exported here because this script is the only place that knows the answer: the agent, its hooks
# and every process they fork are all children of the tmux server started below, so one export
# reaches all of them. The sandbox cannot tell them apart, and a box cannot be asked to work out its
# own name from a path without guessing at a layout.
export SKEIN_BOX="$box"

# And `SANDBOX_VM_ID`, set to the same name (SKEIN-329, the owner's option A of 2026-12-14). Outside
# a box it is the sandbox's, and it stays that for skein-server and for every shell skein starts at
# fleet scope. Inside a box it now means this box, because hooks skein did not write still spell
# the box as `vmid="${SANDBOX_VM_ID:-$(hostname)}"` and shard their files by it: with the sandbox's
# value every box in it wrote one fused file (measured: a repo's own workflow journal, 157 sessions
# in one shard, docs/delivery.md section 4.1b). `SKEIN_BOX` is still the contract a hook should read
# (the box guide says so); this makes the hooks that do not read it file per box anyway. The
# sandbox's value is not on `inherited_env`, so nothing in a box can see it, and nothing in a box
# needs it: every reader of it in skein reads `SKEIN_BOX` first. The hostname is left alone; it is
# the sandbox's in every box, and changing it would change every box's prompt.
export SANDBOX_VM_ID="$box"

# Where the host writes what only the host may write. The state directory is bound READ-ONLY into
# this namespace, which is what makes it useful here: a message skein puts in `$SKEIN_STATE/inbox`
# is one no box can have written, and that is the whole of how "from you" is told apart from "from
# another box" (architecture §9.5 R10). The shared store's `mailbox/` stays writable and stays where
# box-to-box messages go.
export SKEIN_STATE="$state"

# That this is a box at all, for the one reader that needs to know (SKEIN-1086).
#
# `apiauth::off_switch_refused` refuses `$SKEIN_NO_API_AUTH` for a `skein-server` started in here:
# a box shares the fleet's network namespace, so a server it starts with auth off answers every
# other box exactly as the cockpit would (architecture §9.4). That used to be decided by the
# doorway's `SKEIN_LISTEN_INHERITED_ONLY` leaking in with the cockpit's environment, which SKEIN-972
# stopped. This says it on purpose instead. Not `SKEIN_BOX`: that names which box, is set by the
# crossings as well, and a test or a tool may reasonably set it outside one.
export SKEIN_IN_BOX=1

# Where this box's agent keeps its model scratch, instead of letting the CLI derive one from /tmp.
#
# Claude Code puts its temp directory at `${os.tmpdir()}/claude-<uid>` and REFUSES to start when
# that path exists and is not owned by the calling uid — a deliberate guard against a directory
# somebody else planted. Skein already argued this for the model calls it makes itself
# (`fleet::MODEL_SCRATCH`); a box is the other half, and it is the half a person watches. The box's
# `/tmp` is private (bound from `$tmp` below), so what this buys is not privacy from the other
# boxes: it is that a box no longer depends on nothing having got to a shared path first, which is
# the same reasoning at a different entry point rather than a second mechanism.
#
# The VALUE comes from skein — `fleet::MODEL_SCRATCH`, passed as `SKEIN_MODEL_SCRATCH` — so the path
# is defined once and this script only joins it to a HOME. That join has to happen HERE: `$HOME` is
# the box's own private home, bound over the sandbox's a few lines down, and no shell outside this
# namespace can name it. Exported beside `SKEIN_BOX` and for the same reason — the agent, its hooks
# and everything they fork are children of the tmux server started below.
#
# Absent means an older skein started this box, and then nothing is exported and the box behaves
# exactly as it did before. An empty export would be worse than none: `CLAUDE_CODE_TMPDIR=$HOME/`
# is a directory skein never meant to name.
if [ -n "${SKEIN_MODEL_SCRATCH-}" ] && [ -n "${HOME:-}" ]; then
  export CLAUDE_CODE_TMPDIR="$HOME/$SKEIN_MODEL_SCRATCH"
fi
unset SKEIN_MODEL_SCRATCH

# --dev-bind / / keeps the sandbox's own filesystem visible (the repo, the toolchains, the store
# mount) and then binds the box's private directories over the two paths that must not be shared.
# No --unshare-pid: the pid recorded below has to be the pid skein sees from outside, or nsenter has
# nothing to address.
# The binary that reports the anchor, resolved here and by absolute path.
#
# The line that reports it runs in the shell inside the box, whose PATH begins with the box's own
# `~/.local/bin`. That was shared read-write with every box in the fleet when this was written and
# is a per-box overlay now (see `overlay_paths` above), so an unqualified `tmux` there is no longer
# a binary ANY box can replace — but it is still one THIS box can, into its own upper layer, and
# the pid skein addresses this box by would be whatever that binary chose to print. The overlay
# narrows the blast radius and does not remove the reason. Resolved out here instead,
# before any box's namespace exists, against this script's own PATH — which is fixed and
# root-owned at the top of the file, so the one-line override that used to sit on this command is
# now what every command here gets.
#
# **The `~/.local/bin` in the sentence above is `box_path`, not a profile.** It said "a LOGIN shell
# … whose PATH includes `~/.local/bin`" and meant the profile, which puts nothing there on this
# substrate (see the measurement at the top of the file) — so for as long as that was the reason,
# the reason was false and the conclusion was right by accident. It is `export PATH="$box_path"` in
# that block that makes it true, and this resolution is what stops a box choosing the tmux whose pid
# skein would then address it by.
tmux_bin="$(command -v tmux || true)"
[ -n "$tmux_bin" ] || { echo "skein: no tmux on the sandbox's own PATH, so this box has no session" >&2; exit 1; }

# The wall that keeps this box's signals in (SKEIN-1898), resolved here and by absolute path, for
# `tmux_bin`'s reason: what runs it is the shell inside the box, and it has to be skein's program
# and not one the box chose. Every box shares the sandbox's PID namespace and uid (no
# --unshare-pid, below), so without it any process here could signal skein and every other box.
# `skein scope-signals` puts the session in a Landlock domain scoped to LANDLOCK_SCOPE_SIGNAL and
# then becomes it: a process in the domain signals only its own domain, and skein, outside every
# domain, still signals in. `src/scope.rs` says what it restricts and why; each crossing
# (`Place::enter`) is put in a domain of its own the same way.
#
# `skein` under the fleet root's `.skein`, which every covered box sees read-only, resolved through
# its `current` link now, so an update that swaps the link mid-start cannot hand the box half of
# each. Not for the workshop box, which is given the sandbox as it is, as the isolation block above
# is not. A skein that is not there, or a kernel without scoping (the helper decides that and says
# so), starts the box unscoped with a sentence, the way the overlay above falls back: a fleet whose
# every box refuses to start is the one failure this file must never have.
#
# **And says which on STDOUT, as `SKEIN_SIGNALS`** (SKEIN-1901), beside the launcher revision
# below, because the sentence on stderr is dropped when the start succeeds (SKEIN-846) and a box
# that can signal skein looked like every other box. `scoped`, or `unscoped` and the kernel's
# reason, are the helper's answer to `--check`, since only it knows what the kernel offers;
# `unscoped no-skein` and `workshop` are the two cases decided here. A helper too old to answer
# leaves it unsaid, which skein reads as neither. skein keeps the line in the box's placement
# record (`fleet::signals_from_launch`). Printed after this block rather than in it, so a fragment
# that lifts the block to run a probe the way the session runs is not handed a line of output.
scope_cmd=()
signals=workshop
if [ "${SKEIN_BOX_PRIVILEGED-}" != "1" ]; then
  scope_bin="$(readlink -f -- "${SKEIN_FLEET_ROOT:-/boxes}/.skein/skein" 2>/dev/null || true)"
  if [ -n "$scope_bin" ] && [ -f "$scope_bin" ] && [ -x "$scope_bin" ]; then
    scope_cmd=("$scope_bin" scope-signals --)
    signals="$("$scope_bin" scope-signals --check 2>/dev/null || true)"
    case "$signals" in scoped | "unscoped "*) ;; *) signals="" ;; esac
  else
    signals="unscoped no-skein"
    echo "skein: $box starts with its signals unscoped, because there is no skein at \
${SKEIN_FLEET_ROOT:-/boxes}/.skein/skein to scope them: what runs in it can signal processes \
outside it, skein's among them. Installing skein again puts it there." >&2
  fi
  unset scope_bin
fi

# Reported over the channel skein opened, beside the anchor below and for the same reason: this is
# the only moment the answer exists. The namespace is about to be made, and afterwards nothing on
# the host can ask which script made it — so it is said here and recorded in the placement.
printf "SKEIN_LAUNCHER %s\n" "$launcher_revision"
[ -z "$signals" ] || printf 'SKEIN_SIGNALS %s\n' "$signals"
unset signals
# What this box was given from the depot (SKEIN-1372), `key=entry` apart: each agent CLI and Rust
# toolchain the binds above actually made, which is what the box runs until it restarts. Always
# printed, empty when nothing was, so a box on the sandbox's own copies reads as that and not as
# a launcher too old to say. Before the namespace exists, for `SKEIN_LAUNCHER`'s reason.
printf "SKEIN_VERSIONS%s\n" "$versions_bound"

# SURFACE 1 — the box's own terminal (SKEIN-846).
#
# The banner decided ~400 lines up has not been anywhere a person looks yet, and *this* is the pty
# that belongs to the box rather than to the command that started it: the tmux pane below is what
# `skein attach` attaches to and what anyone opening a shell in this box lands in. The `echo` up
# there happens in the launcher, long before this namespace or this pty exist, so it could never
# have reached here however it was redirected.
#
# Spelled as a wrapper around the pane's own command rather than a second tmux call, because tmux
# has no way to write into a pane it is not running: `send-keys` would TYPE the sentence at the
# shell, which executes it, and `display-message` is a status flash that is gone before anybody
# attaches. Printing it as the pane's first act puts it at the top of that pane's scrollback, where
# it stays for the life of the box.
#
# `sh -c SCRIPT NAME ARGS…` makes NAME `$0` and ARGS `$@`, so the sentence rides as `$0` and needs no
# quoting into the single-quoted bwrap block below — which is why the array is built out here, where
# apostrophes are still allowed, and passed through as ordinary positionals.
pane_cmd=("$@")
if [ -n "$announce" ]; then
  pane_cmd=(sh -c 'printf "\n%s\n\n" "$0"; exec "$@"' "$announce" "$@")
fi

# The directories held open only for the launcher's own writes are closed rather than inherited by
# the box; the ones bound by descriptor bwrap closes itself once it has bound them.
for held in "$bin_at" "$claude_at"; do
  [ -n "$held" ] || continue
  held="${held##*/}"
  exec {held}<&-
done
unset held

exec bwrap \
  --dev-bind / / \
  --bind-fd "${tmp_at##*/}" /tmp \
  "${binds[@]}" \
  -- \
  ${scope_cmd[@]+"${scope_cmd[@]}"} \
  bash --noprofile --norc -c '
    tmux_bin="$1"; session="$2"; sock="$3"; pidfile="$4"; tree="$5"; box_path="$6"; repo_tools="$7"
    rustup_home="$8"; repo_kinds="$9"
    shift 9
    # NOT a login shell, and that is the point of the spelling above (SKEIN-1492). This block is the
    # launcher talking: its stdout is the channel skein reads the anchor from. As bash -lc it
    # sourced ~/.bash_profile out of the box own home first, a file the box writes, so the box had
    # the first word on that channel and, with a trap on EXIT, the last. It sources nothing now:
    # no profile, no rc file, and no BASH_ENV, which the list at the top no longer inherits. The
    # agent still gets a login shell, because the pane command skein passes is itself bash -lc,
    # and what that one prints goes to the pane.
    #
    # That is not what skein rests on. A process in this box can still write to this shell stdout
    # through /proc, so skein checks at fleet scope that the pid named here is in this box
    # (anchor_belongs_probe in src/place/record.rs) and records nothing if it is not.
    #
    # The box own PATH, decided at the top of this file and handed across as a positional.
    #
    # HERE and not before the exec, and not with bwrap --setenv: setting it before the exec would
    # resolve bwrap itself through a box-writable directory.
    #
    # What it reaches is everything, which is the point. tmux inherits it, the server the next line
    # starts inherits it from tmux, and the pane command -- the agent -- inherits it from the
    # server. That chain is the box agent session, and before this line it ran on the fixed six
    # with no ~/.local/bin in it (SKEIN-851).
    export PATH="$box_path"
    # The agent CLI does not update ITSELF in a box; skein updates it for every box at once.
    #
    # This is the half of SKEIN-968 that faces the person rather than the attacker. The `--ro-bind`
    # of /usr/local/share/npm-global up in the bind list is what makes a box unable to replace the
    # agent every other box runs; on its own it turns a silent background write into a silent
    # background FAILURE, and Claude Code surfaces those — so every box would carry a red update
    # line about a directory it is never again allowed to write. A guard that makes the tool
    # complain is a guard people learn to read past.
    #
    # Both names, and both are read out of the binary rather than remembered. `strings` on
    # `/usr/local/share/npm-global/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe`
    # (2.1.278) describes them in its own words: DISABLE_AUTOUPDATER "turns off BACKGROUND
    # auto-updates only", and under DISABLE_UPDATES it will "report the stale version but propose
    # nothing -- that is an admin decision (`claude update` refuses under DISABLE_UPDATES)". The
    # first stops the unasked-for write; the second turns a hand-typed `claude update` into one
    # clear refusal instead of an npm permission error nobody can act on. Neither hides the
    # version: a box is still told when it is behind, which is what must stay true while the
    # installing moves to skein.
    #
    # Exported HERE for the reason the paragraph above gives about PATH, and it reaches the agent
    # down the same tmux chain.
    export DISABLE_AUTOUPDATER=1 DISABLE_UPDATES=1
    # How this box reaches GitHub, named again so a crossing carries it (SKEIN-1644). The launcher
    # set all three above, in the GitHub block, and they are already in this shell environment, so
    # this export changes nothing for the session. What it changes is a crossing: a crossing takes
    # from the anchor every name this block exports (place::session_exports), and these were
    # exported only outside it, so a crossing into a scoped box had no SKEIN_GIT_TOKENS (git asked
    # the credential helper and got nothing, the git shim took its unscoped path, gh found no
    # token) and the NO_PROXY of skein-server, which sends GitHub back through the sandbox proxy
    # that never sees this box token. The values are the session own, read from the anchor, and a
    # name the launcher did not set (an unscoped box has no SKEIN_GIT_TOKENS) is in neither.
    export SKEIN_GIT_TOKENS NO_PROXY no_proxy
    # Where the host writes for this box, and where its agent keeps model scratch, named again for
    # the same reason (SKEIN-1663). The launcher exported both above, outside this block, so a
    # crossing had neither. Without SKEIN_STATE, skein-job in a crossing could not read the answer
    # skein wrote for it, and the hooks, the mailbox and the status line of an agent run through one
    # (sandbox::resume_box runs it headless that way) found no inbox and no signals. Without
    # CLAUDE_CODE_TMPDIR that agent put its scratch at the /tmp path the CLI derives, which is the
    # path the launcher moved the session off. The values are the session own, read from the
    # anchor. A box started by a skein that passed no SKEIN_MODEL_SCRATCH has no CLAUDE_CODE_TMPDIR,
    # and naming an unset variable here puts nothing in the environment, so its crossings have
    # none either.
    #
    # Every other name the launcher exports outside this block, and why this line does not name it:
    #   PATH          This block exports it as box_path, and place::session_exports reads that
    #                 export and does not carry it: the session PATH begins with a directory this
    #                 box can write, and a crossing resolves env and nsenter in front of the hop.
    #                 Place::wrap builds the same string past the hop.
    #   SKEIN_BOX     Which box this is has to be what skein recorded, not what a process in the box
    #                 holds: the anchor environment is the box own, and a crossing that took the
    #                 name from it would file its signals under whatever name the box chose.
    #                 Place::wrap sets it from the placement.
    #   SANDBOX_VM_ID The same name as SKEIN_BOX, for hooks that read this one (SKEIN-329), and set
    #                 by Place::wrap from the placement for the same reason.
    #   SKEIN_IN_BOX  Place::enter sets it on the exec itself, so it holds when the anchor
    #                 environment cannot be read. Taken from the anchor, a box that unset it in its
    #                 own server would have crossings that do not count as in a box, and that is
    #                 what apiauth reads.
    #   GH_TOKEN      Carried, by the other route: the launcher unsets or replaces it per box, which
    #                 makes it one of place::session_decides, and a crossing takes those from the
    #                 anchor too.
    # SKEIN_GIT_ASKED is exported by the git shim to the git it runs, per call, and is no part of
    # the session.
    export SKEIN_STATE CLAUDE_CODE_TMPDIR
    # The fleet shared Rust toolchain, whose bin is already on box_path (SKEIN-1337). Exported here
    # for the same reason as the two above. CARGO_HOME is the box own, unless the repo download
    # cache below takes it.
    #
    # CARGO_INSTALL_ROOT because `cargo install` writes into CARGO_HOME/bin by default, and that is
    # the shared read-only bin, so every install failed (SKEIN-1349). ~/.local/bin is first on
    # box_path. ~/.local is the per-box copy-on-write overlay, so an install lasts until the box
    # restarts; the box guide (src/plugin/guide/box-guide.md) says so.
    #
    # Once a toolchain is rolled out (SKEIN-1372), RUSTUP_HOME is the read-only home the launcher put
    # together at ~/.rustup instead, and RUSTUP_AUTO_INSTALL=0 turns a toolchain it lacks into
    # rustup saying it is not installed, where an install attempt failed on a read-only temp root.
    #
    # In a box with a repo tools area and no depot pin, RUSTUP_HOME is the area rustup instead
    # (SKEIN-1431, "which home wins" at the toolchain block above), and writable. Auto-install is
    # still off: the shim installs a missing toolchain itself, under the repo lock, and rustup
    # installing one on its own would take no lock. What gets past the shim (the fleet toolchain
    # proxies at their own path, which the box can see) then hears the toolchain is not installed,
    # and does not install it unlocked. CARGO_INSTALL_ROOT is set with the area below, and CARGO_HOME
    # too in a rust repo; a repo of other kinds leaves cargo its default, the box own ~/.cargo.
    if [ -n "$rustup_home" ] && [ "$rustup_home" = "$repo_tools/rustup" ]; then
      export RUSTUP_HOME="$rustup_home" RUSTUP_AUTO_INSTALL=0
    elif [ -n "$rustup_home" ]; then
      export RUSTUP_HOME="$rustup_home" CARGO_HOME="$HOME/.cargo" CARGO_INSTALL_ROOT="$HOME/.local" \
        RUSTUP_AUTO_INSTALL=0
    elif [ -d "${SKEIN_FLEET_ROOT:-/boxes}/.skein/toolchain/rustup" ]; then
      export RUSTUP_HOME="${SKEIN_FLEET_ROOT:-/boxes}/.skein/toolchain/rustup" CARGO_HOME="$HOME/.cargo" \
        CARGO_INSTALL_ROOT="$HOME/.local"
    else
      # No rustup home anywhere, yet the toolchain bin may still be bound read-only over
      # ~/.cargo/bin, so cargo install needs ~/.local here too (SKEIN-1897). An area below moves it.
      export CARGO_INSTALL_ROOT="$HOME/.local"
    fi
    # This repo tools area, shared by its boxes (SKEIN-1431, bound at ~/.repo-tools at fleet scope
    # above): every download cache under cache/, and every tool manager pointed into it, so what an
    # agent installs lasts across restarts and every box of the repo has it. Its bin, tools/bin, is
    # on box_path after the fleet npm prefix, and cargo install, uv tool, pipx, go install and
    # npm i -g all put their commands there.
    #
    # The caches are shared because what was measured on 2026-10-29 in two bwrap namespaces at once
    # decides it (SKEIN-1350): cargo, npm with npx, pip, uv and pnpm each finished every round
    # sharing one cache. cargo shares its whole CARGO_HOME and not only registry and git, because
    # its download lock is the CARGO_HOME file .package-cache: with registry and git shared and the
    # lock per box, two boxes fetching one git dependency at once failed in two rounds of three. The
    # toolchain bin stays the read-only ~/.cargo/bin on box_path.
    #
    # Two things do not follow the caches into the area, because a hard link cannot cross from one
    # mount to another even on one file system (link(2) answers EXDEV, measured with bwrap 0.11), and
    # the area and the box checkout are two binds. pnpm builds node_modules by hard links from its
    # store, and copies every file when it cannot, which made every worktree a full copy
    # (SKEIN-1429). So its store is this box own, beside the checkout in the box root, which is one
    # bind with every worktree under tree: hard links again, one copy per box. And uv still copies
    # from its cache into a venv (UV_LINK_MODE=copy), where it would warn at every install before
    # copying anyway.
    #
    # npm global prefix moves too, and the agent CLIs stay where they are: they are found on
    # box_path in the fleet prefix, which nothing here changes.
    #
    # The caches follow the repo kinds, each kind in an if of its own (SKEIN-1373, the owner on
    # 2026-11-06: no point giving a node repo the Rust cache, or a rust repo npm). Where the tool
    # managers install does not: cargo install, npm i -g, uv tool, pipx and go install put their
    # commands in the area for every repo, so a cargo tool an agent of a node repo installs is still
    # on its PATH after a restart. A kind the repo lacks has its cache names not exported at all,
    # rather than exported and left unmade: unexported, a tool that runs anyway uses the box own
    # default (~/.cargo, ~/.npm, ~/.cache/pip, ~/go), which works and is counted against that box,
    # where an export would quietly grow the shared cache for a kind the owner said the repo is not.
    has_kind() { case " $repo_kinds " in *" $1 "*) return 0 ;; esac; return 1; }
    if [ -n "$repo_tools" ] && [ -d "$repo_tools" ]; then
      mkdir -p "$repo_tools/tools/bin" "$repo_tools/cache" 2>/dev/null
      export SKEIN_REPO_TOOLS="$repo_tools" CARGO_INSTALL_ROOT="$repo_tools/tools" \
        NPM_CONFIG_PREFIX="$repo_tools/tools" PNPM_HOME="$repo_tools/pnpm" \
        pnpm_config_global_bin_dir="$repo_tools/tools/bin" NVM_DIR="$repo_tools/nvm" \
        FNM_DIR="$repo_tools/fnm" VOLTA_HOME="$repo_tools/volta" \
        UV_PYTHON_INSTALL_DIR="$repo_tools/uv/python" UV_TOOL_DIR="$repo_tools/uv/tools" \
        UV_TOOL_BIN_DIR="$repo_tools/tools/bin" PIPX_HOME="$repo_tools/pipx" \
        PIPX_BIN_DIR="$repo_tools/tools/bin" PYENV_ROOT="$repo_tools/pyenv" \
        GOBIN="$repo_tools/tools/bin" MISE_DATA_DIR="$repo_tools/mise"
    fi
    if [ -n "$repo_tools" ] && [ -d "$repo_tools" ] && has_kind rust; then
      export CARGO_HOME="$repo_tools/cache/cargo"
    fi
    if [ -n "$repo_tools" ] && [ -d "$repo_tools" ] && has_kind node; then
      export npm_config_cache="$repo_tools/cache/npm" \
        npm_config_store_dir="${tree%/*}/pnpm-store" pnpm_config_store_dir="${tree%/*}/pnpm-store"
    fi
    if [ -n "$repo_tools" ] && [ -d "$repo_tools" ] && has_kind python; then
      export PIP_CACHE_DIR="$repo_tools/cache/pip" UV_CACHE_DIR="$repo_tools/cache/uv" UV_LINK_MODE=copy
    fi
    if [ -n "$repo_tools" ] && [ -d "$repo_tools" ] && has_kind go; then
      export GOPATH="$repo_tools/go"
    fi
    # No compiler cache yet, and no RUSTC_WRAPPER for any box (SKEIN-1373). Two things come first.
    # SKEIN-1479: sccache compiles in its own server, which outlives the job that started it, keeps
    # that job cgroup from being removed, and charges every later compile there, outside the queue.
    # SKEIN-1481: sccache 0.13 keys each entry by the target directory path, so a lane or box got 0
    # hits of 101 from another (measured 2026-11-06), and 101 of 101 only at one path.
    unset -f has_kind
    # The browsers directory of this box alone, where the kit links the fleet browsers (SKEIN-1341).
    # GC off, or Playwright removes the links to browsers the projects here do not use (measured).
    export PLAYWRIGHT_BROWSERS_PATH="$HOME/.cache/ms-playwright" PLAYWRIGHT_SKIP_BROWSER_GC=1
    # $TMUX is inherited from whatever session started skein, and when it is set tmux takes the
    # socket path from it VERBATIM instead of computing one and creating its parent directory. That
    # path names the OUTER /tmp, which does not exist in this box private one, so the server fails
    # to start — while the client still exits 0. Silent, and it reads exactly like a namespace
    # restriction. Unset it: this box session is not nested inside anything.
    unset TMUX TMUX_TMPDIR
    # cd here rather than relying on bwrap --chdir. This was a login shell once, and sourcing the
    # profile moved it: the box started at / instead of its tree.
    cd "$tree" || exit 1
    "$tmux_bin" -S "$sock" new-session -d -s "$session" -- "$@" || exit 1
    # The anchor. A namespace lives as long as some process is in it, and the tmux server
    # double-forks away from this shell — so the shell exits while the box keeps running, and its
    # pid would name a corpse. The server is the right anchor on its own terms: it is in the
    # namespace, it lives exactly as long as the box does, and skein already treats it as the box life.
    # Box alive <=> server alive <=> namespace joinable, and kill-server drops the last process in
    # the namespace, which frees it.
    #
    # Reported on STDOUT, over the channel skein opened, and written to the pidfile only for the
    # box to read. skein must never read that file: it lives under the box own root, which is bound
    # read-write, so a box can put a SIBLING tmux server pid there — and the next provisioning,
    # diff, upload or takeover skein runs for this box would run in that sibling namespace instead.
    # A confused deputy walking straight through the file cover above.
    #
    # (No apostrophes and no single quotes in here: the whole block is one single-quoted argument
    # to bash, so either one ends it early. Caught by a box that tried to cd to its pidfile.)
    anchor="$("$tmux_bin" -S "$sock" display -p "#{pid}")" || exit 1
    printf "%s\n" "$anchor" > "$pidfile"
    printf "SKEIN_ANCHOR %s\n" "$anchor"
  ' bash "$tmux_bin" "$session" "$sock" "$pidfile" "$tree" "$box_path" "${repo_tools-}" \
    "${rustup_home-}" "${repo_kinds-}" "${pane_cmd[@]}"

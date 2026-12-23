# The launcher's cgroup work as it stood at 5853aac1, before it moved into Rust
# (`fleet::boxcgroup`, SKEIN-1518): src/box-session.sh's blocks, byte for byte, in the order the
# launcher ran them, so `fleet::boxcgroup`'s tests can run the old and the new side by side on
# made-up trees. Nothing runs this but those tests; the harness that does sets what the launcher's
# argv and environment did, and says which words it substitutes and why.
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
containers_slice=""
[ -f /etc/systemd/user/docker.service ] && containers_slice=skein-containers.slice
# And with the boxes beside them in skein.slice, the fleet's ceiling, `skein=` below, is that
# slice's rather than root's `skein` cgroup's.
fleet_slice=""
[ -n "$containers_slice" ] && [ "$boxes_rel" != skein ] && fleet_slice=skein.slice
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
if [ "${1-}" = "--ceilings" ]; then
  fleet_limits="${SKEIN_FLEET_LIMITS-}"
  apply_fleet_ceilings
  exit 0
fi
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

#!/usr/bin/env bash
# The launcher as it was before SKEIN-1518 moved the session into Rust (commit c522555b), without its
# comments. Boxes it started are running wherever skein is updated: tests/fleet_launch/carried.rs
# starts one with it and enters, restarts and stops it with this build's skein. Never edited.
set -uo pipefail
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
box_path="$HOME/.local/bin:/usr/local/share/npm-global/bin:$HOME/.repo-tools/tools/bin:$HOME/.cargo/bin:$HOME/.skein-bin:$PATH"
launcher_revision="@SKEIN_LAUNCHER_REVISION@"
cgroup_mount="${SKEIN_CGROUP_ROOT-}"
unset SKEIN_CGROUP_ROOT
ensure_container_cgroup() {
  for c in "$cgroup_mount/skein" "$cgroup_mount/skein/containers"; do
    sudo -n mkdir -p "$c" 2>/dev/null || return 0
    sudo -n sh -c 'echo "+memory +pids +cpu" > "$1/cgroup.subtree_control"' _ "$c" 2>/dev/null || true
  done
}
containers_slice=""
[ -f /etc/systemd/user/docker.service ] && containers_slice=skein.slice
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
  for pair in $(printf '%s' "${SKEIN_FLEET_GUARANTEES-}" | tr ',' ' '); do
    dir="$cgroup_mount/${pair%%=*}"
    want="${pair#*=}"
    [ "${pair%%=*}" = boxes ] || [ -d "$dir" ] || continue
    case "${want%M}" in
      "" | *[!0-9]*)
        echo "skein: ignoring the guarantee on ${dir##*/}: '$want' is not a size this launcher understands" >&2
        continue
        ;;
    esac
    mib="${want%M}"
    [ -n "$scale" ] && mib=$(( mib * actual / planned ))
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
  if [ -d "$cgroup_mount/skein/containers" ]; then
    sudo -n sh -c 'echo "$1" > "$2"' _ 50 "$cgroup_mount/skein/containers/cpu.weight" 2>/dev/null || true
  fi
  for pair in $(printf '%s' "$fleet_limits" | tr ',' ' '); do
    case "$pair" in total=*) continue ;; esac
    dir="$cgroup_mount/${pair%%=*}"
    spec="${pair#*=}"
    [ -d "$dir" ] || continue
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
    if [ "${pair%%=*}" = skein/containers ] && [ -n "${containers_slice:-}" ]; then
      slice_ceiling "$containers_slice" "${spec##*/}" "${spec%%/*}"
      continue
    fi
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
case "${1-}" in
  --request-package | --request-write)
    what="${1#--request-}"
    shift
    exec "${SKEIN_FLEET_ROOT:-/boxes}/.skein/skein" box-request "$what" "$@"
    ;;
  --live-session) exec "${SKEIN_FLEET_ROOT:-/boxes}/.skein/skein" box-request session ;;
esac
if [ "${1-}" = "--ceilings" ]; then
  fleet_limits="${SKEIN_FLEET_LIMITS-}"
  apply_fleet_ceilings
  exit 0
fi
box="${1:?usage: box-session.sh <box> <root> <pidfile> <session> <state> <cmd…>}"
root="${2:?missing box root}"
pidfile="${3:?missing pidfile}"
session="${4:?missing session name}"
state="${5:?missing host state dir}"
limits="${6-}"
shift 6
fleet_limits="${SKEIN_FLEET_LIMITS-}"
unset SKEIN_FLEET_LIMITS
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
sock="$root/session.sock"
mkdir -p "$root" "$tree" "$(dirname "$pidfile")" || exit 1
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
unset held_pair held_fd SKEIN_BOX_HELD SKEIN_BOX_TELEMETRY
if [ -z "$home_at" ] || [ -z "$tmp_at" ] || [ -z "$state_at" ] || [ -z "$bin_at" ]; then
  echo "skein: $box cannot start: it was not started through \`skein box-start\`, which makes and \
checks the box's own directories, so there is nothing here to bind its home from. Starting it from \
the cockpit or with skein does that." >&2
  exit 1
fi
skein_exec="${SKEIN_BOX_EXEC-}"
unset SKEIN_BOX_EXEC
if [ ! -x "$skein_exec" ]; then
  echo "skein: $box cannot start: it was not started through \`skein box-start\`, which builds the \
start of its mount list and starts bwrap. Starting it from the cockpit or with skein does that." >&2
  exit 1
fi
open_new() {
  new_at="$1/.$2.$$.$RANDOM$RANDOM"; new_name="$1/$2"; new_fd=''
  set -C
  { exec {new_fd}>"$new_at"; } 2>/dev/null
  set +C
  [ -n "$new_fd" ] && [ -f "/proc/$$/fd/$new_fd" ] && return 0
  drop_new
  return 1
}
land_new() {
  chmod "$1" "/proc/$$/fd/$new_fd" && mv -fT -- "$new_at" "$new_name" || { drop_new; return 1; }
  exec {new_fd}>&-
}
drop_new() {
  [ -n "${new_fd-}" ] && exec {new_fd}>&-
  rm -f -- "${new_at-}"
  new_fd=''
}
chmod 700 "$home_at" "$tmp_at" 2>/dev/null || true
if tmux -S "$sock" ls >/dev/null 2>&1; then
  echo "skein: box $box is already running; add a session with: tmux -S $sock new-session -d -s $session …" >&2
  exit 4
fi
rm -f "$sock"
start_id="$(date -u +%Y%m%d%H%M%S)-$$"
open_new "$tmp_at" skein-start-id && printf '%s\n' "$start_id" >&"$new_fd" && land_new =rw || { drop_new; exit 1; }
cgroup_root="$cgroup_mount/skein"
cg="$cgroup_root/$box"
limits_state="uncapped no-cgroup-delegation"
if [ -z "$cgroup_mount" ]; then
  limits_state="uncapped no-cgroup-root"
  echo "skein: no cgroup root was named (\$SKEIN_CGROUP_ROOT is unset), so $box was given no cgroup and runs WITHOUT a memory ceiling" >&2
elif sudo -n mkdir -p "$cgroup_root" 2>/dev/null \
  && sudo -n sh -c 'echo "+memory +pids" > '"$cgroup_root"'/cgroup.subtree_control' 2>/dev/null \
  && sudo -n mkdir -p "$cg" 2>/dev/null; then
  ( apply_fleet_ceilings ) || echo "skein: the shared ceilings could not be applied for $box; it starts under whatever is already on those cgroups" >&2
  for kv in $(printf '%s' "$limits" | tr ',' ' '); do
    case "$kv" in
      max=*)  sudo -n sh -c 'echo "$1" > "$2"' _ "${kv#max=}"  "$cg/memory.max"  2>/dev/null || true ;;
      high=*) sudo -n sh -c 'echo "$1" > "$2"' _ "${kv#high=}" "$cg/memory.high" 2>/dev/null || true ;;
      pids=*) sudo -n sh -c 'echo "$1" > "$2"' _ "${kv#pids=}" "$cg/pids.max"    2>/dev/null || true ;;
      *) echo "skein: ignoring unknown limit $kv for $box" >&2 ;;
    esac
  done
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
  echo "skein: no cgroup delegation in this sandbox; $box runs WITHOUT a memory ceiling, so a runaway build in it can take the whole fleet down" >&2
fi
open_new "$state" limits.state && printf '%s\n' "$limits_state" >&"$new_fd" && land_new =rw || drop_new
[ "${ANTHROPIC_API_KEY-}" = proxy-managed ] && unset ANTHROPIC_API_KEY
repo_tools=""
unset SKEIN_BOX_TOOLS
[ -z "$tools_at" ] || repo_tools="$HOME/.repo-tools"
tmux_bin="$(command -v tmux || true)"
[ -n "$tmux_bin" ] || { echo "skein: no tmux on the sandbox's own PATH, so this box has no session" >&2; exit 1; }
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
printf "SKEIN_LAUNCHER %s\n" "$launcher_revision"
rm -f -- "$state/signals.state"
open_new "$state" signals.state && printf '%s\n' "$signals" >&"$new_fd" && land_new =rw || drop_new
unset signals
exec "$skein_exec" box-start --bwrap "$box" "$root" "$state" \
  "${tmp_at##*/}" "${home_at##*/}" "${state_at##*/}" "${vartmp_at##*/}" "${bin_at##*/}" \
  "${tools_at##*/}" "${skeinbin_at##*/}" \
  -- \
  ${scope_cmd[@]+"${scope_cmd[@]}"} \
  bash --noprofile --norc -c '
    tmux_bin="$1"; session="$2"; sock="$3"; pidfile="$4"; tree="$5"; box_path="$6"; repo_tools="$7"
    repo_kinds="$8"
    shift 8
    rustup_home="${SKEIN_BOX_RUSTUP_HOME-}"
    unset SKEIN_BOX_RUSTUP_HOME
    export PATH="$box_path"
    export DISABLE_AUTOUPDATER=1 DISABLE_UPDATES=1
    export SKEIN_GIT_TOKENS NO_PROXY no_proxy
    export HTTPS_PROXY https_proxy GIT_SSL_CAINFO SSL_CERT_FILE CURL_CA_BUNDLE REQUESTS_CA_BUNDLE NODE_EXTRA_CA_CERTS NODE_USE_ENV_PROXY
    export SKEIN_STATE CLAUDE_CODE_TMPDIR
    if [ -n "$rustup_home" ] && [ "$rustup_home" = "$repo_tools/rustup" ]; then
      export RUSTUP_HOME="$rustup_home" RUSTUP_AUTO_INSTALL=0
    elif [ -n "$rustup_home" ]; then
      export RUSTUP_HOME="$rustup_home" CARGO_HOME="$HOME/.cargo" CARGO_INSTALL_ROOT="$HOME/.local" \
        RUSTUP_AUTO_INSTALL=0
    elif [ -d "${SKEIN_FLEET_ROOT:-/boxes}/.skein/toolchain/rustup" ]; then
      export RUSTUP_HOME="${SKEIN_FLEET_ROOT:-/boxes}/.skein/toolchain/rustup" CARGO_HOME="$HOME/.cargo" \
        CARGO_INSTALL_ROOT="$HOME/.local"
    else
      export CARGO_INSTALL_ROOT="$HOME/.local"
    fi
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
    unset -f has_kind
    export PLAYWRIGHT_BROWSERS_PATH="$HOME/.cache/ms-playwright" PLAYWRIGHT_SKIP_BROWSER_GC=1
    unset TMUX TMUX_TMPDIR
    cd "$tree" || exit 1
    "$tmux_bin" -S "$sock" new-session -d -s "$session" -- "$@" || exit 1
    anchor="$("$tmux_bin" -S "$sock" display -p "#{pid}")" || exit 1
    printf "%s\n" "$anchor" > "$pidfile"
    printf "SKEIN_ANCHOR %s\n" "$anchor"
  ' bash "$tmux_bin" "$session" "$sock" "$pidfile" "$tree" "$box_path" "${repo_tools-}" \
    --pane "$@"

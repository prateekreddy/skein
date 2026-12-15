# The body of the `rustup` shim every box is given at `~/.cargo/bin/rustup`, the program every
# rustup proxy (`cargo`, `rustc`, ...) runs as (SKEIN-1518, slice 7): the fleet's toolchain is
# read-only, a repo's tools area installs its own toolchains one box at a time, and a toolchain the
# repo pins that the fleet does not have yet is named rather than fetched. Why is said where the
# launcher writes it (`box-session.sh`, the toolchain binds).
#
# Not a script on its own. The launcher writes each box's shim as `#!/bin/bash`, then the values
# that are the box's own, then this file, read from beside the launcher:
#
#   skein_rustup       the fleet's real rustup
#   skein_missing      the toolchain the repo pins that the fleet lacks, as its entry, or empty
#   skein_missing_at   that toolchain's own name, the directory rustup would look for
#   skein_channel      its channel, as a `rust-toolchain` file spells it
#   skein_tree         the box's checkout, the only place whose toolchain file this answers for
#   skein_area_tc      the fleet toolchain the repo's tools area links as `fleet`, or empty
#
# `skein_rustup` stays the second line: a test reads it there to find the program behind a box's
# shim. Static, so the same bytes serve every box; `fleet::launcher_revision` hashes it with the
# launcher.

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

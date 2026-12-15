#!/usr/bin/env bash
# skein box-diff.sh — write this box's branch-vs-base shortstat into its own reports, for the
# board's diff badge. Only the shortstat: the patch and the commit list it once wrote had no reader
# left (SKEIN-1803). Not the repo's store, which every box of the repo can write, so any of them
# could set this box's badge (SKEIN-1948).
# Wired from the Stop hook (turn-end). Fail-soft; prints nothing to stdout (Stop hook output
# is injected into the prompt).
set -uo pipefail

cwd="${CLAUDE_PROJECT_DIR:-$PWD}"
root="$(git -C "$cwd" rev-parse --show-toplevel 2>/dev/null || echo "$cwd")"
# Which store this box reports into, and under which name: both decided in box-self.sh, installed
# beside this script, which says why neither is guessed (SKEIN-1174). Either one unknown is a quiet
# exit — a hook's stdout is read by the agent, and a signal nobody files is one the board already
# calls missing, while one filed in the checkout or under the sandbox's name is one it believes.
here="$(cd "$(dirname "$0")" 2>/dev/null && pwd)"
. "$here/box-self.sh" 2>/dev/null || exit 0
store="$(skein_box_store "$root")" || exit 0
vmid="$(skein_box_name)" || exit 0

# Never made here: the launcher makes it, and every other box's is under a read-only cover.
dir="$(skein_box_reports)" || exit 0

# Find the merge-base against the nearest base branch. The branch this box was cloned from comes
# first: skein records it in the checkout's `skein.base` when it clones (`fleet::clone_script`), so a
# repo based on, say, `develop` is measured against `develop` and not against a `main` it also has
# (SKEIN-1283). A box cloned before that was recorded falls through to the usual names.
recorded="$(git -C "$root" config --get skein.base 2>/dev/null || true)"
base=""
for ref in ${recorded:+"origin/$recorded"} origin/main origin/master main master; do
  if git -C "$root" rev-parse --verify -q "$ref" >/dev/null 2>&1; then
    base="$ref"
    break
  fi
done

range=""
if [ -n "$base" ]; then
  mb="$(git -C "$root" merge-base HEAD "$base" 2>/dev/null || true)"
  [ -n "$mb" ] && range="$mb"
fi
[ -n "$range" ] || range="HEAD"

# Shortstat JSON: {"files":N,"ins":N,"del":N}, from merge-base to working tree, so uncommitted
# branch work counts too — used for the fleet badge.
stat_out="$(git -C "$root" diff --shortstat "$range" 2>/dev/null || true)"
files=0; ins=0; del=0
if [ -n "$stat_out" ]; then
  files="$(printf '%s' "$stat_out" | grep -o '[0-9]\+ file' | grep -o '[0-9]\+' || echo 0)"
  ins="$(printf '%s' "$stat_out" | grep -o '[0-9]\+ insertion' | grep -o '[0-9]\+' || echo 0)"
  del="$(printf '%s' "$stat_out" | grep -o '[0-9]\+ deletion' | grep -o '[0-9]\+' || echo 0)"
fi
printf '{"files":%s,"ins":%s,"del":%s}\n' \
  "${files:-0}" "${ins:-0}" "${del:-0}" >"$dir/.diff.tmp" 2>/dev/null \
  && mv "$dir/.diff.tmp" "$dir/diff.json" 2>/dev/null || rm -f "$dir/.diff.tmp" 2>/dev/null

exit 0

#!/bin/sh
# The git load the boot test runs on the share, from the host and the guest at once.
#
#   load.sh commits DIR N     a fresh repository in DIR with N small commits, each of which edits a
#                             file, adds one and renames the one before (renames are what libkrun
#                             #888 lost); prints "<commit count> <tree>"
#   load.sh big SRC DEST N    N files made by mktree.py in SRC, committed there, then cloned to DEST
#                             with a full checkout; prints "<file count> <tree>"
#   load.sh verify DIR COUNT TREE [FILES]
#                             DIR is whole: fsck passes, it has COUNT commits (or FILES files) and
#                             tree TREE, and every file reads back as committed. Prints PASS or FAIL
set -eu
here=$(cd "$(dirname "$0")" && pwd)
export GIT_CONFIG_COUNT=3 GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0='*' \
  GIT_CONFIG_KEY_1=user.email GIT_CONFIG_VALUE_1=ci@skein.invalid \
  GIT_CONFIG_KEY_2=user.name GIT_CONFIG_VALUE_2=skein-ci

case "$1" in
commits)
  d=$2 n=$3
  rm -rf "$d"
  mkdir -p "$d/old"
  cd "$d"
  git init -q -b main .
  i=0
  while [ "$i" -lt "$n" ]; do
    echo "$i $$ $(date +%s%N)" >"f$((i % 7)).txt"
    echo "commit $i" >"new-$i.txt"
    if [ "$i" -gt 0 ]; then git mv "new-$((i - 1)).txt" "old/$((i - 1)).txt"; fi
    git add -A
    git commit -q -m "c$i"
    i=$((i + 1))
  done
  git fsck --full --strict >/dev/null 2>&1
  echo "$(git rev-list --count HEAD) $(git rev-parse 'HEAD^{tree}')"
  ;;
big)
  src=$2 dest=$3 n=$4
  rm -rf "$src" "$dest"
  python3 "$here/mktree.py" "$src" "$n"
  git -C "$src" init -q -b main .
  git -C "$src" add -A
  git -C "$src" commit -q -m big
  git clone -q --no-local "$src" "$dest"
  echo "$(git -C "$dest" ls-files | wc -l) $(git -C "$dest" rev-parse 'HEAD^{tree}')"
  ;;
verify)
  d=$2 count=$3 tree=$4 files=${5:-}
  why=""
  git -C "$d" fsck --full --strict >/dev/null 2>&1 || why="$why fsck"
  [ "$(git -C "$d" rev-parse 'HEAD^{tree}' 2>/dev/null)" = "$tree" ] || why="$why tree"
  if [ -n "$files" ]; then
    [ "$(git -C "$d" ls-files | wc -l)" = "$files" ] || why="$why file-count"
  else
    [ "$(git -C "$d" rev-list --count HEAD 2>/dev/null)" = "$count" ] || why="$why commit-count"
  fi
  # The index's cached stat data is the other side's view, so a refresh re-reads and re-hashes
  # every file: a file that is missing, short or stale shows here.
  git -C "$d" update-index -q --really-refresh >/dev/null 2>&1 || true
  git -C "$d" diff-files --quiet 2>/dev/null || why="$why content"
  [ -z "$(git -C "$d" status --porcelain --untracked-files=all 2>/dev/null)" ] || why="$why status"
  if [ -z "$why" ]; then echo "PASS $d"; else echo "FAIL $d:$why"; fi
  ;;
*)
  echo "load.sh: unknown command $1" >&2
  exit 2
  ;;
esac

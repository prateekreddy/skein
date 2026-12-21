#!/bin/sh
# Build the fleet image for this machine's architecture.
#
#   image/build.sh [OUTPUT_DIR]          # default: image/mkosi.output
#
# Needs root (it runs mkosi under sudo), git, python3 >= 3.9, apt, and Debian's archive keyring on
# the host (`debian-archive-keyring`). Everything else the build runs comes from mkosi's tools
# tree, built from the same Debian snapshot as the image. README.md lists what comes out.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$here/mkosi.output}

# mkosi itself is the one tool not in the tools tree, so it is pinned here: a tag, and the commit
# that tag must name, so a moved tag fails the build instead of changing it.
mkosi_tag=v27.1
mkosi_commit=ecf7f5702bb2052b7a69cab3fe7d37bc3b9ad77b
mkosi_dir=${MKOSI_DIR:-$here/.mkosi}

if [ ! -d "$mkosi_dir/.git" ]; then
  git clone --quiet --depth 1 --branch "$mkosi_tag" https://github.com/systemd/mkosi.git "$mkosi_dir"
fi
have=$(git -C "$mkosi_dir" rev-parse HEAD)
if [ "$have" != "$mkosi_commit" ]; then
  echo "build.sh: $mkosi_dir is at $have, not mkosi $mkosi_tag ($mkosi_commit)" >&2
  exit 1
fi

# A checkout's file modes follow the umask of whoever cloned it, and mkosi copies mkosi.extra (and
# the initrd's, in mkosi.initrd.conf) with
# the modes it finds. Normalised here so that two checkouts build the same bytes. git keeps only
# the executable bit, which this leaves alone.
chmod -R u+rwX,go+rX,go-w "$here/mkosi.extra" "$here/mkosi.initrd.conf"

mkdir -p "$out"
start=$(date +%s)
sudo "$mkosi_dir/bin/mkosi" --directory "$here" --output-directory "$out" --force build
sudo chown -R "$(id -u):$(id -g)" "$out"
echo "build.sh: built in $(( $(date +%s) - start ))s; outputs in $out:" >&2
cat "$out/SHA256SUMS" >&2

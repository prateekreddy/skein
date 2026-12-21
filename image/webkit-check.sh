#!/bin/sh
# Prove a built image runs Playwright's WebKit: headless, and one page load in the iPhone profile.
#
#   image/webkit-check.sh OUTPUT_DIR      # a directory image/build.sh wrote
#
# Unpacks OUTPUT_DIR's root tar, and in it, under systemd-nspawn as `agent`, installs the
# `playwright` package and its WebKit build the way a box does (`npx playwright install webkit`, no
# `install-deps`), then runs image/webkit-check.mjs. Everything WebKit links against has to come from
# the image itself; README.md's "WebKit" says which packages those are and where the list came from.
# Node is not in the image (boxes bring their own), so a pinned, checksummed Node tarball is bound in
# read-only for the run.
#
# Needs root through sudo, systemd-nspawn (`systemd-container`), curl, zstd and network. It changes
# nothing in OUTPUT_DIR. Exit 0 only if WebKit launched, loaded the page in the iPhone profile, and
# no library of its build was missing.
set -eu

out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")" && pwd)

# The Playwright the fleet's own browser tests use (tests/ui/package.json), and a Node it runs on.
playwright=1.62.0
node=v26.15.1
case $(uname -m) in
  aarch64) node_arch=arm64 node_sha=47740c479c839dec174bfffccda8207540211c4d33031759fa168472f2fa6420 ;;
  x86_64) node_arch=x64 node_sha=382e7f8a496c242fcfa2063d23d7904cb5b0629a6cb059e26548f047511e41ae ;;
  *) echo "webkit-check.sh: no Node build named for $(uname -m)" >&2; exit 1 ;;
esac

work=$(mktemp -d)
trap 'sudo rm -rf "$work"' EXIT
mkdir "$work/root" "$work/check"

zstd -dc "$out/skein-fleet.tar.zst" | sudo tar -x -C "$work/root" --numeric-owner --same-permissions \
  --xattrs --xattrs-include='*'

tarball=node-$node-linux-$node_arch.tar.xz
curl -fsSL -o "$work/$tarball" "https://nodejs.org/dist/$node/$tarball"
echo "$node_sha  $work/$tarball" | sha256sum -c --quiet
mkdir "$work/node"
tar -xJ -C "$work/node" --strip-components=1 -f "$work/$tarball"
rm "$work/$tarball"
cp "$here/webkit-check.mjs" "$work/check/"

# --resolv-conf=replace-host: the image's resolv.conf points at systemd-resolved, which nothing runs
# here. The host's network is shared (nspawn's default), so npm and Playwright's CDN are reachable.
sudo systemd-nspawn --quiet --directory="$work/root" --resolv-conf=replace-host \
  --bind-ro="$work/node:/opt/node" --bind-ro="$work/check:/opt/check" \
  --user=agent --chdir=/home/agent \
  --setenv=HOME=/home/agent --setenv=PATH=/opt/node/bin:/usr/local/bin:/usr/bin:/bin \
  --setenv=PLAYWRIGHT_VERSION="$playwright" \
  /bin/sh -euc '
    mkdir pw && cd pw
    npm init -y >/dev/null
    npm install --no-audit --no-fund --loglevel=error "playwright@$PLAYWRIGHT_VERSION"
    npx playwright install webkit
    # Playwright checks the libraries of the files it knows to check at launch; this reads every
    # shared object and executable of the WebKit build, so a library only a plugin or a helper
    # process loads is seen too. ldd says "not a dynamic executable" (on stderr) for the rest. The
    # build carries its own WebKit libraries, which its launch scripts find through
    # LD_LIBRARY_PATH, so every directory of the build that holds a shared object is on it here:
    # what is left missing is what the image must supply.
    build=$(echo "$HOME"/.cache/ms-playwright/webkit-*)
    LD_LIBRARY_PATH=$(find "$build" -name "*.so*" -printf "%h\n" | sort -u | paste -sd:)
    export LD_LIBRARY_PATH
    missing=$(find "$build" -type f \( -name "*.so*" -o -perm -u+x \) \
      -exec ldd {} \; 2>/dev/null | grep "not found" | sort -u || true)
    unset LD_LIBRARY_PATH
    if [ -n "$missing" ]; then
      echo "webkit-check: libraries WebKit links against that the image does not have:" >&2
      echo "$missing" >&2
      exit 1
    fi
    echo "webkit-check: every ELF file of the WebKit build finds every library it links against"
    node /opt/check/webkit-check.mjs
  '

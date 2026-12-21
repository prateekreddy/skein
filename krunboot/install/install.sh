#!/bin/sh
#
# Install skein's fleet on this machine:
#
#   curl -fsSL @RELEASE_URL@/install.sh | sh
#
# This file only fetches `skein-fleet`, the host program, from the same release, checks it against
# the release's SHA256SUMS, and runs `skein-fleet install`, which does the rest and prints every
# command as it runs it. Read skein-fleet first if you would rather run those commands yourself:
# @RELEASE_URL@/skein-fleet. Settings go in the environment of the `sh`, for instance
#
#   curl -fsSL @RELEASE_URL@/install.sh | SKEIN_FLEET_CPUS=4 SKEIN_FLEET_MEMORY_MIB=8192 sh
#
# and skein-fleet's head lists them all.
set -eu
url="${SKEIN_FLEET_RELEASE_URL:-@RELEASE_URL@}"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
run() { printf '+ %s\n' "$*" >&2; "$@"; }
run curl -fsSL -o "$tmp/SHA256SUMS" "$url/SHA256SUMS"
run curl -fsSL -o "$tmp/skein-fleet" "$url/skein-fleet"
grep '  skein-fleet$' "$tmp/SHA256SUMS" > "$tmp/want"
if command -v sha256sum >/dev/null 2>&1; then
    (cd "$tmp" && run sha256sum -c want)
else
    (cd "$tmp" && run shasum -a 256 -c want)
fi
SKEIN_FLEET_RELEASE_URL=$url run sh "$tmp/skein-fleet" install

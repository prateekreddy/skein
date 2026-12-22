#!/bin/sh
#
# Assemble a release of skein's fleet for this machine, ready to serve:
#
#   krunboot/install/release.sh OUT URL VERSION IMAGE_DIR KRUN JAIL [GVPROXY]
#
# OUT gets install.sh (with URL, where OUT will be served from, filled in), skein-fleet,
# skein-fleet-<os>-<arch>.tar.gz and SHA256SUMS over all three. The tarball holds what
# `skein-fleet install` unpacks under releases/VERSION: skein-krun (KRUN), skein-vmmjail (JAIL), the
# image's four boot files from IMAGE_DIR (image/build.sh's output), the AppArmor profiles, the
# hypervisor entitlement, skein-fleet itself and VERSION; on macOS gvproxy (GVPROXY) too.
set -eu
[ $# -ge 6 ] || { sed -n '3,12p' "$0" >&2; exit 2; }
out=$1 url=$2 version=$3 image=$4 krun=$5 jail=$6 gvproxy=${7:-}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
os=$(uname -s | tr '[:upper:]' '[:lower:]')
case $(uname -m) in x86_64 | amd64) arch=x86_64 ;; aarch64 | arm64) arch=aarch64 ;; esac

mkdir -p "$out"
tree=$(mktemp -d)
trap 'rm -rf "$tree"' EXIT
for f in skein-fleet.vmlinuz skein-fleet.initrd skein-fleet.raw skein-fleet.cmdline; do
    cp "$image/$f" "$tree/$f"
done
install -m 0755 "$krun" "$tree/skein-krun"
install -m 0755 "$jail" "$tree/skein-vmmjail"
install -m 0755 "$here/skein-fleet" "$tree/skein-fleet"
[ -z "$gvproxy" ] || install -m 0755 "$gvproxy" "$tree/gvproxy"
mkdir "$tree/apparmor"
cp "$root/vmmjail/apparmor/skein-vmmjail" "$root/krunboot/apparmor/skein-passt" "$tree/apparmor/"
cp "$root/krunboot/macos/entitlements.plist" "$tree/"
printf '%s\n' "$version" > "$tree/VERSION"

name="skein-fleet-$os-$arch.tar.gz"
tar -czf "$out/$name" -C "$tree" .
install -m 0755 "$here/skein-fleet" "$out/skein-fleet"
sed "s|@RELEASE_URL@|$url|g" "$here/install.sh" > "$out/install.sh"
if command -v sha256sum >/dev/null 2>&1; then sum='sha256sum'; else sum='shasum -a 256'; fi
# shellcheck disable=SC2086 # $sum is a command and its flags
(cd "$out" && $sum install.sh skein-fleet "$name" > SHA256SUMS)
ls -l "$out"

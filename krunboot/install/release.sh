#!/bin/sh
#
# Assemble a release of skein's fleet, in two steps, as .github/workflows/fleet-{linux,macos}.yml do:
#
#   krunboot/install/release.sh tarball OUT VERSION IMAGE_DIR KRUN JAIL [GVPROXY]
#   krunboot/install/release.sh finish OUT URL
#
# `tarball` writes OUT/skein-fleet-<os>-<arch>.tar.gz for the machine it runs on: what
# `skein-fleet install` unpacks under releases/VERSION. That is skein-krun (KRUN), skein-vmmjail
# (JAIL), the image's four boot files from IMAGE_DIR (image/build.sh's output, for the same
# architecture), the AppArmor profiles, the hypervisor entitlement, skein-fleet itself and VERSION;
# on macOS gvproxy (GVPROXY) too.
#
# `finish`, once the machines' tarballs are in OUT, adds install.sh (with URL, where OUT will be
# served from, filled in) and skein-fleet, and writes SHA256SUMS over everything in OUT.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
usage() { sed -n '3,15p' "$0" >&2; exit 2; }
if command -v sha256sum >/dev/null 2>&1; then sum='sha256sum'; else sum='shasum -a 256'; fi

case ${1:-} in
tarball)
    [ $# -ge 6 ] || usage
    out=$2 version=$3 image=$4 krun=$5 jail=$6 gvproxy=${7:-}
    os=$(uname -s | tr '[:upper:]' '[:lower:]')
    case $(uname -m) in x86_64 | amd64) arch=x86_64 ;; aarch64 | arm64) arch=aarch64 ;; *) usage ;; esac
    if [ "$os" = darwin ] && [ -z "$gvproxy" ]; then
        echo "release.sh: a macOS release carries gvproxy, its network" >&2
        exit 2
    fi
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
    tar -czf "$out/skein-fleet-$os-$arch.tar.gz" -C "$tree" .
    ls -l "$out"
    ;;
finish)
    [ $# -eq 3 ] || usage
    out=$2 url=$3
    install -m 0755 "$here/skein-fleet" "$out/skein-fleet"
    sed "s|@RELEASE_URL@|$url|g" "$here/install.sh" > "$out/install.sh"
    # shellcheck disable=SC2086 # $sum is a command and its flags
    (cd "$out" && rm -f SHA256SUMS && $sum install.sh skein-fleet skein-fleet-*.tar.gz > SHA256SUMS)
    cat "$out/SHA256SUMS"
    ;;
*) usage ;;
esac

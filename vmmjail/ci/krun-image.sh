#!/bin/sh
# Build the VMM the jail is tested with, and lay it out as a jail image in OUT: `/vmm`, and every
# library it loads (libkrunfw, which libkrun opens by name at boot, included) at the path the loader
# looks for it. Runs inside a Fedora container, as `vmmjail.yml`'s KVM step starts it, because Fedora
# packages libkrun and libkrunfw current and Ubuntu 24.04 packages neither; the image carries its
# own C library, so the host's never meets it.
#
#   krun-image.sh SRC_DIR OUT_DIR
set -eu
src=$1
out=$2
dnf -q -y install gcc libkrun-devel libkrunfw >/dev/null
rpm -q libkrun libkrunfw | tee "$out.versions"
gcc -O2 -Wall -Werror -o /tmp/vmm "$src/krun-vmm.c" -lkrun
mkdir -p "$out"
install -m 0755 /tmp/vmm "$out/vmm"
copy() {
  mkdir -p "$out$(dirname "$1")"
  cp -L "$1" "$out$1"
}
for lib in $(ldd /tmp/vmm | grep -o '/[^ ]*'); do copy "$lib"; done
# Opened with dlopen, so ldd does not list it.
for fw in /usr/lib64/libkrunfw.so*; do
  copy "$fw"
  for lib in $(ldd "$fw" | grep -o '/[^ ]*'); do copy "$lib"; done
done
chmod -R a+rX "$out"

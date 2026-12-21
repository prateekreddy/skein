#!/bin/sh
# Prove that what a fleet installs is kept across boots, and what an image update does with it.
#
#   image/persist-check.sh OUTPUT_DIR      # a directory image/build.sh wrote
#
# Unpacks OUTPUT_DIR's root tar and makes a `skein-root` volume (an ext4 file in a loop device, as
# the launcher makes the real one). Each "boot" runs the initrd's own root-overlay over the root, as
# skein-root.service does, and then runs commands in it under systemd-nspawn with the volume at
# /run/skein-root, where the switch to the root leaves it.
#
#   boot 1, image A   install `hello`; the volume's list says `hello`
#   boot 2, image A   `hello` is still installed, and nothing is waiting to be installed again
#   boot 3, image B   an update: the new image's files are there, `hello` is not, and a re-apply
#                     is waiting; /usr/lib/skein/reapply installs it again
#   boot 4, image B   `hello` is still installed; removing it takes it off the list
#
# Image B is image A with one file added beside it, and its own skein.image= value. The image's
# files are checked unchanged at the end. What this does not run is the initrd itself; it checks the
# initrd carries the unit and the script, and krunboot.yml boots the initrd under KVM (README.md).
#
# Needs root through sudo, systemd-nspawn, zstd, cpio, mkfs.ext4 (run through the image's own skein-mkfs) and network (apt reaches Debian).
set -eu

out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
overlay=$here/mkosi.initrd.conf/mkosi.extra/usr/lib/skein/root-overlay

fail() { echo "persist-check: FAIL: $*" >&2; exit 1; }

image_a=$(sed -n 's/.* skein\.image=\([0-9a-f]\{64\}\)\( .*\)\{0,1\}$/\1/p' "$out/skein-fleet.cmdline")
[ -n "$image_a" ] || fail "skein-fleet.cmdline names no skein.image=: $(cat "$out/skein-fleet.cmdline")"
image_b=$(printf '%s updated' "$image_a" | sha256sum | cut -d' ' -f1)

# The initrd carries the unit, its enabling link and the script it runs.
listing=$(zstd -dcf "$out/skein-fleet.initrd" 2>/dev/null | cpio -t 2>/dev/null || true)
for f in usr/lib/systemd/system/skein-root.service \
         usr/lib/systemd/system/initrd-root-fs.target.wants/skein-root.service \
         usr/lib/skein/root-overlay usr/sbin/mkfs.ext4 usr/sbin/blkid; do
  echo "$listing" | grep -qx "$f" || fail "the initrd has no $f"
done
echo "persist-check: the initrd carries skein-root.service, its link, root-overlay, mkfs.ext4 and blkid"

work=$(mktemp -d)
cleanup() {
  for m in "$work/b" "$work/a" "$work/vol"; do
    while mountpoint -q "$m" 2>/dev/null; do sudo umount "$m" || break; done
  done
  sudo rm -rf "$work"
}
trap cleanup EXIT
mkdir "$work/a" "$work/b" "$work/b-extra" "$work/vol"

zstd -dc "$out/skein-fleet.tar.zst" | sudo tar -x -C "$work/a" --numeric-owner --same-permissions \
  --xattrs --xattrs-include='*'
[ -s "$work/a/usr/lib/skein/image-packages" ] || fail "the image has no /usr/lib/skein/image-packages"
! grep -qx hello "$work/a/usr/lib/skein/image-packages" || fail "the image already has hello"
before=$(sudo find "$work/a" -xdev -printf '%p %s %m %T@\n' | LC_ALL=C sort | sha256sum)

truncate -s 2G "$work/vol.img"
sh "$work/a/usr/lib/skein/skein-mkfs" skein-root "$work/vol.img"
sudo mount -o loop "$work/vol.img" "$work/vol"

# Image B: image A's tree with a file of its own on top, read-only, as a new image would be.
echo "image b" > "$work/b-extra/skein-image-b"
sudo mount -t overlay skein-image-b -o "lowerdir=$work/b-extra:$work/a" "$work/b"

boot() { # <root> <image>: what skein-root.service does, over that root
  sudo env SKEIN_SYSROOT="$1" SKEIN_RUN="$work/vol" SKEIN_IMAGE="$2" sh "$overlay"
}
shutdown() { sudo umount "$1"; }
run() { # <root> <script>: as root in the booted root, after the boot's own tmpfiles
  sudo systemd-nspawn --quiet --directory="$1" --resolv-conf=replace-host \
    --bind="$work/vol:/run/skein-root" \
    /bin/sh -euc "systemd-tmpfiles --create /etc/tmpfiles.d/skein.conf; export DEBIAN_FRONTEND=noninteractive; $2"
}

echo "persist-check: boot 1, image A: install hello"
boot "$work/a" "$image_a"
run "$work/a" '
  apt-get update -qq
  apt-get install -y -qq hello >/dev/null
  hello >/dev/null
  test "$(cat /run/skein-root/packages)" = hello || { echo "the list is: $(cat /run/skein-root/packages)"; exit 1; }
' || fail "boot 1: hello did not install, or the volume's list is not exactly hello"
shutdown "$work/a"

echo "persist-check: boot 2, image A: hello is still there"
boot "$work/a" "$image_a"
run "$work/a" '
  hello >/dev/null
  dpkg-query -W -f="\${db:Status-Abbrev}" hello | grep -q "^ii"
  test ! -e /run/skein-root/reapply
' || fail "boot 2: hello did not outlive the boot, or a re-apply is pending on the same image"
shutdown "$work/a"
[ ! -e "$work/a/usr/bin/hello" ] || fail "hello was written into the image itself"

echo "persist-check: boot 3, image B: an update, and the re-apply"
boot "$work/b" "$image_b"
run "$work/b" '
  test -f /skein-image-b
  if command -v hello >/dev/null; then echo "hello is on the new image before any re-apply"; exit 1; fi
  test -e /run/skein-root/reapply
  /usr/lib/skein/reapply
  hello >/dev/null
  test ! -e /run/skein-root/reapply
  test "$(cat /run/skein-root/packages)" = hello
' || fail "boot 3: the update did not start a new layer, or the re-apply did not install hello again"
shutdown "$work/b"

echo "persist-check: boot 4, image B: hello is still there, and a removal leaves the list"
boot "$work/b" "$image_b"
run "$work/b" '
  hello >/dev/null
  test ! -e /run/skein-root/reapply
  apt-get remove -y -qq hello >/dev/null
  test ! -s /run/skein-root/packages
' || fail "boot 4: hello did not outlive the boot, or removing it left it on the list"
shutdown "$work/b"
sudo umount "$work/b"

after=$(sudo find "$work/a" -xdev -printf '%p %s %m %T@\n' | LC_ALL=C sort | sha256sum)
[ "$before" = "$after" ] || fail "the image's own tree changed"
echo "persist-check: PASS"

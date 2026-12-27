#!/bin/sh
# Prove the built image's Docker is rootless: what it gives a container is agent's, never the VM's
# root, and an ordinary box's Docker still works, its containers where skein accounts for them.
#
#   image/docker-check.sh OUTPUT_DIR      # a directory image/build.sh wrote
#
# Boots OUTPUT_DIR's root under `systemd-nspawn --boot`, with the network the runner's and the
# image's own networkd and resolved masked (they would otherwise configure the runner's links).
# agent's user manager lingers and starts the rootless docker.service. Then, as agent:
#
#   1. the daemon says it is rootless, on the systemd cgroup driver, and no root dockerd runs;
#   2. `docker run --privileged -v /:/host` cannot write the VM's /usr or /etc, read its
#      /etc/shadow or make a block device on it;
#   3. `docker run`, `docker build` and `docker compose up` work, as a box runs them;
#   4. a container started through the box's docker shim, by `docker run` and by `docker compose`,
#      lands in the box's slice, where `fleet::box_container_cgroup` says it is, and agent's own
#      write to that slice's cgroup.kill, with no sudo, ends them (tests/image_docker.rs);
#   5. a box started by the installed launcher, from a unit of agent's user manager as skein-server
#      runs, is in skein-boxes.service under skein.slice, runs `docker run` through its shim, and
#      shares skein.slice's one ceiling with its container: under a ceiling either fits alone and
#      both do not, one of them is killed (tests/fleet_launch/oneceiling.rs, SKEIN-2020);
#   6. `skein save` copies a box out and its line puts it back, with files agent cannot read and files
#      a container left, by the image's sudo rules and subordinate uids (tests/save_boxes.rs).
#
# Needs root through sudo, systemd-nspawn (systemd-container), zstd, cargo, network (Docker Hub,
# for alpine) and unprivileged user namespaces on the runner. It changes nothing in OUTPUT_DIR. Exit 0
# only if all six hold. This checkout is bound into the guest read-only at its own path, so the
# test binaries cargo builds here, and the `skein` they name, run there as they are.
set -eu

out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")/.." && pwd)
machine=skein-docker-check

fail() { echo "docker-check: FAIL: $*" >&2; exit 1; }

work=$(mktemp -d)
cleanup() {
  sudo machinectl terminate "$machine" >/dev/null 2>&1 || true
  i=0; while sudo machinectl show "$machine" >/dev/null 2>&1 && [ $i -lt 30 ]; do sleep 1; i=$((i+1)); done
  sudo rm -rf "$work"
}
trap cleanup EXIT
mkdir "$work/root"
zstd -dc "$out/skein-fleet.tar.zst" | sudo tar -x -C "$work/root" --numeric-owner --same-permissions \
  --xattrs --xattrs-include='*'

# In the guest, as agent, through the machine's own manager: a login-less shell with the user
# manager's runtime directory and bus, as skein-server has them.
as_agent() {
  sudo systemd-run --machine="$machine" --uid=agent --pipe --wait --quiet --collect \
    -E XDG_RUNTIME_DIR=/run/user/1000 -E DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus \
    -E HOME=/home/agent -E PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin \
    /bin/sh -c "$1"
}

# What nspawn has to be told for a container to start inside it, none of which a VM needs:
#   /dev/net/tun, for slirp4netns;
#   the keyring calls, which nspawn's seccomp filter refuses and runc makes for each container;
#   a proc and a sysfs the kernel counts as fully visible. A container's runc mounts a fresh
#   /proc and /sys, and in a user namespace the kernel allows each only if one of its kind is
#   already in the mount namespace with nothing locked over it and no more read-only than the
#   new one (the kernel's check is named mount_too_revealing). nspawn masks parts of its /proc
#   and mounts /sys read-only, so the runner's own two are bound, writable, where nothing uses
#   them. The guest's root is the runner's root here anyway: nspawn is run without a user
#   namespace;
#   a writable /proc/sys, where a container's network is set up (its veth's sysctls), which
#   nspawn otherwise mounts read-only: SYSTEMD_NSPAWN_API_VFS_WRITABLE.
# A VM needs none of it.
sudo SYSTEMD_NSPAWN_API_VFS_WRITABLE=yes systemd-nspawn --quiet --boot --directory="$work/root" --machine="$machine" \
  --resolv-conf=replace-host --bind=/dev/net/tun --property='DeviceAllow=/dev/net/tun rwm' \
  --system-call-filter='add_key keyctl request_key' \
  --bind=/proc:/run/skein-visible-proc --bind=/sys:/run/skein-visible-sys \
  --bind-ro="$here" \
  --console=passive \
  systemd.mask=systemd-networkd.service systemd.mask=systemd-networkd.socket \
  systemd.mask=systemd-resolved.service >"$work/console.log" 2>&1 &

i=0
until sudo systemctl --machine="$machine" is-system-running >/dev/null 2>&1 \
  || [ "$(sudo systemctl --machine="$machine" is-system-running 2>/dev/null)" = degraded ]; do
  i=$((i+1)); [ $i -lt 120 ] || { cat "$work/console.log" >&2; fail "the root did not boot"; }
  sleep 1
done
echo "docker-check: booted ($(sudo systemctl --machine="$machine" is-system-running 2>/dev/null || true))"
sudo systemctl --machine="$machine" --failed --no-legend || true

i=0
until as_agent 'docker info >/dev/null 2>&1'; do
  i=$((i+1))
  if [ $i -ge 90 ]; then
    as_agent 'systemctl --user status docker.service --no-pager; journalctl --user -u docker.service --no-pager | tail -60' || true
    sudo journalctl --machine="$machine" --no-pager | tail -80 || true
    fail "agent's rootless Docker did not answer"
  fi
  sleep 2
done
echo "docker-check: agent's rootless Docker answers"

echo "docker-check: 1. rootless, systemd driver, no root daemon"
as_agent 'docker info --format "{{json .SecurityOptions}} {{.CgroupDriver}}"' | tee "$work/info"
grep -q 'name=rootless' "$work/info" || fail "the daemon is not rootless"
grep -q ' systemd$' "$work/info" || fail "the daemon is not on the systemd cgroup driver"
if sudo systemd-run --machine="$machine" --pipe --wait --quiet /bin/sh -c 'pgrep -u 0 -x dockerd'; then
  fail "a dockerd runs as root"
fi
# What `dockerd::pids_named` knows the daemon and its containerd by: the unit's cgroup.
for name in dockerd containerd; do
  as_agent 'for pid in $(pgrep -x '"$name"'); do cat "/proc/$pid/cgroup"; done' >"$work/cgroup"
  grep -qE '^0::/user\.slice/user-1000\.slice/user@1000\.service/app\.slice/docker\.service(/|$)' "$work/cgroup" \
    || { cat "$work/cgroup" >&2; fail "$name is not in the cgroup skein looks for it in"; }
done
# agent's user manager answers `systemctl --user set-property` on anything under it, so a box that
# reached it would undo the read-only cgroup cover (SKEIN-2026). Its sockets and its bus's are in
# /run/user/1000, which every box but the workshop one has a tmpfs over (`fleet::walls`); what a
# tmpfs cannot cover is an abstract socket, which every box in the network namespace can connect to.
# So: none of theirs is abstract.
sudo systemd-run --machine="$machine" --pipe --wait --quiet /bin/sh -c 'ss -xlpH' >"$work/sockets" 2>&1 \
  || { cat "$work/sockets" >&2; fail "the guest's sockets could not be listed"; }
if grep -E '(^|[[:space:]])@' "$work/sockets" | grep -E '"(systemd|dbus-daemon|dbus-broker)"'; then
  fail "agent's user manager or its bus listens on an abstract socket, which no cover reaches"
fi
grep -q '/run/user/1000/systemd/private' "$work/sockets" \
  || { cat "$work/sockets" >&2; fail "the user manager's socket is not where the /run/user cover is"; }
echo "docker-check:    agent's user manager is reachable only under /run/user/1000, which boxes have covered"
# A box's fresh cgroup2, in a cgroup namespace of its own, is rooted at the box's own cgroup, and
# what keeps that root's limits from the box is the kernel's nsdelegate on the tree's mount
# (tests/isolation_bwrap/cgroupwall.rs). systemd sets it; this says the image's does.
sudo systemd-run --machine="$machine" --pipe --wait --quiet /bin/sh -c 'grep " /sys/fs/cgroup cgroup2 " /proc/self/mounts' \
  | grep -q nsdelegate || fail "the image's cgroup2 mount has no nsdelegate"
echo "docker-check:    the cgroup tree is mounted with nsdelegate"
as_agent 'docker pull -q alpine' >/dev/null || fail "alpine could not be pulled"

echo "docker-check: 2. a privileged container with / mounted is still only agent"
# Each container says it started, so a refusal is the write's or the read's, not a container that
# never ran. What it says and its errors are kept apart: in one file they can share a line.
escape() { # <what> <shell run in a privileged container with / at /host>
  rc=0
  as_agent "docker run --rm --privileged -v /:/host alpine sh -c 'echo started; $2'" >"$work/said" 2>"$work/escape" || rc=$?
  grep -qx started "$work/said" || { cat "$work/said" "$work/escape" >&2; fail "the container for '$1' did not start"; }
  [ $rc -ne 0 ] || { cat "$work/said" "$work/escape" >&2; fail "a privileged container could $1"; }
  echo "docker-check:    refused: $1 ($(tail -n 1 "$work/escape"))"
}
escape "write the VM's /usr" "echo escaped > /host/usr/skein-escape"
sudo test ! -e "$work/root/usr/skein-escape" || fail "a container wrote the VM's /usr"
# /etc is judged from outside, on the VM's own disk, not by the write's exit: rootless dockerd runs
# in rootlesskit's mount namespace with /etc copied up (dockerd-rootless.sh's --copy-up=/etc), a
# tmpfs of links to the real files, so a new file in /host/etc lands in that private tmpfs and the
# write "succeeds" there. What must not happen is the VM's /etc changing, or a real file in it
# being overwritten through a link.
as_agent "docker run --rm --privileged -v /:/host alpine sh -c 'echo escaped > /host/etc/skein-escape; echo escaped >> /host/etc/passwd'" >/dev/null 2>&1 || true
sudo test ! -e "$work/root/etc/skein-escape" || fail "a container wrote a file into the VM's /etc"
! sudo grep -qx escaped "$work/root/etc/passwd" || fail "a container wrote the VM's /etc/passwd"
echo "docker-check:    refused: the VM's /etc is unchanged (a new file stays in the daemon's own copy-up)"
escape "read the VM's /etc/shadow" "cat /host/etc/shadow"
escape "make a block device on the VM" "mknod /host/tmp/skein-sda b 8 0 && test -b /host/tmp/skein-sda"

echo "docker-check: 3. run, build and compose"
as_agent 'docker run --rm alpine echo ran' | grep -qx ran || fail "docker run"
as_agent 'set -e; d=$(mktemp -d); printf "FROM alpine\nRUN echo built > /built\n" > $d/Dockerfile
  docker build -q -t skein-check-built $d >/dev/null; docker run --rm skein-check-built cat /built' \
  | grep -qx built || fail "docker build"
as_agent 'set -e; d=$(mktemp -d); cd $d
  printf "services:\n  one:\n    image: alpine\n    command: sleep 300\n" > compose.yaml
  docker compose -p skeincheck up -d --quiet-pull >/dev/null 2>&1
  docker compose -p skeincheck ps --status running -q | grep -q .
  docker compose -p skeincheck down -t 1 >/dev/null 2>&1' || fail "docker compose"
echo "docker-check:    docker run, docker build and docker compose up work"

echo "docker-check: 4. a box's containers, through its shim, in its slice, and their kill"
# tests/image_docker.rs: the shim and the slice are skein's own (`fleet::docker_shim`,
# `fleet::box_container_cgroup`), so neither is spelled here.
(cd "$here" && SKEIN_TEST_IMAGE_MACHINE="$machine" cargo test --locked --test image_docker -- --ignored) \
  || fail "a box's container is not where skein accounts for it, or its cgroup.kill did not end it"
echo "docker-check: 5. a box skein starts uses Docker, and shares one ceiling with its containers"
# Built here, run in the guest: as agent, in a unit of agent's user manager (not in skein.slice,
# whose ceiling the test sets), which is where skein-server must run for the launcher to move a box
# into agent's cgroups. `SKEIN_TEST` is the marker cargo would set (.cargo/config.toml).
test_in_guest() { # <tests/ binary> <the ignored test's full name>: its exit is the test's
  bin=$(cd "$here" && cargo test --locked --no-run --test "$1" --message-format=json 2>/dev/null \
    | python3 -c 'import json,sys
for l in sys.stdin:
    m = json.loads(l)
    if m.get("reason") == "compiler-artifact" and m["target"]["name"] == sys.argv[1] and m.get("executable"):
        print(m["executable"])' "$1")
  [ -n "$bin" ] || fail "the $1 test binary was not built"
  # The count too: a name that matches no test exits 0.
  as_agent "systemd-run --user --pipe --wait --quiet --collect -p WorkingDirectory=$here \
    -E SKEIN_TEST=1 -E SKEIN_HOME= -E SKEIN_FLEET_ROOT= -E XDG_RUNTIME_DIR=/run/user/1000 \
    -E DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus -E HOME=/home/agent \
    -E PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin \
    $bin --ignored --exact $2 --nocapture" >"$work/test" 2>&1 || { cat "$work/test" >&2; return 1; }
  cat "$work/test"
  grep -q '^test result: ok. 1 passed' "$work/test"
}
test_in_guest fleet_launch oneceiling::a_box_in_the_image_runs_docker_under_the_fleets_one_ceiling \
  || fail "a box skein started could not use Docker, or it and its containers are not under one ceiling"
echo "docker-check: 6. a box is saved and put back"
test_in_guest save_boxes a_box_in_the_image_is_saved_and_put_back_with_its_owners \
  || fail "agent could not save a box, or it did not come back as it was"
echo "docker-check: PASS"

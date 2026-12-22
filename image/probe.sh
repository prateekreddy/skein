#!/bin/sh
# Run as root inside a booted fleet image (an Incus container, an nspawn boot, or the VM) to check
# that it can do what a fleet needs. Prints one PASS or FAIL line per check and exits non-zero if
# any failed. Needs no network: the container it runs is built here from a static binary.
#
#   incus exec <instance> -- sh -s < image/probe.sh
set -u
failed=0
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; failed=1; }

# ---- dockerd runs a container, rootless ----------------------------------------------------------
# agent's user manager supervises a rootless dockerd (image/README.md, "Docker"), so it is asked
# as agent. A static hello world compiled with the image's own C compiler is imported as an image
# and run, so the check needs no registry. The daemon must say it is rootless: a root one is the
# thing SKEIN-2016 took away.
as_agent() { runuser -u agent -- env XDG_RUNTIME_DIR=/run/user/1000 HOME=/home/agent "$@"; }
i=0
until as_agent systemctl --user is-active --quiet docker.service && as_agent docker info >/dev/null 2>&1; do
  i=$((i + 1)); [ $i -ge 30 ] && break; sleep 2
done
if as_agent systemctl --user is-active --quiet docker.service; then
  work=$(mktemp -d)
  printf '#include <stdio.h>\nint main(void){puts("hello from a container");return 0;}\n' > "$work/hello.c"
  if ! as_agent docker info --format '{{json .SecurityOptions}}' 2>&1 | grep -q name=rootless; then
    fail "dockerd runs a container: the daemon is not rootless"
  elif cc -static -O2 -o "$work/hello" "$work/hello.c" 2>"$work/cc.log"; then
    out=$(tar -C "$work" -cf - hello | as_agent docker import - skein-probe:hello >/dev/null 2>&1 &&
      as_agent docker run --rm skein-probe:hello /hello 2>&1)
    as_agent docker rmi -f skein-probe:hello >/dev/null 2>&1
    [ "$out" = "hello from a container" ] && pass "dockerd runs a container, rootless" ||
      fail "dockerd runs a container: $out"
  else
    fail "dockerd runs a container: cc -static failed: $(tail -n 3 "$work/cc.log")"
  fi
  rm -rf "$work"
else
  fail "dockerd runs a container: agent's docker.service is $(as_agent systemctl --user is-active docker.service)"
fi

# ---- bwrap works as uid 1000 --------------------------------------------------------------------
# The namespaces a box is made of, with a fresh /proc: the mount sysbox refused.
if out=$(runuser -u agent -- bwrap --unshare-all --share-net --die-with-parent \
  --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp -- sh -c 'echo "$(id -u) $$"' 2>&1); then
  # Inside its own PID namespace the shell is pid 1 or 2, and it is still uid 1000.
  case "$out" in
    "1000 1" | "1000 2") pass "bwrap works as uid 1000 ($out)" ;;
    *) fail "bwrap works as uid 1000: unexpected '$out'" ;;
  esac
else
  fail "bwrap works as uid 1000: $out"
fi

# ---- Landlock ABI >= 6 --------------------------------------------------------------------------
# landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION) returns the ABI; 444 is its
# syscall number on every architecture Linux gives one to.
abi=$(python3 -c 'import ctypes; print(ctypes.CDLL(None, use_errno=True).syscall(444, None, 0, 1))')
if [ "$abi" -ge 6 ] 2>/dev/null; then pass "Landlock ABI $abi (>= 6)"; else fail "Landlock ABI is $abi, need >= 6"; fi

# ---- cgroup v2 is writable ----------------------------------------------------------------------
fs=$(stat -fc %T /sys/fs/cgroup)
if [ "$fs" != cgroup2fs ]; then
  fail "cgroup v2: /sys/fs/cgroup is $fs"
elif mkdir /sys/fs/cgroup/skein-probe 2>/dev/null &&
  echo 67108864 > /sys/fs/cgroup/skein-probe/memory.max 2>/dev/null &&
  echo 32 > /sys/fs/cgroup/skein-probe/pids.max 2>/dev/null; then
  rmdir /sys/fs/cgroup/skein-probe
  pass "cgroup v2 is writable (made a child with memory.max and pids.max)"
else
  rmdir /sys/fs/cgroup/skein-probe 2>/dev/null
  fail "cgroup v2 is mounted but a child cgroup with memory and pids limits could not be made"
fi

exit $failed

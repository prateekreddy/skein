#!/bin/sh
# Prove the built image's sudo lets `agent` run what skein runs as root, and nothing else.
#
#   image/sudoers-check.sh OUTPUT_DIR      # a directory image/build.sh wrote
#
# Unpacks OUTPUT_DIR's root tar, checks its sudoers with its own visudo, and then, under
# systemd-nspawn as `agent`:
#
#   1. every command skein runs through `sudo -n` in a fleet (README.md, "sudo") is admitted by the
#      policy: `sudo -n -l <argv>`, the same match sudo makes before it runs one;
#   2. a cgroup's life as skein lives it (mkdir, the writes, cgroup.kill, the destroy script's
#      rmdir), a SIGKILL, and an apt install really run through sudo and do what they say;
#   3. commands beside those are refused: `id`, a shell, a write outside /sys/fs/cgroup/skein, a
#      climb out of it, a value that is a command, an apt option or a local .deb, an OOM score
#      other than the shield's, and the uses left out on purpose (python3, npm, dockerd, ln);
#   4. agent's listing names no rule that admits ALL, and agent is not in the `sudo` group.
#
# Needs root through sudo, systemd-nspawn, zstd and network (apt reaches Debian). It changes
# nothing in OUTPUT_DIR. Exit 0 only if all four hold.
set -eu

out=$(cd "$1" && pwd)

fail() { echo "sudoers-check: FAIL: $*" >&2; exit 1; }

work=$(mktemp -d)
trap 'sudo rm -rf "$work"' EXIT
mkdir "$work/root" "$work/check"
zstd -dc "$out/skein-fleet.tar.zst" | sudo tar -x -C "$work/root" --numeric-owner --same-permissions \
  --xattrs --xattrs-include='*'

sudo chroot "$work/root" visudo -c || fail "visudo refuses the image's sudoers"

cat > "$work/check/uses.sh" <<'EOF'
set -u
bad=0
cg=/sys/fs/cgroup/skein
allowed() {
  if sudo -n -l "$@" >/dev/null 2>&1; then echo "  allowed: $*"; else echo "NOT ALLOWED: $*"; bad=1; fi
}
refused() {
  if sudo -n -l "$@" >/dev/null 2>&1; then echo "NOT REFUSED: $*"; bad=1; else echo "  refused: $*"; fi
}
ran() { # <what> <command...>: the command, through sudo for real, must succeed
  what=$1; shift
  if "$@"; then echo "  ran: $what"; else echo "DID NOT RUN: $what"; bad=1; fi
}

echo "sudoers-check: what skein runs is admitted"
# src/fleet/boxcgroup.rs, in the launcher's words: a box's cgroup, its leaf, the shared ceilings
allowed mkdir -p "$cg"
allowed mkdir -p "$cg/containers"
allowed mkdir -p "$cg/web-main"
allowed mkdir -p "$cg/web-main/box"
allowed sh -c 'echo "+memory +pids +cpu" > "$1/cgroup.subtree_control"' _ "$cg/containers"
allowed sh -c 'echo "+memory +pids" > '"$cg"'/cgroup.subtree_control'
allowed sh -c 'echo "$1" > "$2"' _ 512M "$cg/web-main/memory.min"
allowed sh -c 'echo "$1" > "$2"' _ 50 "$cg/containers/cpu.weight"
allowed sh -c 'echo "$1" > "$2"' _ max "$cg/memory.high"
allowed sh -c 'echo "$1" > "$2"' _ 4096M "$cg/containers/memory.max"
allowed sh -c 'echo "$1" > "$2"' _ 512 "$cg/web-main/pids.max"
allowed sh -c 'echo "+$1" > "$2/cgroup.subtree_control"' _ cpu "$cg/web-main"
allowed sh -c 'echo "$1" > "$2/cpu.weight"' _ 50 "$cg/web-main/box"
allowed sh -c 'echo "$1" > "$2/memory.min"' _ max "$cg/web-main/box"
allowed sh -c 'echo $1 > "$2"' _ 4242 "$cg/web-main/box/cgroup.procs"
# src/place/argv.rs: a crossing joins the box's cgroup
allowed sh -c 'echo "$1" > "$2"' _ 4242 "$cg/web-main/box/cgroup.procs"
# src/fleet/limits.rs: `apply_box_limits` (value on stdin) and `box_cgroup_kill`;
# src/fleet/containers.rs: the containers' cgroup.kill
allowed tee "$cg/web-main/memory.max"
allowed sh -c 'echo 1 > "$1"' _ "$cg/web-main/cgroup.kill"
allowed sh -c 'echo 1 > "$1"' _ "$cg/containers/web-main/cgroup.kill"
# src/sandbox.rs: `destroy_script`
allowed sh -c 'for c in "$1"/*/; do [ -d "$c" ] && rmdir "$c"; done; rmdir "$1"' _ "$cg/web-main"
allowed rmdir "$cg/containers/web-main"
# src/fleet/unowned.rs: `real_rmdir`; src/jobs/cgroup.rs: `Kernel`
allowed rmdir "$cg/old-box"
allowed mkdir -- "$cg/web-main/job-j-1"
allowed rmdir -- "$cg/web-main/job-j-1"
allowed sh -c "printf '%s\\n' \"\$1\" > \"\$2\"" _ 200 "$cg/web-main/job-j-1/cpu.weight"
allowed sh -c "printf '%s\\n' \"\$1\" > \"\$2\"" _ max "$cg/web-main/job-j-1/memory.min"
allowed sh -c "printf '%s\\n' \"\$1\" > \"\$2\"" _ "200000 100000" "$cg/web-main/job-j-1/cpu.max"
allowed sh -c "printf '%s\\n' \"\$1\" > \"\$2\"" _ "max 100000" "$cg/web-main/job-j-1/cpu.max"
allowed sh -c "printf '%s\\n' \"\$1\" > \"\$2\"" _ 1 "$cg/web-main/job-j-1/cgroup.kill"
# src/jobs.rs: `kill_pid`
allowed kill -KILL -- 4242
# src/dockerd.rs: `shield`, for rootless dockerd and containerd
allowed sh -c 'echo -500 > /proc/4242/oom_score_adj'
# src/package-install.sh, and its copy in bootstrap.sh
allowed fuser /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock
allowed apt-get update -qq
allowed dpkg --configure -a
allowed apt-get install -y -qq tmux
allowed apt-get install -y -qq libnss3 g++ build-essential python3.13
# src/fleet/quota.rs: `limit` (the rule in skein-quota)
allowed setquota -P 1001 0 1048576 0 0 /boxes

echo "sudoers-check: and runs"
ran "mkdir -p $cg/check" sudo -n mkdir -p "$cg/check"
ran "mkdir -- $cg/check/job-x" sudo -n mkdir -- "$cg/check/job-x"
ran "echo \"\$1\" > \"\$2\"" sudo -n sh -c 'echo "$1" > "$2"' _ 5 "$cg/check/cgroup.max.descendants"
[ "$(cat "$cg/check/cgroup.max.descendants")" = 5 ] || { echo "the write did not land"; bad=1; }
ran "printf | tee" sh -c "printf '%s\\n' 7 | sudo -n tee $cg/check/cgroup.max.descendants >/dev/null"
[ "$(cat "$cg/check/cgroup.max.descendants")" = 7 ] || { echo "tee did not land"; bad=1; }
ran "printf '%s\\n' (in cgroupfs)" sudo -n sh -c "printf '%s\\n' \"\$1\" > \"\$2\"" _ 9 "$cg/check/cgroup.max.descendants"
[ "$(cat "$cg/check/cgroup.max.descendants")" = 9 ] || { echo "printf did not land"; bad=1; }
ran "echo 1 > cgroup.kill" sudo -n sh -c 'echo 1 > "$1"' _ "$cg/check/cgroup.kill"
ran "the destroy script" sudo -n sh -c 'for c in "$1"/*/; do [ -d "$c" ] && rmdir "$c"; done; rmdir "$1"' _ "$cg/check"
[ ! -e "$cg/check" ] || { echo "the destroy script left $cg/check"; bad=1; }
sleep 300 & pid=$!
ran "kill -KILL -- $pid" sudo -n kill -KILL -- "$pid"
wait "$pid" 2>/dev/null; [ $? -eq 137 ] || { echo "the sleep was not killed"; bad=1; }
ran "apt-get update -qq" sudo -n apt-get update -qq
ran "dpkg --configure -a" sudo -n dpkg --configure -a
ran "apt-get install -y -qq hello" sudo -n apt-get install -y -qq hello
hello >/dev/null || { echo "hello is not installed"; bad=1; }

echo "sudoers-check: and nothing beside it"
refused id
refused sh -c id
refused bash -c 'echo "$1" > "$2"' _ 5 "$cg/check/pids.max"
refused sh -c 'echo "$1" > "$2"' _ x /etc/shadow
refused sh -c 'echo "$1" > "$2"' _ x "$cg/../../../../etc/shadow"
refused sh -c 'echo "$1" > "$2"' _ x "$cg/.."
refused sh -c 'echo "$1" > "$2"' _ '$(id)' "$cg/web-main/memory.max"
refused sh -c 'echo "$1" > "$2"' _ 'x y' "$cg/web-main/memory.max"
refused sh -c 'echo "$1" > "$2"; id' _ x "$cg/web-main/memory.max"
refused sh -c 'echo 1 > "$1"' _ /proc/sysrq-trigger
refused sh -c 'echo -1000 > /proc/4242/oom_score_adj'
refused sh -c 'echo -500 > /proc/4242/oom_score_adj; id'
refused sh -c 'echo -500 > /proc/self/../../etc/x'
refused sh -c "printf '%s\\n' \"\$1\" > \"\$2\"" _ "1 2 3" "$cg/web-main/job-j-1/cpu.max"
refused mkdir -p /etc/skein
refused mkdir -p "$cg/../../../etc/skein"
refused rmdir /etc
refused tee /etc/sudoers.d/skein
refused tee "$cg/web-main/memory.max" /etc/shadow
refused apt-get install -y -qq ./evil.deb
refused apt-get install -y -qq /tmp/evil.deb
refused apt-get install -y -qq -o APT::Update::Pre-Invoke::=id hello
refused apt-get -o APT::Update::Pre-Invoke::=id update -qq
refused apt-get update -qq -o APT::Update::Pre-Invoke::=id
refused apt-get remove -y -qq sudo
refused kill -KILL -- 1 2
refused setquota -P 1 0 1 0 0 /
refused python3 - /etc/docker/daemon.json /skein/containers ''
refused npm install -g x
refused dockerd -H fd://
refused ln -sfn /boxes/.skein/skein /usr/local/bin/skein
refused tar -C /boxes/web-main -xf /tmp/x.tar
if sudo -n id >/dev/null 2>&1; then echo "sudo -n id ran"; bad=1; else echo "  refused for real: sudo -n id"; fi

echo "sudoers-check: no rule admits everything"
listing=$(sudo -n -l 2>&1) || { echo "sudo -n -l failed: $listing"; bad=1; }
if echo "$listing" | grep -E '(^|[:) ])ALL$' >/dev/null; then
  echo "a rule admits ALL:"; echo "$listing"; bad=1
fi
if id -nG | tr ' ' '\n' | grep -qx sudo; then echo "agent is in the sudo group"; bad=1; fi
exit "$bad"
EOF

# The image's tmpfiles first, as root, as a boot would make them: apt's lists live under them.
sudo systemd-nspawn --quiet --directory="$work/root" \
  /bin/sh -euc 'systemd-tmpfiles --create /etc/tmpfiles.d/skein.conf' \
  || fail "the image's tmpfiles would not apply"
# --resolv-conf=replace-host: the image's resolv.conf points at systemd-resolved, which nothing
# runs here. The host's network is shared (nspawn's default), so apt reaches Debian.
sudo systemd-nspawn --quiet --directory="$work/root" --resolv-conf=replace-host \
  --bind-ro="$work/check:/opt/check" --user=agent --chdir=/home/agent \
  --setenv=HOME=/home/agent /bin/sh /opt/check/uses.sh \
  || fail "sudo admits something skein does not run, or refuses something it does (above)"
echo "sudoers-check: PASS"

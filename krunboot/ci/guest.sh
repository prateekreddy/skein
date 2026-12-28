#!/bin/sh
# The boot test's guest half. boot.py puts this directory on the share at /mnt/host/.skein/ci and
# has systemd start it once the fleet is up (a unit passed on the kernel command line as a
# credential, so the image itself carries no test hook). It talks to the host half only through
# files on the share, which is itself part of what is tested:
#   flags/<name>   one side tells the other a phase is done
#   out/<name>     results, one PASS or FAIL line per check, and measurements as key=value
set -u
S=/mnt/host/.skein
C=$S/ci
. "$C/params"
mkdir -p "$C/out" "$C/flags"
out() { cat >>"$C/out/$1"; }
check() { # check FILE NAME COMMAND...: one PASS or FAIL line
  f=$1 name=$2
  shift 2
  if msg=$("$@" 2>&1); then echo "PASS $name" | out "$f"; else echo "FAIL $name: $(echo "$msg" | tail -n 3 | tr '\n' ' ')" | out "$f"; fi
}
wait_flag() { # wait_flag NAME SECONDS
  i=0
  while [ ! -e "$C/flags/$1" ]; do
    i=$((i + 1))
    [ "$i" -gt $(($2 * 10)) ] && return 1
    sleep 0.1
  done
}

echo "guest: boot ${PHASE:-1} started at $(cut -d' ' -f1 /proc/uptime) s of uptime"

# The root's writable layer: on the skein-root volume, so what boot 1 wrote to / is there in boot 2.
layer_checks() { # FILE
  check "$1" "the root is read-only under an overlay" sh -c 'findmnt -no FSTYPE / | grep -qx overlay'
  check "$1" "the overlay's upper layer is on ext4 labelled skein-root" \
    sh -c '[ "$(findmnt -no FSTYPE /run/skein-root)" = ext4 ] && [ "$(blkid -o value -s LABEL "$(findmnt -no SOURCE /run/skein-root)")" = skein-root ]'
}
lsblk -o NAME,RO,SERIAL,LABEL,FSTYPE,SIZE >"$C/out/lsblk-${PHASE:-1}.txt" 2>&1
# What the initrd's root-overlay said, whether or not it worked.
journalctl -b --no-pager -o short-monotonic -u skein-root.service >"$C/out/skein-root-${PHASE:-1}.txt" 2>&1
if [ "${PHASE:-1}" = 2 ]; then
  layer_checks persist-2.txt
  check persist-2.txt "the package boot 1 installed is still installed" sh -c 'dpkg -s hello | grep -qx "Status: install ok installed" && hello'
  check persist-2.txt "the file boot 1 wrote to /etc is still there" \
    sh -c "[ \"\$(cat /etc/skein-ci-boot1)\" = \"\$(cat $C/port-token)\" ]"
  if [ "$SECURITY" = 1 ]; then
    # The service runs the new version now, so nothing of it waits for a restart any more.
    check persist-2.txt "the security update boot 1 installed is still installed" \
      sh -c '[ "$(dpkg-query -W -f="\${Version}" skein-ci-held)" = 2 ]'
    check persist-2.txt "and no longer waits for a restart" \
      sh -c 'systemctl start skein-ci-held && /usr/lib/skein/security-said && ! grep -x skein-ci-held /run/skein-security/restart'
  fi
  echo "guest: boot 2 done"
  touch "$C/flags/guest-done"
  exit 0
fi
layer_checks persist.txt
{
  echo "uptime_s=$(cut -d' ' -f1 /proc/uptime)"
  echo "kernel=$(uname -r)"
  echo "mem_total_kib=$(awk '/MemTotal/{print $2}' /proc/meminfo)"
  echo "cpus=$(nproc)"
  systemd-analyze 2>/dev/null | head -n 1 | sed 's/^/systemd_analyze=/'
} | out guest-facts.txt

# ---- the volumes and the share are what the launcher said ---------------------------------------
for m in /boxes:skein-boxes /var/lib/docker:skein-docker /var/cache/apt:skein-apt /home/agent/.local:skein-local; do
  check volumes.txt "${m%%:*} is ext4 labelled ${m##*:}" \
    sh -c "[ \"\$(findmnt -no FSTYPE,LABEL ${m%%:*} | tr -s ' ')\" = 'ext4 ${m##*:}' ]"
done
check volumes.txt "/boxes belongs to agent" sh -c '[ "$(stat -c %u /boxes)" = 1000 ]'
check volumes.txt "the share is virtiofs, nosuid and nodev" \
  sh -c "findmnt -no FSTYPE,OPTIONS $S | grep -q '^virtiofs .*nosuid.*nodev'"
check volumes.txt "agent can write the share" runuser -u agent -- sh -c "echo x > $C/out/agent-wrote && rm $C/out/agent-wrote"

# ---- what a person's tools do to files, on the share --------------------------------------------
runuser -u agent -- python3 "$C/files.py" "$C/files" "$C/out/files.txt"
# And a volume told to give back what its filesystem does not use, as Debian's weekly timer does.
check volumes.txt "/boxes can be trimmed" fstrim /boxes

# ---- image/probe.sh ------------------------------------------------------------------------------
sh "$C/probe.sh" >"$C/out/probe.txt" 2>&1

# ---- the network: out through passt, in only through the forwarded port -------------------------
check net.txt "egress: https to deb.debian.org" curl -fsS -o /dev/null --max-time 20 https://deb.debian.org/debian/
check net.txt "DNS resolves" getent hosts deb.debian.org
gw=$(ip -4 route show default | awk '{print $3; exit}')
echo "gateway=$gw" | out guest-facts.txt
# The host listens on its own 127.0.0.1:$HOST_LOOPBACK_PORT; with --no-map-gw no guest address
# reaches it.
check net.txt "the host's loopback is out of reach through the gateway" \
  sh -c "! curl -s --max-time 5 -o /dev/null http://$gw:$HOST_LOOPBACK_PORT/"
# On a Mac the network is gvproxy's, whose own defaults give the guest the host's loopback and an API
# that opens ports on the host; skein-krun's gvproxy_config takes both away.
if [ "$gw" = 192.168.127.1 ]; then
  for h in host.docker.internal host.containers.internal; do
    check net.txt "$h does not lead to the host's loopback" \
      sh -c "! curl -s --max-time 5 -o /dev/null http://$h:$HOST_LOOPBACK_PORT/"
  done
  # Sent to the gateway by hand too, since nothing answers for this address of its own accord.
  ip neigh replace 192.168.127.254 dev "$(ip -4 route show default | awk '{print $5; exit}')" \
    lladdr "$(ip neigh show "$gw" | sed -n 's/.*lladdr \([^ ]*\).*/\1/p')"
  check net.txt "gvproxy's address for the host does not lead to its loopback" \
    sh -c "! curl -s --max-time 5 -o /dev/null http://192.168.127.254:$HOST_LOOPBACK_PORT/"
  check net.txt "gvproxy's API answers the guest nothing without its token" \
    sh -c "! curl -fs --max-time 5 -o /dev/null http://$gw/services/forwarder/all"
fi
mkdir -p /tmp/www && cat "$C/port-token" >/tmp/www/token
(cd /tmp/www && exec python3 -m http.server "$PORT" --bind 0.0.0.0) >/dev/null 2>&1 &
web=$!
sleep 1
touch "$C/flags/guest-listening"
wait_flag host-port-checked 60 || echo "FAIL the host never checked the forwarded port" | out net.txt
kill "$web" 2>/dev/null

# ---- the machine port: open from other machines only while it is asked for (src/letin.rs) --------
# As skein's server does it: the port is held here first, then the request is made, as agent.
M=$S/private/machine
agent() { runuser -u agent -- sh -c "$1"; }
(cd /tmp/www && exec python3 -m http.server 7879 --bind 0.0.0.0) >/dev/null 2>&1 &
web=$!
agent "mkdir -p -m 700 $M"
says() { # says true|false: the launcher's answer, as agent reads it
  i=0
  until agent "grep -q '\"open\":$1' $M/host.json" 2>/dev/null; do
    i=$((i + 1))
    [ "$i" -gt 100 ] && { agent "cat $M/host.json"; return 1; }
    sleep 0.1
  done
}
check net.txt "the launcher says the machine port is shut" says false
touch "$C/flags/letin-shut"
wait_flag letin-shut-checked 60
agent ": > $M/open-port"
check net.txt "the launcher opens the machine port when asked" says true
# Through a pipe: a copy from file to file on the share is a call the jail ends the VMM for.
agent "cat $M/host.json" | cat >"$C/out/host.json"
touch "$C/flags/letin-open"
wait_flag letin-open-checked 60
agent "rm $M/open-port"
check net.txt "the launcher shuts the machine port when the request goes" says false
touch "$C/flags/letin-shut-again"
wait_flag letin-shut-again-checked 60 || echo "FAIL the host never checked the machine port" | out net.txt
kill "$web" 2>/dev/null

# ---- git under load, on the share, from both sides at once --------------------------------------
touch "$C/flags/guest-load-start"
wait_flag host-load-start 120 || echo "FAIL the host never started its load" | out guest-verify.txt
L=$C/load
mkdir -p "$L"
i=0
while [ "$i" -lt "$WORKERS" ]; do
  (r=$(sh "$C/load.sh" commits "$L/guest-$i" "$COMMITS") && echo "guest-$i $r" | out guest-manifest.txt ||
    echo "guest-$i ERROR" | out guest-manifest.txt) &
  i=$((i + 1))
done
(r=$(sh "$C/load.sh" big /boxes/ci-big "$L/big-guest" "$BIGFILES") && echo "big-guest $r" | out guest-manifest.txt ||
  echo "big-guest ERROR" | out guest-manifest.txt) &
t0=$(date +%s%N)
wait
echo "guest_load_ms=$((($(date +%s%N) - t0) / 1000000))" | out guest-facts.txt
touch "$C/flags/guest-load-done"
# Each side checks what the other wrote, and what it wrote itself.
wait_flag host-load-done 900 || echo "FAIL the host's load never finished" | out guest-verify.txt
while read -r name n tree; do
  case $name in big-*) sh "$C/load.sh" verify "$L/$name" - "$tree" "$n" ;; *) sh "$C/load.sh" verify "$L/$name" "$n" "$tree" ;; esac
done <"$C/out/host-manifest.txt" | out guest-verify.txt
while read -r name n tree; do
  [ "$n" = ERROR ] && { echo "FAIL $name: the guest's own load failed" | out guest-verify.txt; continue; }
  case $name in big-*) sh "$C/load.sh" verify "$L/$name" - "$tree" "$n" ;; *) sh "$C/load.sh" verify "$L/$name" "$n" "$tree" ;; esac
done <"$C/out/guest-manifest.txt" | out guest-verify.txt
touch "$C/flags/guest-verify-done"

# ---- file speed: the share against the data disk ------------------------------------------------
speed() { # speed NAME DIR
  d=$2/ci-speed
  rm -rf "$d" && mkdir -p "$d"
  w=$(dd if=/dev/zero of="$d/seq" bs=1M count="$SPEED_MB" conv=fsync 2>&1 | awk '/copied/{print $(NF-1), $NF}')
  sync && echo 3 >/proc/sys/vm/drop_caches
  r=$(dd if="$d/seq" of=/dev/null bs=1M 2>&1 | awk '/copied/{print $(NF-1), $NF}')
  small=$(python3 - "$d/small" "$SMALL_FILES" <<'PY'
import os, sys, time
d, n = sys.argv[1], int(sys.argv[2])
os.makedirs(d)
b = b"x" * 4096
t = time.monotonic()
for i in range(n):
    with open(os.path.join(d, "f%d" % i), "wb") as f:
        f.write(b)
c = time.monotonic() - t
t = time.monotonic()
for i in range(n):
    os.stat(os.path.join(d, "f%d" % i))
s = time.monotonic() - t
t = time.monotonic()
for i in range(n):
    os.unlink(os.path.join(d, "f%d" % i))
u = time.monotonic() - t
print("create_per_s=%d stat_per_s=%d unlink_per_s=%d" % (n / c, n / s, n / u))
PY
)
  echo "$1 seq_write=\"$w\" seq_read=\"$r\" $small" | out speed.txt
  rm -rf "$d"
}
speed share "$C"
speed data /boxes

# ---- the clock --------------------------------------------------------------------------------------
# An hour behind, as it is after the host has slept an hour: skein-ready asks the host the time every
# 10 s and puts it right.
real=$(date +%s)
date -s "@$((real - 3600))" >/dev/null
i=0
while [ "$(date +%s)" -lt $((real - 60)) ] && [ "$i" -lt 40 ]; do
  i=$((i + 1))
  sleep 1
done
check clock.txt "a clock an hour behind is the host's again within 40 s" \
  sh -c "echo it is \$((\$(date +%s) - $real)) s from where it was; [ \$(date +%s) -ge $real ] && [ \$(date +%s) -le $((real + 60)) ]"

# ---- something for the second boot to find on the root ------------------------------------------
check persist.txt "apt-get installs hello" sh -c 'apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -y -q hello'
check persist.txt "a file can be written to /etc" sh -c "cp $C/port-token /etc/skein-ci-boot1"

# ---- Debian's security updates --------------------------------------------------------------------
[ "$SECURITY" = 0 ] || sh "$C/security.sh" "$C/secrepo" >"$C/out/security.txt" 2>&1

# ---- the escape suite, with the network on ------------------------------------------------------
# vmmjail's own suite, against the share as the VMM exports it: it mounts the tag again, itself, at
# /mnt/share.
cp "$C/vmmjail-escape" /tmp/escape && chmod 755 /tmp/escape
# The suite fails on any file in the export holding its marker word, and both of these do: the
# suite's own binary, and this script, which names its environment variable. sh holds this one
# open; boot.py puts it back for the second boot.
rm -f "$C/vmmjail-escape" "$C/guest.sh"
SHARE_TAG=skein-home HOST_CANARY=$(cat "$C/host-canary-path") /tmp/escape >"$C/out/escape.txt" 2>&1
echo "exit=$?" >>"$C/out/escape.txt"
umount /mnt/share 2>/dev/null

# ---- let the guest's freed memory go back to the host -------------------------------------------
rm -rf /boxes/ci-big
sync && echo 3 >/proc/sys/vm/drop_caches
echo "mem_free_after_kib=$(awk '/MemFree/{print $2}' /proc/meminfo)" | out guest-facts.txt
touch "$C/flags/guest-settled"
echo "guest: done"
touch "$C/flags/guest-done"

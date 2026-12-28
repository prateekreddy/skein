#!/bin/sh
# The boot test of the VM's own security updates (image/README.md, "Security updates"), run as root in
# the guest by guest.sh: `security.sh REPO`, with REPO what secrepo.py made. One PASS or FAIL line per
# check. The first part takes what Debian's archive has today; the rest puts secrepo.py's archives in
# its place, for what Debian's cannot be asked to show.
set -u
R=$1
A=/var/tmp/skein-ci-archive
SRC=/etc/apt/sources.list.d/debian-security.sources
U=skein-security.service
run=/run/skein-security

check() { # check NAME COMMAND...
  name=$1
  shift
  if msg=$("$@" 2>&1); then echo "PASS $name"; else echo "FAIL $name: $(echo "$msg" | tail -n 4 | tr '\n' ' ')"; fi
}
version() { dpkg-query -W -f='${db:Status-Status} ${Version}' "$1" 2>/dev/null; }
is() { # is PACKAGE "STATUS VERSION"
  [ "$(version "$1")" = "$2" ] || { echo "$1 is $(version "$1"), not $2"; false; }
}
pid_of() { systemctl show -p MainPID --value "$1"; }
from() { # from ARCHIVE: what the security archive's file names now
  printf 'Types: deb\nURIs: http://127.0.0.1:7990/%s\nSuites: trixie-security\nComponents: main\nSigned-By: %s/key.gpg\n' "$1" "$A" >"$SRC"
}
update() { # one run, and what it said when it did not work
  timeout 1200 systemctl start "$U" && return
  journalctl -u "$U" -n 12 --no-pager -o cat
  false
}
refused() { ! update; }

check "the updates are on a timer, and Debian's own shutdown hook is off" \
  sh -c 'systemctl is-enabled skein-security.timer && systemctl is-active skein-security.timer && ! systemctl is-enabled unattended-upgrades.service'
# From here on this script says when.
systemctl stop skein-security.timer

# ---- Debian's own archive, as it is today --------------------------------------------------------
dockerd() { pgrep -u agent -x dockerd; }
kernels() { dpkg-query -W -f='${Package} ${Version}\n' 'linux-image-*'; }
docker=$(dockerd) kernels=$(kernels)
check "an update from Debian's security archive works" update
left() {
  n=$(apt list --upgradable 2>/dev/null | grep -- '-security' | grep -v '^linux-image-')
  [ -z "$n" ] || { echo "$n"; false; }
}
check "nothing of the security archive is left to install but a kernel" left
same() { [ -n "$1" ] && [ "$1" = "$2" ] || { echo "it was $1, and is $2"; false; }; }
check "agent's dockerd is the one that was running" same "$docker" "$(dockerd)"
check "the kernel's package is as the image has it" same "$kernels" "$(kernels)"
check "what waits for a restart is written for skein" runuser -u agent -- test -r "$run/restart"
echo "# upgraded: $(grep -c ' upgrade ' /var/log/dpkg.log)"
echo "# waiting for a restart: $(tr '\n' ' ' <"$run/restart")"

# ---- an archive of the test's own ----------------------------------------------------------------
rm -rf "$A" && cp -r "$R" "$A" && chmod -R a+rX "$A"
cp "$SRC" "$A/debian-security.sources"
(cd "$A" && exec python3 -m http.server 7990 --bind 127.0.0.1) >/dev/null 2>&1 &
web=$!
sleep 1
printf 'Types: deb\nURIs: http://127.0.0.1:7990/other\nSuites: trixie\nComponents: main\nSigned-By: %s/key.gpg\n' "$A" >/etc/apt/sources.list.d/skein-ci.sources
check "version 1 of the test's packages installs" sh -c "dpkg -i $A/debs/*.deb"
held=$(pid_of skein-ci-held.service)
check "an install somebody asks for starts its service" test "$held" -gt 0

# Signed by another key: nothing of it is taken. The last good run is made to be nine days ago.
from forged
touch -d '9 days ago' /var/lib/skein-security/done
check "an archive signed by another key fails the run" refused
check "and nothing of it is installed" is skein-ci-held "installed 1"
said() { grep -q '^20..-..-..$' "$run/failed" && grep -qi 'sign\|download\|fetch' "$run/failed" || { cat "$run/failed"; false; }; }
check "after a week without a good run, skein is told since when and why" said

# With apt's lock held, as by a package that a box asked for.
from one
apt-get update -q >/dev/null 2>&1
check "the other archive's package is there to be had" sh -c 'apt-cache policy skein-ci-other | grep -q "Candidate: 2"'
python3 -c '
import fcntl, time
f = open("/var/lib/dpkg/lock-frontend", "w")
fcntl.lockf(f, fcntl.LOCK_EX)
print("held", flush=True)
time.sleep(25)' >"$A/lock" &
lock=$!
until [ -s "$A/lock" ]; do sleep 0.1; done
check "while another install has apt's lock, the run ends" refused
check "with nothing changed" is skein-ci-held "installed 1"
check "while that install still had the lock" kill -0 "$lock"
later() { systemctl show -p SubState --value "$U" | grep -x auto-restart; }
check "and is to be made again by itself" later
wait "$lock"
check "the next run works" update
check "and puts the update in" is skein-ci-held "installed 2"
check "its service is not restarted by it" same "$held" "$(pid_of skein-ci-held.service)"
check "and is said to run the old version until a restart" grep -qx skein-ci-held "$run/restart"
check "a package of another archive is left as it was" is skein-ci-other "installed 1"
check "so is a kernel" is linux-image-skein-ci "installed 1"
check "a good run takes back what was said of the failed ones" test ! -e "$run/failed"

# Cut off part way: the package's own script kills dpkg the first time.
from two
check "an update cut off part way fails the run" refused
half() { case $(version skein-ci-cut) in "installed "*) version skein-ci-cut; false ;; esac; }
check "and leaves the package half installed" half
check "the run after it works" update
check "and has finished it" is skein-ci-cut "installed 2"

kill "$web"
cp "$A/debian-security.sources" "$SRC"
rm -rf "$A" /etc/apt/sources.list.d/skein-ci.sources
apt-get update -q >/dev/null 2>&1
echo "# done"

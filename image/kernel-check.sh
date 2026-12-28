#!/bin/sh
# Whether the kernel of the image's Debian snapshot is the newest one Debian has for trixie.
#
#   image/kernel-check.sh [SNAPSHOT]     # default: Snapshot= in image/mkosi.conf
#
# The kernel is the one package a running VM does not update (README.md, "Security updates"), so
# `.github/workflows/kernel.yml` runs this once a week. Both sides are trixie and trixie-security, the
# suites mkosi builds from, read by apt into a directory of its own and checked with Debian's keys.
#
#   exit 0   the kernel is Debian's newest; or an archive could not be reached, which is said, and
#            says nothing about the kernel
#   exit 1   it is behind: one line says which snapshot to set
#   exit 2   nothing could be compared: a missing keyring, an answer Debian's keys do not vouch for, an
#            archive without the package
#
# Needs apt, dpkg, curl, python3 and `debian-archive-keyring`; not root. DEBIAN_KEYRING names a keyring
# that is somewhere else.
set -eu
export LC_ALL=C

here=$(cd "$(dirname "$0")" && pwd)
keyring=${DEBIAN_KEYRING:-/usr/share/keyrings/debian-archive-keyring.gpg}
list=https://snapshot.debian.org/mr/timestamp/

# say KIND TEXT: one line, which GitHub also shows at the head of the run.
say() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::$1::$2"; else echo "kernel-check: $2"; fi
}
broken() { say error "$1"; exit 2; }

snapshot=${1:-$(sed -n 's/^Snapshot=//p' "$here/mkosi.conf")}
echo "$snapshot" | grep -Eqx '[0-9]{8}T[0-9]{6}Z' || broken "'$snapshot' is not a snapshot's name, such as 20261220T204557Z"
# linux-image-cloud-<arch>, one for each architecture the image is built for.
packages=$(sed -n 's/^Packages=\(linux-image-.*\)/\1/p' "$here"/mkosi.conf.d/*)
[ -n "$packages" ] || broken "image/mkosi.conf.d names no linux-image package"
[ -r "$keyring" ] || broken "$keyring is not there: install debian-archive-keyring"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# in_apt DIR COMMAND...: apt with nothing of this machine's own settings, sources or packages.
in_apt() {
  dir=$1
  shift
  APT_CONFIG=$dir/apt.conf "$@"
}

# archives DIR DEBIAN SECURITY OPTIONS: fetch the package lists of trixie from DEBIAN and of
# trixie-security from SECURITY into DIR. 1 when they could not be reached, three times over.
archives() {
  dir=$1
  mkdir -p "$dir/state/lists/partial" "$dir/cache/archives/partial" \
    "$dir/etc/apt.conf.d" "$dir/etc/preferences.d"
  : >"$dir/status"
  cat >"$dir/apt.conf" <<CONF
Dir::Etc "$dir/etc";
Dir::State "$dir/state";
Dir::State::status "$dir/status";
Dir::Cache "$dir/cache";
APT::Architecture "amd64";
APT::Architectures { $(for p in $packages; do printf '"%s"; ' "${p##*-}"; done)};
APT::Sandbox::User "root";
APT::Update::Error-Mode "any";
Acquire::Languages "none";
Acquire::Retries "3";
Acquire::https::Timeout "60";
CONF
  {
    echo "deb [signed-by=$keyring$4] $2 trixie main"
    echo "deb [signed-by=$keyring$4] $3 trixie-security main"
  } >"$dir/etc/sources.list"
  for wait in 60 60 0; do
    in_apt "$dir" apt-get update -qq >"$dir/said" 2>&1 && return 0
    sed 's/^/  /' "$dir/said" >&2
    sleep "$wait"
  done
  if grep -Eqi 'not signed|no longer signed|signature|NO_PUBKEY|is expired|not valid yet' "$dir/said"; then
    broken "$2 or $3 answered with something Debian's keys do not vouch for"
  fi
  return 1
}

# An old snapshot's lists have run out by their own date, and are wanted all the same.
snapshot_archives() {
  archives "$1" "https://snapshot.debian.org/archive/debian/$2" \
    "https://snapshot.debian.org/archive/debian-security/$2" " check-valid-until=no"
}

# version DIR PACKAGE: the newest version of PACKAGE in what `archives` fetched.
version() {
  v=$(in_apt "$1" apt-cache policy "$2:${2##*-}" | sed -n 's/^  Candidate: //p')
  case $v in '' | '(none)') broken "no $2 in the lists that were fetched" ;; esac
  echo "$v"
}

# behind DIR: a line for each kernel that is older in DIR than Debian's newest.
behind() {
  for p in $packages; do
    have=$(version "$1" "$p") || { echo "$have" >&2; exit 2; }
    want=$(version "$tmp/debian" "$p") || { echo "$want" >&2; exit 2; }
    echo "$p: $have, and Debian has $want" >&2
    if dpkg --compare-versions "$have" lt "$want"; then echo "$p is $have and Debian has $want"; fi
  done
}

unreachable() {
  say warning "$1 could not be reached, so whether the kernel is behind is not known this time"
  exit 0
}
archives "$tmp/debian" https://deb.debian.org/debian https://deb.debian.org/debian-security "" ||
  unreachable "Debian's archive"
snapshot_archives "$tmp/ours" "$snapshot" || unreachable "snapshot.debian.org"

old=$(behind "$tmp/ours")
if [ -z "$old" ]; then
  say notice "the kernel of snapshot $snapshot is the newest Debian has"
  exit 0
fi

# The newest snapshot, and its time in seconds, once it is seen to have those kernels.
set_to="Set Snapshot= and SourceDateEpoch= in image/mkosi.conf to a newer one of $list"
newest=$(curl -fsSL --retry 3 --max-time 120 "$list" | python3 -Ic '
import calendar, json, sys, time
name = max(json.load(sys.stdin)["result"]["debian"])
print(name, calendar.timegm(time.strptime(name, "%Y%m%dT%H%M%SZ")))') || newest=''
if [ -n "$newest" ] && snapshot_archives "$tmp/newest" "${newest% *}"; then
  still=$(behind "$tmp/newest")
  if [ -z "$still" ]; then
    set_to="Set Snapshot=${newest% *} and SourceDateEpoch=${newest#* } in image/mkosi.conf"
  else
    set_to="$set_to, once there is one with it: ${newest% *}, the newest, has not"
  fi
fi
say error "the kernel of snapshot $snapshot is behind: $(echo "$old" | paste -sd ';' | sed 's/;/; /g'). $set_to"
exit 1

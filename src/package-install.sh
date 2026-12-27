# skein's one apt install. Every place skein installs a package runs it: the fleet sandbox's
# substrate at each launch and an approved package request (src/fleet/substrate.rs,
# src/substrate.rs), and bootstrap.sh. npm's is src/npm-install.sh, which bootstrap.sh has no use for.
#
# The Rust callers embed this file with include_str! and put their own lines after it. bootstrap.sh
# runs before any skein binary exists, so it carries it byte for byte between the
# `>>> package-install.sh` and `<<< package-install.sh` marker lines instead.
# Edit this file, then paste it there: `tests/platform_gates.rs` fails when the two differ.
#
# They used to be five copies, and they had drifted: two lock waits, three install timeouts,
# a retry in one, a log kept, deleted or thrown away, and npm run as root in all but one.
#
# POSIX sh, and definitions only: sourcing it runs nothing. The install appends apt's own output to
# the LOG it is given, because that output is the only thing that says whether the
# mirror, the lock, sudo or the package name was the problem, and returns the tool's own status.
# What a failure MEANS (a failed launch, a refused request, a warning) is the caller's decision.

# skein_apt_install LOG PACKAGE...
skein_apt_install() {
  _skein_log=$1
  shift
  # A fresh sandbox or agent image runs its own first-boot apt, and apt refuses to run twice.
  # Outlast it rather than fail on a race: measured on a real rebuild, where the retry landed on
  # "Could not get lock ... held by process 281 (apt-get)". Two ways of seeing it, because each
  # misses a case: `fuser` is absent from images without psmisc, and between its update and its
  # install an image's own apt holds no lock at all while its process is still running. grep reads
  # all of ps rather than `-q`, which can quit early and fail the pipe under `pipefail`. An image
  # without `fuser`, `ps` or `grep` sees no lock through that one, and does not wait on it.
  _skein_waited=0
  while [ "$_skein_waited" -lt 120 ]; do
    if sudo -n fuser /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock >/dev/null 2>&1 \
      || ps -eo comm= 2>/dev/null | grep -E '^[[:space:]]*(apt|apt-get|dpkg)[[:space:]]*$' >/dev/null 2>&1; then
      sleep 3
      _skein_waited=$((_skein_waited + 3))
    else
      break
    fi
  done
  {
    _skein_bounded 120 sudo -n apt-get update -qq
    _skein_bounded 180 sudo -n apt-get install -y -qq "$@"
  } >>"$_skein_log" 2>&1 && return 0
  _skein_rc=$?
  # A timeout is not retried: the same mirror gets the same time again and the caller's own
  # deadline runs out first. Anything else, the lock race above most of all, gets one more install.
  # The index is already fetched, so it is not fetched again. dpkg is asked first to finish what an
  # install cut off part way (a power cut) left: apt refuses every install until it has, and it does
  # nothing where there is nothing to finish.
  [ "$_skein_rc" -eq 124 ] && return 124
  sleep 5
  _skein_bounded 55 sudo -n dpkg --configure -a >>"$_skein_log" 2>&1
  _skein_bounded 180 sudo -n apt-get install -y -qq "$@" >>"$_skein_log" 2>&1
}

# Why these bounds, which every caller shares. `update` FIRST, every time: a fresh image ships an
# empty index, where install reports "Package 'tmux' has no installation candidate", which reads as
# a missing package and is a missing index. `;` rather than `&&` after it: one unreachable source
# fails `update` for the whole index, and the packages wanted may well be on the sources that
# answered. Install's status is the verdict.
#
# `sudo -n`: nothing here can answer a password prompt, and a prompt nobody answers waits out the
# whole timeout before failing.
#
# The numbers are set by the tightest deadline around them, not by the slowest mirror: at worst
# 120 waiting + 120 + 180 + 5 + 55 + 180 = 660s of apt, and the fleet's launch runs npm after it inside
# one 900s `sbx exec`, so npm has 240 of what is left. Longer bounds here are a deadline that fires
# on the caller's side instead, where it says nothing about apt.

# `timeout SECS COMMAND...` where the image has `timeout`, and the command unbounded where it does
# not. coreutils is essential on Debian, so that is rare, but bootstrap.sh runs on whatever image
# the sandbox was made from and a missing `timeout` would otherwise fail every install on it.
_skein_bounded() {
  if command -v timeout >/dev/null 2>&1; then
    timeout "$@"
  else
    shift
    "$@"
  fi
}

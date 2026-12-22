#!/bin/sh
# Keep what a fleet boot left, for a CI artifact, with no credential in it:
#
#   krunboot/ci/bootlog.sh DIR
#
#   journal.txt   the whole user journal: the VM's console (the guest's kernel, systemd and
#                 skein-cockpit, which writes to it), skein-krun, passt, and the user manager
#   console.txt   `skein-fleet log`: the VM's console and its helpers' lines alone
#   status.txt    `skein-fleet status`: the service, and what the VMM says of its guest
#   units.txt     every user unit and its state, and skein-fleet's and the VMM scope's status
#   kernel.txt    the host kernel's AppArmor denials and KVM lines
#
# Then krunboot/ci/scrub.py takes credentials out of all of it. Each part is kept whatever the
# others did: a boot that stalled is the case this is for, and it leaves things half made.
set -u
out=$1
mkdir -p "$out"
fleet=$HOME/.local/bin/skein-fleet
journalctl --user --no-pager -o short-precise > "$out/journal.txt" 2>&1 || true
"$fleet" log -n 100000 > "$out/console.txt" 2>&1 || true
"$fleet" status > "$out/status.txt" 2>&1 || true
{
    systemctl --user list-units --all --no-pager
    echo
    systemctl --user status --no-pager skein-fleet.service 'run-*.scope'
} > "$out/units.txt" 2>&1 || true
sudo journalctl -b -k --no-pager 2>/dev/null | grep -E 'DENIED|kvm' | tail -n 400 > "$out/kernel.txt" || true
python3 "$(dirname "$0")/scrub.py" "$out"

#!/bin/sh
# Wait up to SECONDS for the cockpit to answer HTTP on 127.0.0.1:7878, from the host:
#
#   krunboot/ci/cockpit-answers.sh SECONDS
#
# An HTTP status, any status, is the answer. passt accepts a connection on the host's side whether
# or not anything in the guest listens, and then closes it, so a connection alone says nothing;
# curl reports that as code 000. Every two minutes it prints the fleet's last lines, which on a
# first boot are bootstrap.sh building skein.
set -eu
limit=$1
start=$(date +%s)
last=0
while :; do
    code=$(curl -s -o /dev/null -m 10 -w '%{http_code}' http://127.0.0.1:7878/ || true)
    now=$(date +%s)
    if [ "${code:-000}" != 000 ]; then
        echo "the cockpit answered HTTP $code after $((now - start)) s"
        curl -s -m 10 -D - -o /dev/null http://127.0.0.1:7878/ | head -n 5
        exit 0
    fi
    if [ $((now - start)) -ge "$limit" ]; then
        echo "nothing answered HTTP on 127.0.0.1:7878 in $limit s" >&2
        exit 1
    fi
    if [ $((now - last)) -ge 120 ]; then
        last=$now
        echo "--- $((now - start)) s, no answer yet; the fleet's last lines:"
        journalctl --user -u skein-fleet --no-pager -n 15 -o cat 2>/dev/null || true
    fi
    sleep 5
done

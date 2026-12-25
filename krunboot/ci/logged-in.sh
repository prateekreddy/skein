#!/bin/sh
# Make this runner as a person's machine is while they are logged in: their systemd user manager runs,
# and does not linger, so it is only an install that has it start at boot and outlive a logout. The
# runner image has lingering on, which would hide an install that leaves it off.
set -eu
unit=user@$(id -u).service
sudo loginctl disable-linger "$(id -un)"
# logind stops the manager of somebody who is not logged in a few seconds after that; one started
# before it has would be stopped too.
n=0
while systemctl is-active --quiet "$unit" && [ "$n" -lt 30 ]; do
    n=$((n + 1))
    sleep 1
done
sudo systemctl start "$unit"

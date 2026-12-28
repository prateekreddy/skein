#!/bin/sh
# Debian's package scripts ask this before they start, stop or restart a service: 101 is no.
#
# While skein-security.service installs updates by itself (it sets SKEIN_SECURITY_UPDATE), always no,
# since a service may hold a box's work, and a fleet can have installed any. What still runs the old
# version is then named by /usr/lib/skein/security-said, and changes over when the VM restarts. An
# install somebody asked for starts its services as ever.
[ -z "${SKEIN_SECURITY_UPDATE:-}" ] || exit 101
exit 0

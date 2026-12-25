#!/bin/sh
# Prove the built image installs an approved npm package the way skein does, with no sudo.
#
#   image/npm-check.sh OUTPUT_DIR      # a directory image/build.sh wrote
#
# Unpacks OUTPUT_DIR's root tar and, under systemd-nspawn as `agent`, runs the script skein runs
# for an approved npm request (`substrate::install_script`): src/package-install.sh and
# src/npm-install.sh, then
# `skein_npm_install "$log" <package>`. A `sudo` that records being called and refuses leads the
# PATH. It passes only if node and npm are the image's own, the package's command runs from the
# agent-owned prefix (/usr/local/share/npm-global, /etc/npmrc), `npm ls -g` lists it, and sudo was
# never called.
#
# Needs root through sudo, systemd-nspawn, zstd and network (npm reaches its registry). It changes
# nothing in OUTPUT_DIR.
set -eu

out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
# A small package with one command, no dependencies and no install scripts, pinned.
package=semver@7.7.2

fail() { echo "npm-check: FAIL: $*" >&2; exit 1; }

work=$(mktemp -d)
trap 'sudo rm -rf "$work"' EXIT
mkdir -p "$work/root" "$work/check/bin"
zstd -dc "$out/skein-fleet.tar.zst" | sudo tar -x -C "$work/root" --numeric-owner --same-permissions \
  --xattrs --xattrs-include='*'

cat "$here/../src/package-install.sh" "$here/../src/npm-install.sh" > "$work/check/package-install.sh"
cat > "$work/check/bin/sudo" <<'SH'
#!/bin/sh
echo "sudo $*" >> /tmp/npm-check-sudo
echo "npm-check: sudo was called: sudo $*" >&2
exit 1
SH
chmod 755 "$work/check/bin/sudo"
cat > "$work/check/install.sh" <<SH
set -u
export PATH=/opt/check/bin:\$PATH
rm -f /tmp/npm-check-sudo
echo "npm-check: node \$(/usr/bin/node --version), npm \$(/usr/bin/npm --version), prefix \$(npm config get prefix)"
. /opt/check/package-install.sh
log=\$(mktemp); skein_npm_install "\$log" '$package'; rc=\$?; tail -n 25 "\$log"; rm -f "\$log"
[ "\$rc" = 0 ] || { echo "npm-check: the install failed (\$rc)"; exit 1; }
[ ! -e /tmp/npm-check-sudo ] || { echo "npm-check: the install called sudo:"; cat /tmp/npm-check-sudo; exit 1; }
got=\$(/usr/local/share/npm-global/bin/semver 1.2.3) || { echo "npm-check: the package's command does not run"; exit 1; }
[ "\$got" = 1.2.3 ] || { echo "npm-check: semver said \$got"; exit 1; }
npm ls -g --depth=0 | grep -q '$package' || { echo "npm-check: npm ls -g does not list $package"; exit 1; }
owner=\$(stat -c %U /usr/local/share/npm-global/lib/node_modules/semver/package.json)
[ "\$owner" = agent ] || { echo "npm-check: the package belongs to \$owner"; exit 1; }
echo "npm-check: $package installed into the agent-owned prefix, and its command runs"
SH

# --resolv-conf=replace-host: the image's resolv.conf points at systemd-resolved, which nothing runs
# here. The host's network is shared (nspawn's default), so npm reaches its registry.
sudo systemd-nspawn --quiet --directory="$work/root" --resolv-conf=replace-host \
  --bind-ro="$work/check:/opt/check" --user=agent --chdir=/home/agent \
  --setenv=HOME=/home/agent /bin/sh /opt/check/install.sh \
  || fail "an approved npm package does not install as skein installs it (above)"
echo "npm-check: PASS"

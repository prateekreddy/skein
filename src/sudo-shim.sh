# The body of the `sudo` shim every box is given in place of `sudo` (SKEIN-1518, slice 7): sudo
# cannot work in a box, so an install is filed as a package request for the fleet and anything
# else is told why, with what to do instead. Why it is bound only inside the box, and skipped
# rather than allowed to fail, is said where the launcher writes it (`box-session.sh`, the sudo
# shim).
#
# Not a script on its own. The launcher writes each box's shim as `#!/bin/sh`, then the two values
# that are the box's own, then this file, read from beside the launcher:
#
#   skein_box       the box's name, which a package request is filed under
#   skein_launcher  the launcher, which `--request-package` files the request through
#
# Run by /bin/sh, so POSIX shell only. Static, so the same bytes serve every box;
# `fleet::launcher_revision` hashes it with the launcher.

# An install here cannot work — see below — but it is also the clearest statement of what someone
# wanted, so it is turned into a request for the fleet instead of only a refusal. The command still
# fails, because nothing has been installed yet; what changes is that the ask now goes somewhere.
out=''
rc=9
if [ -x "$skein_launcher" ]; then
  out=$("$skein_launcher" --request-package "$skein_box" "$@" 2>&1)
  rc=$?
fi
# 0 filed, 3 refused for the name. Both have already said the useful thing; anything else means
# this was not an install command at all, and falls through to the explanation.
case "$rc" in
  0 | 3)
    [ -n "$out" ] && printf '%s\n' "$out" >&2
    exit 1
    ;;
esac
cat >&2 <<'WHY'
skein: sudo does not work inside a box, and cannot be made to.

A box is a user namespace that maps only your own uid, so root-owned files read as `nobody` and
setuid cannot grant uid 0. The real sudo refuses with "owned by uid 65534, should be 0" — that is
the cause, and no chown or config fixes it.

It is also deliberate. Every box in this fleet shares one filesystem, so installing a system
package here would change the toolchain under all of them.

Instead:
  * Install into your own home, which needs no root:
      pip install --user X   ·   cargo install X   ·   npm i -g X (with a user prefix)
      or drop a binary in ~/.local/bin
WHY
# 4 is "this WAS an install command and the request could not be filed". The advice below is the
# whole of what changes, and it is not a detail: the general text tells you to ask by running the
# install you wanted — which is the command that just failed to file anything. Repeating it would
# send someone round the same loop for as long as they were willing to try.
if [ "$rc" = 4 ]; then
  [ -n "$out" ] && printf '%s\n' "$out" >&2
  cat >&2 <<'WHYNOFILE'
  * A system package belongs in the fleet's substrate, installed once for every box — but skein
    could NOT file the request from here, so running this again will not file one either, and
    neither will skein_request_package, which files through the same path. This is a wall, not a
    fault: ask the owner for the package with skein_ask_person.
WHYNOFILE
else
  cat >&2 <<'WHYASK'
  * If it genuinely has to be a system package, it belongs in the fleet's substrate — installed
    once for every box. Ask for it by running the install you wanted:
        sudo apt-get install <package>     sudo npm install -g <package>
    That installs nothing. It files a request for this fleet's owner to approve in the cockpit,
    and once approved the package is there for every box.
WHYASK
fi
exit 1

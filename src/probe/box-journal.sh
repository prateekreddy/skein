#!/usr/bin/env bash
# skein box-journal.sh — copy this box's `.skein/journal.md` into its own reports, where skein can
# read it.
#
# `.skein/journal.md` lives in the box's OWN clone. For a clone-mode box
# (skein's primary mode — a private --clone per box) the host has zero filesystem visibility into
# that clone at all, so a host-side read of "the box's dir" (which for a repo box is the shared
# *host* working clone, not the box's private one — see lib.rs's read_journal) silently finds
# nothing, every time. Same root cause box-diff.sh solves for the diff shortstat: only an
# in-box hook can see the box's own private state, so it has to copy it OUT to where the host can
# read. Wired from the Stop hook, alongside box-diff.sh. Fail-soft; prints nothing to stdout.
#
# Two copies, both in the box's own reports, which no other box can write (SKEIN-1948): the tail,
# `journal.md`, which the board reads, and the whole, `journal.whole.md`, which skein files into the
# repo's own directory when the box stops (`reports::file_run`), since the clone's journal dies with
# the box. Neither goes into the repo's store (SKEIN-1083).
set -uo pipefail

cwd="${CLAUDE_PROJECT_DIR:-$PWD}"
root="$(git -C "$cwd" rev-parse --show-toplevel 2>/dev/null || echo "$cwd")"
# Which store this box reports into, and under which name: both decided in box-self.sh, installed
# beside this script, which says why neither is guessed (SKEIN-1174). Either one unknown is a quiet
# exit — a hook's stdout is read by the agent, and a signal nobody files is one the board already
# calls missing, while one filed in the checkout or under the sandbox's name is one it believes.
here="$(cd "$(dirname "$0")" 2>/dev/null && pwd)"
. "$here/box-self.sh" 2>/dev/null || exit 0
store="$(skein_box_store "$root")" || exit 0
vmid="$(skein_box_name)" || exit 0

journal="$root/.skein/journal.md"
[ -r "$journal" ] || exit 0

own="$(skein_box_reports)" || exit 0

# The whole journal, never a tail: it is the record of the run. By a rename, so a stop that files it
# never takes half of one.
cat "$journal" >"$own/.journal.whole.tmp" 2>/dev/null \
  && mv "$own/.journal.whole.tmp" "$own/journal.whole.md" 2>/dev/null \
  || rm -f "$own/.journal.whole.tmp" 2>/dev/null

# The copy the board reads: only the tail, since it shows no more than the last forty lines.
tail -n 200 "$journal" >"$own/.journal.tmp" 2>/dev/null && mv "$own/.journal.tmp" "$own/journal.md" 2>/dev/null \
  || rm -f "$own/.journal.tmp" 2>/dev/null

exit 0

#!/usr/bin/env bash
# skein box-launch.sh — what became of this box's agent process, said by the shell that ran it
# (SKEIN-1678).
#
# The shell skein gives a box's agent session (`runtime::guarded_agent_command`) runs this before
# the agent's command and again when that command returns, with the status it returned. An agent
# that never came up, or that exited and left the session a shell, has no session of its own to say
# so: no hook fires and no mod is loaded. Until this the board learnt it only from the screen, a
# shell prompt in the pane's tail.
#
#   box-launch.sh started <agent>          the agent's command is about to run
#   box-launch.sh exited  <agent> <code>   it returned, with that exit status
#   box-launch.sh missing <agent> <cli> <secs>
#                                          it never ran: the attach shell looked for the command
#                                          <cli> on PATH for <secs> seconds and did not find it
#                                          (SKEIN-1685, `agent_session_shell`)
#
# Writes <store>/status/<box>.agent.json = {"box":..,"from":"launch","agent":..,"event":..,
# "code":..,"ts":..}, whole, by rename; a `missing` record also carries "cli" and "waited", and a
# `started` one "env": whether the agent's environment sets the two variables that decide Claude
# Code's folder-trust dialog (SKEIN-1705), by name and 0 or 1, never a value and never any other
# variable. One file per box, the last word only: a new start replaces the last exit, and an exit
# carries no "env". Where the store is and which box this is are box-self.sh's answers, as for every
# script skein ships into a box. Fail-soft and silent: it runs in the agent's own pane, and nothing
# it cannot do may keep the agent from starting.
set -uo pipefail

event="${1:-}"
agent="${2:-}"
code="${3:-}"
extra=''
# 1 for a variable set to 1, true, yes or on (any case), else 0. Only `1` was measured (Claude
# Code 2.1.332, docs/inventory.md §9.1); the other three spellings are assumed, not measured.
on() { case "$(printf '%s' "${1:-}" | tr '[:upper:]' '[:lower:]')" in 1 | true | yes | on) echo 1 ;; *) echo 0 ;; esac; }
case "$event" in
  started)
    code=null
    extra=",\"env\":{\"CLAUDE_CODE_SANDBOXED\":$(on "${CLAUDE_CODE_SANDBOXED:-}"),\"CLAUDE_CODE_IGNORE_PERSISTED_TRUST\":$(on "${CLAUDE_CODE_IGNORE_PERSISTED_TRUST:-}")}"
    ;;
  exited) case "$code" in '' | *[!0-9]*) exit 0 ;; esac ;;
  missing)
    cli="${3:-}"
    waited="${4:-}"
    case "$cli" in '' | *[!A-Za-z0-9._-]*) exit 0 ;; esac
    case "$waited" in '' | *[!0-9]*) exit 0 ;; esac
    code=null
    extra=",\"cli\":\"$cli\",\"waited\":$waited"
    ;;
  *) exit 0 ;;
esac
case "$agent" in '' | *[!a-z0-9-]*) exit 0 ;; esac

root="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
here="$(cd "$(dirname "$0")" 2>/dev/null && pwd)"
. "$here/box-self.sh" 2>/dev/null || exit 0
store="$(skein_box_store "$root")" || exit 0
name="$(skein_box_name)" || exit 0
dir="$store/status"
mkdir -p "$dir" 2>/dev/null || exit 0
ts="$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null)" || exit 0
tmp="$(mktemp "$dir/.launch.XXXXXX" 2>/dev/null)" || exit 0
if printf '{"box":"%s","from":"launch","agent":"%s","event":"%s","code":%s%s,"ts":"%s"}\n' \
  "$name" "$agent" "$event" "$code" "$extra" "$ts" >"$tmp" 2>/dev/null; then
  mv "$tmp" "$dir/$name.agent.json" 2>/dev/null || rm -f "$tmp" 2>/dev/null
else
  rm -f "$tmp" 2>/dev/null
fi
exit 0

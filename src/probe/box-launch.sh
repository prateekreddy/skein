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
#   box-launch.sh started <agent> [<pid>]  the agent's command is about to run, from the shell
#                                          <pid>, which is then watched (below)
#   box-launch.sh started <agent> <pid> <code>
#                                          the same shell's `claude --continue` exited <code>, so
#                                          the agent it starts now is a new conversation
#                                          (SKEIN-1892, `runtime::RUNTIME_ADAPTERS`); the record
#                                          says it as "resume_failed", and no second watcher is left
#   box-launch.sh exited  <agent> <code>   it returned, with that exit status
#   box-launch.sh closed  <agent> <pid>    the shell <pid> is gone without saying `exited`: its
#                                          session was closed under it (SKEIN-1693)
#   box-launch.sh missing <agent> <cli> <secs>
#                                          it never ran: the attach shell looked for the command
#                                          <cli> on PATH for <secs> seconds and did not find it
#                                          (SKEIN-1685, `agent_session_shell`)
#
# Writes <fleet root>/.skein/reports/<box>/agent.json = {"box":..,"from":"launch","agent":..,"event":..,
# "code":..,"ts":..}, whole, by rename; a `missing` record also carries "cli" and "waited", and a
# `started` one the shell's "pid" and one "env": whether the agent's environment sets the two
# variables that decide Claude Code's folder-trust dialog (SKEIN-1705), by name and 0 or 1, never a
# value and never any other variable; and as "parts" which of the plugin's tools and monitor this
# session runs until it ends (SKEIN-2165, `probes::session_parts_revision`). One file per box, the last word only: a new start replaces
# the last exit, and an exit carries no "env".
#
# **A session closed under the agent is said too** (SKEIN-1693). `tmux kill-session` (a stop, a
# restart, a person) sends SIGHUP to the pane's shell alone; the shell dies of it without running
# its `exited`, and the kernel then hangs up the agent. So the shell cannot say it, and a trap
# cannot either: a trapped shell waits for its foreground agent before running the trap, and the
# agent, never signalled while the shell lives, runs on with no terminal. Measured on tmux 3.6 with
# dash and bash. Instead a `started` that names its shell leaves a watcher behind, out of the
# session's process group (setsid, SIGHUP ignored) so the hangup does not reach it, which waits for
# that shell to go (a once-a-second `kill -0`, no fork while it waits) and then says `closed` — only if the
# record still says `started` by that same shell. A shell that returned wrote `exited` first, and
# a session started since wrote its own `started`, so neither is written over; every write holds
# one box-local lock, so the check and the write are one step. Where the store is and which box this is are box-self.sh's answers, as for every
# script skein ships into a box. Fail-soft and silent: it runs in the agent's own pane, and nothing
# it cannot do may keep the agent from starting.
set -uo pipefail

event="${1:-}"
agent="${2:-}"
code="${3:-}"
extra=''
# 1 for a variable set to 1, true, yes or on (any case), else 0. Only `1` was measured (Claude
# Code 2.1.332, docs/architecture.md §11.1); the other three spellings are assumed, not measured.
on() { case "$(printf '%s' "${1:-}" | tr '[:upper:]' '[:lower:]')" in 1 | true | yes | on) echo 1 ;; *) echo 0 ;; esac; }
pid=''
resumed=''
here="$(cd "$(dirname "$0")" 2>/dev/null && pwd)"
case "$event" in
  started)
    code=null
    pid="${3:-}"
    case "$pid" in *[!0-9]*) pid='' ;; esac
    [ -z "$pid" ] || extra=",\"pid\":$pid"
    extra="$extra,\"env\":{\"CLAUDE_CODE_SANDBOXED\":$(on "${CLAUDE_CODE_SANDBOXED:-}"),\"CLAUDE_CODE_IGNORE_PERSISTED_TRUST\":$(on "${CLAUDE_CODE_IGNORE_PERSISTED_TRUST:-}")}"
    parts=''
    { read -r parts <"$here/session-parts"; } 2>/dev/null
    case "$parts" in '' | *[!0-9a-f]*) ;; *) extra="$extra,\"parts\":\"$parts\"" ;; esac
    # A status, and only a number: the words the board says of it are skein's own.
    resumed="${4:-}"
    case "$resumed" in *[!0-9]*) resumed='' ;; esac
    [ -z "$resumed" ] || extra="$extra,\"resume_failed\":$resumed"
    ;;
  exited) case "$code" in '' | *[!0-9]*) exit 0 ;; esac ;;
  closed | watch)
    pid="${3:-}"
    case "$pid" in '' | *[!0-9]*) exit 0 ;; esac
    code=null
    ;;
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
. "$here/box-self.sh" 2>/dev/null || exit 0
store="$(skein_box_store "$root")" || exit 0
name="$(skein_box_name)" || exit 0
dir="$(skein_box_reports)" || exit 0
record="$dir/agent.json"

# The watcher a `started` leaves: wait for the shell to go, then say `closed` as below. It asks
# once a second with the `kill -0` builtin and waits between asks in a `read -t` on a fifo of its
# own that nothing writes, so a waiting watcher forks nothing and costs no measurable CPU; `sleep`
# stands in where no fifo can be made. Not `tail --pid`: uutils tail polls the pid in a busy loop,
# about 2.5% of a core for each waiting watcher (SKEIN-2022).
if [ "$event" = watch ]; then
  trap '' HUP
  nap='sleep 1'
  d="$(mktemp -d "${TMPDIR:-/tmp}/skein-watch.XXXXXX" 2>/dev/null)" &&
    mkfifo "$d/w" 2>/dev/null && exec 8<>"$d/w" && nap='read -rt 1 -u 8'
  [ -z "$d" ] || rm -rf "$d" 2>/dev/null
  while kill -0 "$pid" 2>/dev/null; do $nap || :; done
  exec 8<&- 2>/dev/null
  exec bash "$0" closed "$agent" "$pid"
fi

# One writer at a time, so `closed` reads and replaces the record in one step. In the box's own
# temp directory, never the store (the box guide): `$TMPDIR` when it is set, which a box leaves
# unset, so there it is /tmp; a test points it into its own directory, so it leaves no lock on the
# machine running it (SKEIN-1710). The watcher inherits it from the `started` that spawned it, so
# every writer for this box takes the same lock. No flock, no lock: the record is still written
# whole.
exec 9>"${TMPDIR:-/tmp}/skein-launch.$name.lock" 2>/dev/null && { flock -w 5 9 2>/dev/null || true; }
if [ "$event" = closed ]; then
  case "$(cat "$record" 2>/dev/null)" in
    *"\"agent\":\"$agent\",\"event\":\"started\","*"\"pid\":$pid,"*) ;;
    *) exit 0 ;;
  esac
fi
ts="$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null)" || exit 0
tmp="$(mktemp "$dir/.launch.XXXXXX" 2>/dev/null)" || exit 0
if printf '{"box":"%s","from":"launch","agent":"%s","event":"%s","code":%s%s,"ts":"%s"}\n' \
  "$name" "$agent" "$event" "$code" "$extra" "$ts" >"$tmp" 2>/dev/null; then
  mv "$tmp" "$record" 2>/dev/null || rm -f "$tmp" 2>/dev/null
else
  rm -f "$tmp" 2>/dev/null
fi
# A `started` that says a failed resume is the same shell again, whose watcher is already there.
if [ "$event" = started ] && [ -n "$pid" ] && [ -z "$resumed" ]; then
  s=''
  command -v setsid >/dev/null 2>&1 && s=setsid
  $s bash "$0" watch "$agent" "$pid" </dev/null >/dev/null 2>&1 9>&- &
fi
exit 0

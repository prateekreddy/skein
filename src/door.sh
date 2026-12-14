# Starting the cockpit's supervisor, finding its doorway, reloading it, stopping it, and keeping
# what it prints. One implementation for both of skein's ways in: `fleet::door_pid`,
# `fleet::reload_server`, `fleet::start_server` and `fleet::stop_server` (src/fleet/server.rs)
# embed this file with include_str!, and bootstrap.sh's start-door.sh, which
# runs before any skein binary exists, carries it byte for byte between the `>>> door.sh` and
# `<<< door.sh` marker lines.
# `fleet::server`'s `the_doorway_is_found_one_way` fails when that copy differs. Edit this file,
# then paste it there.
#
# Reload used to be two mechanisms: Rust sent `pkill -USR1 -f <pattern>`, a command-line match
# the repository's own rules ban, and start-door.sh sent `kill -USR1` to the pid in the stamp.
#
# The supervisor's loop was two as well (SKEIN-1202): start_server built it in Rust and
# start-door.sh typed it again in shell. Both call skein_door_start now. And a stop used to end
# whatever had outlived its session with `pkill -f` on the doorway's and the server's paths, which
# matches any process whose command line mentions them; skein_door_stop ends the pids it found.
#
# Definitions only: sourcing it runs nothing. POSIX sh, except skein_door_pane, which hands the
# pane skein_logged's definition with bash's `declare -f`; both of its callers run under bash.

# skein_stamped_door STAMP PORT DOORWAY
#
# Print the pid of the doorway holding PORT by its stamp, or fail. A pid is a number that gets
# reused, so it counts only when the process is alive AND is this doorway, which its command line
# says exactly: one argument equal to DOORWAY. A stamp left by a doorway that was killed names a
# dead pid and reads as no doorway, which is the honest answer.
skein_stamped_door() {
  read -r _door_pid _door_held <"$1" 2>/dev/null || return 1
  [ "$_door_held" = "$2" ] || return 1
  kill -0 "$_door_pid" 2>/dev/null || return 1
  tr '\0' '\n' <"/proc/$_door_pid/cmdline" 2>/dev/null | grep -qxF -- "$3" || return 1
  printf '%s\n' "$_door_pid"
}

# skein_supervised_door DOORWAY SOCKET...
#
# Print the pid of the doorway a cockpit supervisor runs, or fail: the child of the `skein-server`
# session's pane, on any SOCKET given, whose command line is DOORWAY. Asked by the process tree
# rather than by a pattern, so it cannot find anything a supervisor did not start.
skein_supervised_door() {
  _door_path=$1
  shift
  for _door_sock in "$@"; do
    _door_pane=$(tmux -S "$_door_sock" list-panes -t skein-server -F '#{pane_pid}' 2>/dev/null | head -n 1)
    [ -n "$_door_pane" ] || continue
    for _door_status in $(grep -l "^PPid:[[:space:]]*$_door_pane\$" /proc/[0-9]*/status 2>/dev/null); do
      _door_pid=${_door_status#/proc/}
      _door_pid=${_door_pid%/status}
      if tr '\0' '\n' <"/proc/$_door_pid/cmdline" 2>/dev/null | grep -qxF -- "$_door_path"; then
        printf '%s\n' "$_door_pid"
        return 0
      fi
    done
  done
  return 1
}

# skein_door_reload STAMP PORT DOORWAY SOCKET...
#
# Send the doorway SIGUSR1, which ends the server behind it and re-execs the doorway across the
# SAME listening socket, so the port is never free (architecture §9.4). Print the pid signalled,
# or fail when there was no doorway to signal, which tells the caller to start one.
#
# The stamp's doorway first. When the stamp says nothing, the supervisor's: a doorway that is alive
# but unstamped (the stamp deleted, or naming a pid that is not the doorway) is exactly the one a
# re-exec repairs, because the fresh doorway stamps again across the same descriptor (SKEIN-226).
skein_door_reload() {
  _door_stamp=$1
  _door_port=$2
  _door_way=$3
  shift 3
  _door_target=$(skein_stamped_door "$_door_stamp" "$_door_port" "$_door_way") \
    || _door_target=$(skein_supervised_door "$_door_way" "$@") \
    || return 1
  kill -USR1 "$_door_target" 2>/dev/null || return 1
  printf '%s\n' "$_door_target"
}

# skein_logged LOG MAX COMMAND [ARG...]
#
# Run COMMAND with everything it prints still printed, and also appended to LOG, which is moved to
# LOG.1 (replacing the one before) once it passes MAX bytes: two files, never more (SKEIN-1286).
# Both supervisors run the doorway through this, `fleet::start_server`'s and start-door.sh's, so a
# cockpit writes `$SKEIN_HOME/server.log` however it was started (SKEIN-1317).
#
# A separate reader, not a redirection in the server: the lines a server prints as it exits are the
# ones most worth keeping, and a reader in another process drains them after it has gone. Through a
# FIFO, not a pipe, so COMMAND stays the calling shell's own child: skein_supervised_door finds the
# doorway as the child of the pane's shell, and a pipeline would make it a grandchild. The reader
# is not waited for, because something the server started can hold its output open and the
# supervisor must not hang on that. If the FIFO cannot be made, COMMAND runs unlogged.
# While the file `$SKEIN_LOG_HOLD` names exists, lines are printed and not kept: a fleet that does
# not own the volume must not write to it.
# `PYTHONUNBUFFERED`, because the doorway is python and would otherwise hold its lines back.
skein_logged() {
  _log_file=$1
  _log_max=$2
  shift 2
  if _log_dir=$(mktemp -d 2>/dev/null) && mkfifo "$_log_dir/out" 2>/dev/null; then
    {
      _log_n=$(($(cat "$_log_file" 2>/dev/null | wc -c) + 0))
      while IFS= read -r _log_line || [ -n "$_log_line" ]; do
        printf '%s\n' "$_log_line"
        [ -e "${SKEIN_LOG_HOLD:-}" ] && continue
        printf '%s\n' "$_log_line" >>"$_log_file"
        _log_n=$((_log_n + ${#_log_line} + 1))
        if [ "$_log_n" -gt "$_log_max" ]; then
          mv -f "$_log_file" "$_log_file.1"
          _log_n=0
        fi
      done
    } <"$_log_dir/out" &
    PYTHONUNBUFFERED=1 "$@" >"$_log_dir/out" 2>&1
    rm -rf "$_log_dir"
  else
    "$@"
  fi
}

# _door_q WORD
#
# WORD single-quoted for sh, a quote inside it included, so a path stays one word in the pane.
_door_q() {
  printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

# skein_door_pane DOORWAY PORT SERVER STAMP HOME HOLD LOG MAX
#
# Print what a cockpit supervisor's pane runs: skein_logged's definition, because the pane's shell
# has none of this file's functions, then the loop.
#
# `while [ -f DOORWAY ]` rather than `while true`: a fleet whose `.skein` has been deleted left a
# shell restarting a missing script at 0.5 Hz for ever, and 105 of those were measured on one box
# before the condition was added. The doorway is renamed into place, so the file is never absent
# while it is being replaced. The `sleep` is conditional, so a doorway that cannot start backs off,
# while one that had been up is restarted in the time python takes to start: that gap is the port
# standing empty (architecture §9.4). bootstrap.sh's upgrade check and the leak harness find a
# supervisor by its `while [ -f '<doorway>' ]`, so the loop's first words are kept as they are.
skein_door_pane() {
  case "$2" in '' | *[!0-9]*) return 1 ;; esac
  case "$8" in '' | *[!0-9]*) return 1 ;; esac
  declare -f skein_logged || return 1
  printf 'while [ -f %s ]; do began=$(date +%%s); SKEIN_LOG_HOLD=%s skein_logged %s %s env SKEIN_HOME=%s python3 %s %s %s %s; [ $(($(date +%%s) - began)) -lt 5 ] && sleep 2; done\n' \
    "$(_door_q "$1")" "$(_door_q "$6")" "$(_door_q "$7")" "$8" "$(_door_q "$5")" \
    "$(_door_q "$1")" "$2" "$(_door_q "$3")" "$(_door_q "$4")"
}

# skein_door_start SOCKET DOORWAY PORT SERVER STAMP HOME HOLD LOG MAX
#
# Start the cockpit's supervisor: a `skein-server` session on SOCKET running skein_door_pane's
# loop. The doorway runs through skein_logged, so what it and the server print is kept in LOG as
# well as in the pane, moved aside past MAX bytes, and not kept while the file HOLD names exists.
# It does not ask whether one is already running: each caller has its own answer to that.
#
# On a fixed PATH, the one `Place::shell` pins (`FLEET_PATH`, src/place/crossing.rs), and without
# BASH_ENV or ENV (SKEIN-840). A pane takes its PATH from the tmux client that made it, the doorway
# copies its environment into skein-server, and a reload re-execs across that same environment, so
# whatever PATH started the supervisor stayed the server's through every upgrade after it. That was
# sbx's startup command's, bootstrap.sh's with its toolchain at the head, or a person's shell. The
# tmux server this starts inherits the same environment, so a pane's bash does not read BASH_ENV,
# which names a file a box can write. Every program skein-server runs by bare name is in /usr/bin;
# `skein` is the sibling of the server's own executable, a build exports its own cargo, and the
# fleet login exports the PATH a box runs on.
#
# A subshell rather than `env`: `tmux` itself is found on the caller's PATH, as everything else the
# caller runs is, and only what tmux starts gets the fixed one. The caller's shell is its own; the
# server's is what this decides.
skein_door_start() {
  _start_sock=$1
  shift
  _start_pane=$(skein_door_pane "$@") || return 1
  _start_tmux=$(command -v tmux) || return 1
  (
    unset BASH_ENV ENV
    PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
    export PATH
    exec "$_start_tmux" -S "$_start_sock" new-session -d -s skein-server "$_start_pane"
  )
}

# _door_started PID
#
# Field 22 of /proc/PID/stat, the process's start time: with the pid, what makes "the process read a
# moment ago" a fact rather than a number that may since have been reused. Empty for a process that
# is gone or a zombie, neither of which is anything to signal.
_door_started() {
  awk '{ sub(/^.*\) /, ""); if ($1 != "Z") print $20 }' "/proc/$1/stat" 2>/dev/null
}

# skein_door_stop STAMP PORT DOORWAY SOCKET...
#
# End the cockpit: the `skein-server` session on every SOCKET, and then, by pid, the doorway and its
# children if they outlived it. Ending the session usually ends both, because tmux hangs up the
# pane's processes and the server dies with the doorway (`die_with_parent`). What can outlive it is
# a doorway that is no session's child any more, which still holds the port by its stamp.
#
# The doorway is the one the stamp names, and the one a supervisor runs; its children are the
# processes whose parent it is. All are written down with their start times BEFORE anything is
# signalled, because a child whose parent has died is no longer findable by its parent. Each is then
# sent TERM, and KILL three seconds later, only while its start time still matches, so a pid
# reused in between is never touched. Never a pattern: `pkill -f` matches a command line, and a box's
# process that mentions the doorway's path would match it too.
skein_door_stop() {
  _stop_stamp=$1
  _stop_port=$2
  _stop_way=$3
  shift 3
  _stop_seen=''
  for _stop_door in $(skein_stamped_door "$_stop_stamp" "$_stop_port" "$_stop_way") \
    $(skein_supervised_door "$_stop_way" "$@"); do
    for _stop_pid in "$_stop_door" $(grep -l "^PPid:[[:space:]]*$_stop_door\$" /proc/[0-9]*/status 2>/dev/null \
      | sed 's#^/proc/##; s#/status$##'); do
      _stop_seen="$_stop_seen $_stop_pid:$(_door_started "$_stop_pid")"
    done
  done
  for _stop_sock in "$@"; do
    tmux -S "$_stop_sock" kill-session -t skein-server 2>/dev/null
  done
  for _stop_one in $_stop_seen; do
    _stop_pid=${_stop_one%%:*}
    _stop_at=${_stop_one#*:}
    [ -n "$_stop_at" ] && [ "$(_door_started "$_stop_pid")" = "$_stop_at" ] || continue
    kill -TERM "$_stop_pid" 2>/dev/null || continue
    _stop_n=0
    while [ "$_stop_n" -lt 30 ] && [ "$(_door_started "$_stop_pid")" = "$_stop_at" ]; do
      sleep 0.1
      _stop_n=$((_stop_n + 1))
    done
    [ "$(_door_started "$_stop_pid")" = "$_stop_at" ] && kill -KILL "$_stop_pid" 2>/dev/null
  done
  return 0
}

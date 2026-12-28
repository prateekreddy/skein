#!/usr/bin/env bash
# mailbox.sh — thin file-per-message hand-off between a project's parallel sandboxes.
#
# One sandbox = one branch, but work crosses boxes: "A finished feat/export → B should review it",
# "whoever is free, pick up the task". The mailbox is the coordination surface: a flat dir of
# JSON messages under the shared .claude store, so any box sees any message. No daemon, no broker —
# just files on the shared mount, which keeps it runtime-independent. Each message is addressed to
# ONE box of this repo, by name, and carries a seenBy list so a reader shows it once then stops.
#
# That is the whole of what a box can address (SKEIN-1618). `broadcast`, `all-projects` and
# `project:<repo-id>` were addresses once; `send` refuses them now and no reader delivers one. A
# running box, of this repo or any other, is reached live with Claude's own `SendMessage`; the
# mailbox is for the box that is not running (and was for Codex, which had no `SendMessage`, until
# SKEIN-1511), and it stops at the repo, because the store it lives in does. Skein's own notes to every box are not
# written here at all: they go into each box's owner inbox (`$own` below), where `to` may still
# read `broadcast`.
#
# Delivery is TURN-BOUNDARY, not a background watcher: `inbox` is wired from UserPromptSubmit (shows
# unread mail as additional context at the start of a turn) and `stop-check` from Stop (blocks the
# stop with exit 2 + stderr if mail arrived mid-turn, so it can't be missed just because nobody asked).
# Both mark mail seen once it is printed, so the same message never blocks twice. This is the fix
# for the one *silent* failure mode skein cannot tolerate: a message that sits unread because nothing
# ever re-checked after SessionStart. A Claude session that is idle has no turn boundary to wait
# for, so skein's plugin also takes this box's shared mail with `wake` while it is idle and starts a
# turn with it (SKEIN-1468); all three take mail under one lock, marked by the same `marked_copy`.
#
# Installed twice: into <store>/skein/bin, where an agent runs it by hand, and into skein's
# read-only plugin (`probe/`), which is the copy the hooks run (SKEIN-1144). Both find the store,
# and this box's name, through box-self.sh beside them (SKEIN-1174).
#
# Usage:
#   mailbox.sh send --to <box of this repo> \
#                   --kind <review-request|handoff|note|journal|...> \
#                   (--body "text" | --body-file <path|->) [--branch <branch>]
#   mailbox.sh inbox        # unread for THIS box (UserPromptSubmit hook); prints them, then marks seen
#   mailbox.sh stop-check   # same delivery, but for the Stop hook: silent exit 0 if nothing unread,
#                           # else prints to stderr and exit 2 (blocks the stop so it can't be missed)
#   mailbox.sh unread       # how many `inbox` would deliver now, as one number; marks nothing
#   mailbox.sh senders      # who sent each unread SHARED message, a name a line; marks nothing
#   mailbox.sh wake         # this box's unread SHARED mail, one JSON line each, then marked seen: what
#                           # skein's plugin wakes an idle session with (owner's inbox not read)
#   mailbox.sh list         # all messages (read-only, no seen mutation)
#   mailbox.sh prune [days] # delete fully-seen messages older than N days (default 14)
set -uo pipefail

self="$(cd "$(dirname "$0")" && pwd)"
. "$self/box-self.sh" 2>/dev/null || exit 0
cwd="${CLAUDE_PROJECT_DIR:-$PWD}"
# Said rather than silent, for the reason the identity below is: `send` with nowhere to put the
# message must not read as sent.
here="$(skein_box_store "$(git -C "$cwd" rev-parse --show-toplevel 2>/dev/null || echo "$cwd")")" || {
  echo "[skein-mailbox] this box's store could not be found; mail is neither sent nor delivered" >&2
  exit 0
}
command -v jq >/dev/null 2>&1 || {
  echo "[skein-mailbox] jq is unavailable; mailbox delivery is disabled (visible in /api/health)" >&2
  exit 0
}
box="$here/mailbox"
mkdir -p "$box"
# One lock for every read-modify-write of a message in this mailbox, and NEVER unlinked. Each message used to
# have its own `<msg>.lock` that the holder deleted on its way out: a reader already waiting on the
# deleted file then held a lock nobody else could see, the next reader made a fresh file and locked
# that, and the two marked `seenBy` at once — one mark lost, the message redelivered, the Stop hook
# blocked again (SKEIN-1284). A lock that is removed is no lock.
lock="$box/.lock"
# **What is at `$lock` is whatever a box put there**, since every box writes this directory. So it
# is used only when it is a regular file and not a link, it is opened READ-only (`flock` needs
# nothing more), and it is never truncated or written: a link planted there, pointing at some other
# box's settings, is then neither followed for writing nor emptied. Made if missing from a fresh
# file of our own, hard-linked into place, which fails rather than replacing one another box has
# just made — replacing it would hand the two of them different files to lock. When it is the wrong
# shape, the steps that need it are skipped and said, and nothing is marked or deleted.
lock_ready() {
  if [ ! -e "$lock" ] && [ ! -L "$lock" ]; then
    _fresh="$(mktemp "$box/.lock.XXXXXX" 2>/dev/null)" \
      && { ln "$_fresh" "$lock" 2>/dev/null || mv -n "$_fresh" "$lock" 2>/dev/null; }
    rm -f "${_fresh-}" 2>/dev/null
  fi
  [ -f "$lock" ] && [ ! -L "$lock" ] && return 0
  [ -n "${_lock_said-}" ] && return 1
  _lock_said=1
  echo "[skein-mailbox] $lock is not a plain file, so shared mail was neither marked nor pruned; remove it and the next turn makes a fresh one" >&2
  return 1
}
# Where the OWNER's messages are, and the reason there are two directories rather than one.
#
# `$box` above is in the shared store: every box can write it, so a message found there is one any
# box could have written — including one that filled in `from: "skein"`, which needs no script and
# no trickery, just a file. `$own` is under this box's state directory, which the launcher binds
# READ-ONLY into this namespace: nothing in here can put a message there, so anything found there
# was put there by skein (docs/decisions/a-box-is-covered-not-enumerated.md, R10).
#
# So provenance is not a field. It is which directory the message was read out of.
own="${SKEIN_STATE:-}/inbox"
# The owner's inbox cannot be written from in here, which is the point — so "already delivered" is
# remembered in this box's own HOME instead. Private per box: another box cannot silence the owner
# by marking its messages seen, and a box tampering with its own only repeats or misses its own mail.
seen_file="${HOME:-/tmp}/.skein-mail-seen"
# The BOX, not the VM: decided in box-self.sh, which gives the argument in full.
#
# Loudly here, and not `exit 0` as the hooks do: this is a command the agent runs and reads the
# answer of, so silence would look like an empty inbox — the one reading a lost identity must never
# produce. What it would cost otherwise is worse than a misfiled file: mail addressed to this box
# would go undelivered because the address no longer matches, every outgoing message would claim to
# come from a box that does not exist, and `seenBy` would fill with the sandbox's name.
vmid="$(skein_box_name)" || {
  echo "[skein-mailbox] this box cannot establish which box it is (no SKEIN_BOX in a shared sandbox); mail is neither sent nor delivered" >&2
  exit 0
}

cmd="${1:-inbox}"; shift || true

ts() { date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo '?'; }

# Which messages are this box's unread mail, said once for `inbox`, `stop-check` and `unread`: a
# shared message another box addressed to this one BY NAME, that this box has not seen; and an
# owner's message to this box or to every box (whether it was seen is `$seen_file`).
#
# The two differ on `broadcast`, and that is the point of SKEIN-1618. In the shared mailbox it is
# an address any box could write, and it is no longer one: a message there with any `to` but this
# box's name is not this box's mail. In the owner's inbox it is how skein marks a note it put in
# every box's inbox (`mailbox::send_message`), and nothing in a box can write that directory.
#
# An answer to a permission prompt is not mail (SKEIN-1517, slice 5): the plugin that filed the
# prompt reads the owner's answer where it waits on it, `$SKEIN_STATE/permission/<id>.json`
# (permask.ts). Nothing in the box reads the inbox's copy: `skein_requests` lists no permission
# prompts (skein-mcp's QUEUES and STATES have no `permission` entry). Told here, every prompt would
# be a hand-off the agent must read before it stops, and one it did not file.
#
# Nor is an answer that tells the agent only what it already knows (SKEIN-1914): `received`, that
# skein has what it filed, and `withdrawn` or `superseded`, which the box's own withdrawal or newer
# ask made. Each asks nothing of the agent, and as mail each held up its next stop. `skein_requests`
# lists them for a question or a disk ask, and the compaction keeper lists a rule ask still waiting.
# Every other answer is mail: an answer from the owner, and skein's refusal, which the agent cannot
# know until it is told. Design §2.7 of docs/designs/one-outbox.md gives the table, kind by kind.
# A write's `revoked` is either (SKEIN-1517, slice 8): the owner's Revoke is mail, and a grant the
# box gave back by withdrawing it is not. skein tells the two apart by `by`, which names the box's
# withdrawal on the second alone (`gitgate::revoke_as`).
# A measure ask's `granted` is not mail either (SKEIN-1927): `skein_clean` files a measure ask after
# every removal, so as mail each clean held up the agent's next stop once. Nothing waits on it, and
# the agent reads when its disk was measured as `disk.measured_at` in `skein_resources`.
# Nor is any answer to an ask for more time before a restart (SKEIN-1428): `skein-more-time` waits for
# it and prints it.
for_me_unseen='
  (.from // "") != $v
  and (.to // "") == $v
  and (((.seenBy // []) | index($v)) == null)
'
owner_for_me='
  ((.to // "broadcast") as $to | $to == "broadcast" or $to == $v)
  and ((.answers.queue? // "") | . != "permission" and . != "more-time")
  and ((.answers.state? // "") as $s | $s != "received" and $s != "withdrawn" and $s != "superseded")
  and (((.answers.state? // "") == "revoked" and (.answers.by? // "") != "") | not)
  and (((.answers.queue? // "") == "measure" and (.answers.state? // "") == "granted") | not)
'
# An address no reader delivers: the three that were retired, and none at all.
retired_address='
  (.to // "") as $to
  | $to == "" or $to == "broadcast" or $to == "all-projects" or ($to | startswith("project:"))
'

# Every box of this repo, as a JSON list of names, from the list skein writes into this box's
# read-only state directory about once a minute (`resource_signal::repo_view`): no box can add a name
# to it or take one out (SKEIN-1083). A destroyed box is in it, and said to be. Prints nothing at all when it cannot be read, which is not the
# same answer as "no boxes".
registered_boxes() {
  jq -ce '[.boxes[] | select(.destroyed != true) | .name]' "${SKEIN_STATE:-}/signals/repo.json" 2>/dev/null
}

# Whether a message is addressed to one box that is no longer registered here. Such a message is
# never seen, so it is never pruned (SKEIN-1284). Only said when the list was read and names at
# least one box: an unreadable or empty one would otherwise call every direct message orphaned.
recipient_gone() { # $1 = message file, $2 = registered_boxes output
  [ -n "${2:-}" ] && [ "$2" != "[]" ] || return 1
  jq -e --argjson boxes "$2" "
    (.to // \"\") as \$t | (($retired_address) | not) and (\$boxes | index(\$t)) == null
  " "$1" >/dev/null 2>&1
}

# Delete only messages nobody is still waiting to read. A message is complete once the box it is
# addressed to has seen it. One at a retired address (`broadcast`, `all-projects`, `project:<id>`)
# is delivered to nobody any more, so it is complete as it stands and goes at the same age: kept
# for ever it would be mail that no box reads and nothing removes (SKEIN-1618).
# Corrupt/ambiguous messages are retained for inspection.
prune_seen() { # $1 = age in days, $2 = noisy (0/1)
  local days="${1:-30}" noisy="${2:-0}" cutoff boxes mt f gone=0
  cutoff="$(date -u -d "-$days days" +%s 2>/dev/null || echo 0)"
  [ "$cutoff" -gt 0 ] || return 0
  lock_ready || return 0
  boxes="$(registered_boxes)"
  for f in "$box"/*.json; do
    [ -e "$f" ] || continue
    mt="$(stat -c %Y "$f" 2>/dev/null || stat -f %m "$f" 2>/dev/null || echo 0)"
    [ "$mt" -lt "$cutoff" ] || continue
    # Kept, and counted: mail to a box that no longer exists can never be seen, so it is never
    # complete — and records a deleted box left behind are not this script's to delete.
    if recipient_gone "$f" "$boxes"; then
      gone=$((gone+1))
      continue
    fi
    # Under the mailbox lock, so a reader marking this message cannot write it back after it is gone.
    if ( flock -w 5 9 || exit 1; jq -e "
      (.to // \"\") as \$t
      | if ($retired_address) then (has(\"to\") or has(\"body\"))
        else ((.seenBy // []) | index(\$t)) != null end
    " "$f" >/dev/null 2>&1 && rm -f "$f" ) 9<"$lock"; then
      # `$f.lock` is the per-message lock this script used before SKEIN-1284; gone with its message.
      rm -f "$f.lock" 2>/dev/null || true
      [ "$noisy" = "1" ] && echo "pruned $(printf '%s' "${f##*/}" | LC_ALL=C tr -c '!-~' '?')"
    fi
  done
  if [ "$noisy" = "1" ] && [ "$gone" -gt 0 ]; then
    echo "kept $gone message(s) addressed to a box that no longer exists; \`mailbox.sh list\` marks them"
  fi
}

# How another box's message is shown, for the filters that print one: every field a box wrote is part
# of that box's message and reads as nothing else. `token` is a field in the heading, one word of
# printable ASCII; `quoted` is the body, each line of it on a line of its own after `> `. A line ends
# at every character something may end one at, and any other control character, or one that turns the
# direction of the text, is shown as `?`. The plugin's `fromABox` (wake.ts) is the same rule.
as_a_boxs='
  def token: tostring | explode | map(if . > 32 and . < 127 then . else 63 end) | implode
    | if . == "" then "?" else . end;
  def quoted: tostring | split("\r\n") | join("\n") | explode
    | map(if (. >= 10 and . <= 13) or (. >= 28 and . <= 30) or . == 133 or . == 8232 or . == 8233 then 10
        elif (. < 32 and . != 9) or (. >= 127 and . < 160) or . == 1564 or . == 8206 or . == 8207
          or (. >= 8234 and . <= 8238) or (. >= 8294 and . <= 8297) then 63
        else . end)
    | implode | split("\n") | map("\n    > " + .) | add // "";
'

# The path of a copy of one shared message with this box in its `seenBy`; moved over the message, it
# is the mark. Fails, leaving nothing, when the message is not this box's unread mail or the copy
# could not be written: showing a message that cannot be marked would make it repeat for ever and
# could trap Stop in a continuation loop. Called under the mailbox lock, which is held until the
# copy is moved, and the one way `inbox`, `stop-check` and `wake` mark mail, so whichever of them
# runs first delivers it and the others find it seen.
marked_copy() { # $1 = message file
  local tmp
  jq -e --arg v "$vmid" "$for_me_unseen" "$1" >/dev/null 2>&1 || return 1
  tmp="$(mktemp "$box/.mail-seen.XXXXXX" 2>/dev/null)" || return 1
  jq --arg v "$vmid" '.seenBy = ((.seenBy // []) + [$v] | unique)' "$1" >"$tmp" 2>/dev/null \
    || { rm -f "$tmp"; return 1; }
  printf '%s\n' "$tmp"
}

# The files of this box's unread shared mail, a line each. One `jq` reads them all; it stops at a file
# it cannot read, and then each is read by itself.
unread_shared() {
  local f found
  if found="$(jq -r --arg v "$vmid" "select($for_me_unseen) | input_filename" "$box"/*.json 2>/dev/null)"; then
    [ -z "$found" ] || printf '%s\n' "$found" | uniq
    return 0
  fi
  for f in "$box"/*.json; do
    [ -e "$f" ] || continue
    jq -e --arg v "$vmid" "$for_me_unseen" "$f" >/dev/null 2>&1 && printf '%s\n' "$f"
  done
}

# Takes this box's unread shared mail, at most `$2` messages: each is added to `out` as the jq filter
# `$1` renders it, and none is marked. `mark_taken`, called once `out` is printed, marks
# them. In that order because the session a hook runs for can end while this script does, and mail
# marked but not printed would be told by nobody (SKEIN-2092). So a print that finds nobody reading
# ends the script there, with nothing marked. The mailbox lock is held from here to `mark_taken`.
# Fails when it cannot be had.
files=(); copies=(); out=""
take_shared() { # $1 = jq filter rendering a message, $2 = the most to take
  local f copy line unread=()
  lock_ready || return 1
  # Looked for before the lock is taken, which every box of the repo waits on: a mailbox holds a
  # month of messages. `marked_copy` asks again of each under it.
  mapfile -t unread < <(unread_shared)
  [ "${#unread[@]}" -gt 0 ] || return 0
  { exec 8<"$lock"; } 2>/dev/null || return 1
  flock -w 5 8 || return 1
  trap '[ "${#copies[@]}" -eq 0 ] || rm -f "${copies[@]}"' EXIT
  for f in "${unread[@]}"; do
    [ "${#files[@]}" -lt "$2" ] || break
    [ -e "$f" ] || continue
    copy="$(marked_copy "$f")" || continue
    line="$(jq -r "$1" "$copy" 2>/dev/null)" || { rm -f "$copy"; continue; }
    files+=("$f"); copies+=("$copy")
    out="$out$line
"
  done
}
mark_taken() {
  local i
  [ "${#files[@]}" -eq 0 ] || for i in "${!files[@]}"; do mv "${copies[$i]}" "${files[$i]}"; done
  copies=()
  { exec 8<&-; } 2>/dev/null
}

case "$cmd" in
  send)
    to=""; kind="note"; body=""; body_file=""; branch="$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo '?')"
    while [ $# -gt 0 ]; do
      case "$1" in
        --to) to="$2"; shift 2;;
        --kind) kind="$2"; shift 2;;
        --body) body="$2"; shift 2;;
        --body-file) body_file="$2"; shift 2;;
        --branch) branch="$2"; shift 2;;
        *) echo "unknown arg: $1" >&2; exit 2;;
      esac
    done
    # --body-file avoids the caller's shell mangling backticks/$/! in --body TEXT — read the raw
    # bytes from a file (or stdin, "-") instead of a shell-interpolated argument.
    if [ -n "$body_file" ]; then
      if [ "$body_file" = "-" ]; then
        body="$(cat 2>/dev/null)"
      else
        body="$(cat "$body_file" 2>/dev/null)"
      fi
    fi
    [ -z "$body" ] && { echo "send: --body or --body-file required" >&2; exit 2; }
    # One box of this repo, by name, and nothing wider (SKEIN-1618). Refused here, loudly, because
    # a message written to an address no reader delivers would read as sent and reach nobody.
    case "$to" in
      "")
        echo "send: --to <box> required: mail goes to one box of this repo, by name" >&2; exit 2;;
      broadcast|all-projects|project:*)
        echo "send: '$to' is not an address any more, and nothing was sent. Mail goes to one box of this repo, by name (--to <box>). To reach a running box, in this repo or another, use SendMessage; ListAgents names them." >&2
        exit 2;;
    esac
    # A name that is not a box of this repo is refused too (SKEIN-1682). Mail stops at the repo, so
    # mail to a box of another repo used to be written here, read as sent, and reach nobody; `list`
    # only flagged it afterwards. Asked of the same list `recipient_gone` reads, and let through
    # when that cannot be read, which is not the same answer as "no such box".
    boxes="$(registered_boxes)"
    if [ -n "$boxes" ] && [ "$boxes" != "[]" ] &&
      ! jq -en --arg t "$to" --argjson b "$boxes" '$b | index($t) != null' >/dev/null 2>&1; then
      echo "send: '$to' is not a box of this repo, and nothing was sent. Mail stops at the repo: reach a box of another repo with SendMessage while it is running (ListAgents names them); one that is not running cannot be reached until it starts. A box made in the last minute may not be listed yet: try again in a minute." >&2
      exit 2
    fi
    id="$(date -u +%s%N 2>/dev/null || echo 0)-$vmid-$$"
    f="$box/$id.json"
    tmp="$(mktemp "$box/.mail.XXXXXX" 2>/dev/null)" || exit 1
    jq -n --arg from "$vmid" --arg to "$to" --arg kind "$kind" --arg branch "$branch" \
          --arg body "$body" --arg t "$(ts)" \
          '{from:$from, to:$to, kind:$kind, branch:$branch, body:$body, ts:$t, seenBy:[]}' \
          > "$tmp" 2>/dev/null && mv "$tmp" "$f" \
          && echo "sent → $to [$kind]: $body" || { rm -f "$tmp"; echo "send failed" >&2; exit 1; }
    ;;

  inbox|stop-check)
    if [ "$cmd" = "stop-check" ]; then
      payload="$(cat 2>/dev/null || true)"
      # A Stop hook that already caused a continuation must not block recursively.
      printf '%s' "$payload" | jq -e '.stop_hook_active == true' >/dev/null 2>&1 && exit 0
    fi
    # **The name is shown with the fact that nobody checked it.** A name rendered as a name is
    # how one box speaks as another — or as the owner.
    take_shared "$as_a_boxs"'"  • [\(.kind // "note" | token)] from \(.from // "?" | token) (a box; this name is not checked) on \(.branch // "?" | token):\(.body // "" | quoted)"' 1000000
    found="${#files[@]}"
    # And the owner's, from the directory no box can write. Read after the shared ones so that a
    # flood of box mail cannot push them off a screen — they are last, which is where the eye ends.
    told=()
    if [ -d "$own" ]; then
      for f in "$own"/*.json; do
        [ -e "$f" ] || continue
        id="$(basename "$f")"
        # Delivered-once is remembered here rather than in the file, because the file is read-only
        # to this box by design. `grep -Fx` so an id is matched whole and not as a prefix.
        grep -Fxq "$id" "$seen_file" 2>/dev/null && continue
        jq -e --arg v "$vmid" "$owner_for_me" "$f" >/dev/null 2>&1 || continue
        # Named for whose words they are: the owner's, answered or typed, or skein's own note or refusal.
        line="$(jq -r '(if .kind == "message" or (.kind == "answer" and .answers.state? != "refused")
            then "the owner" else "skein" end) as $who
          | "  • [\(.kind // "note")] from \($who): \(.body // "")"' "$f" 2>/dev/null)" || continue
        told+=("$id")
        found=$((found+1))
        out="$out$line
"
      done
    fi
    # Printed, and only then marked, the owner's as the boxes' (`take_shared`).
    if [ "$found" -gt 0 ]; then
      if [ "$cmd" = "stop-check" ]; then
        printf '%s\n%s' "[mailbox] you have $found unread hand-off(s) — read them before stopping:" "$out" >&2 || exit 2
      else
        printf '%s\n%s' "[mailbox] unread hand-off for $vmid:" "$out" || exit 0
      fi
    fi
    mark_taken
    [ "${#told[@]}" -eq 0 ] || printf '%s\n' "${told[@]}" >> "$seen_file" 2>/dev/null || true
    prune_seen 30 0
    [ "$cmd" = "stop-check" ] && [ "$found" -gt 0 ] && exit 2
    ;;

  wake)
    # The shared mail an idle session is woken with (the plugin's wake.ts, SKEIN-1468): taken and
    # marked as `inbox` takes it, so each message is delivered once by whichever of the three runs
    # first. One JSON object a line, `{from, body, cut}`, the sender's claimed name cut to 64
    # characters and the body to 2048, `cut` saying whether the body was. At most 10 messages a run,
    # so the output stays well inside what the caller reads: the rest wait for the next run or the
    # turn-boundary hooks. The owner's inbox is not read here; wake.ts reads it itself, because only
    # some of its answers wake a session (`docs/designs/one-outbox.md` §2.7).
    take_shared '(.body // "" | tostring) as $b
      | {from: ((.from // "?") | tostring | .[0:64]), body: $b[0:2048], cut: (($b | length) > 2048)}
      | tojson' 10 || exit 0
    printf '%s' "$out" || exit 0
    mark_taken
    ;;

  senders)
    # What skein's plugin says is waiting while a used-up usage limit holds this box's wakes
    # (wake.ts `tellHeld`): whose, never the words. Read-only and without the lock, as `unread` is.
    mapfile -t unread < <(unread_shared)
    [ "${#unread[@]}" -eq 0 ] || jq -r "$as_a_boxs"'.from // "?" | token | .[0:64]' "${unread[@]}" 2>/dev/null
    ;;

  unread)
    # Read-only, so it takes no lock: a message marked while this counts is off by one until the
    # next count, and nothing is marked or pruned here. A count must never deliver mail
    # itself (SKEIN-1362): delivery is the turn-boundary hooks'.
    n=0
    for f in "$box"/*.json; do
      [ -e "$f" ] || continue
      jq -e --arg v "$vmid" "$for_me_unseen" "$f" >/dev/null 2>&1 && n=$((n+1))
    done
    if [ -d "$own" ]; then
      for f in "$own"/*.json; do
        [ -e "$f" ] || continue
        grep -Fxq "$(basename "$f")" "$seen_file" 2>/dev/null && continue
        jq -e --arg v "$vmid" "$owner_for_me" "$f" >/dev/null 2>&1 && n=$((n+1))
      done
    fi
    echo "$n"
    ;;

  list)
    boxes="$(registered_boxes)"
    for f in "$box"/*.json; do
      [ -e "$f" ] || { echo "(empty)"; break; }
      gone=""
      recipient_gone "$f" "$boxes" && gone="  (that box no longer exists; this is never delivered or pruned)"
      jq -e "$retired_address" "$f" >/dev/null 2>&1 && gone="  (not an address any more; this is delivered to nobody and pruned with age)"
      jq -r --arg gone "$gone" "$as_a_boxs"'"[\(.ts | token)] \(.from | token)→\(.to | token) [\(.kind | token)] \(.branch | token)  seenBy=\(.seenBy // [] | token)\($gone):\(.body // "" | quoted)"' "$f" 2>/dev/null || true
    done
    ;;

  prune)
    days="${1:-14}"
    prune_seen "$days" 1
    ;;

  *) echo "usage: mailbox.sh {send|inbox|stop-check|wake|senders|unread|list|prune}" >&2; exit 2;;
esac
exit 0

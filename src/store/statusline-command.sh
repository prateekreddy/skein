#!/usr/bin/env bash
# Claude Code status line: context window + rate limits, with usage bars that
# also show the projected end-of-window level, and the box's disk, memory and CPU in use.
# Refresh via statusLine.refreshIntervalMs.

input=$(cat)

# ── helpers ───────────────────────────────────────────────────────────────────

repeat_char() {
  local char="$1" n="$2" out="" i=0
  while [ "$i" -lt "$n" ]; do out="${out}${char}"; i=$(( i + 1 )); done
  printf '%s' "$out"
}

# make_bar <pct 0-100> <proj_pct 0-100> <width> : solid to pct, hatched to proj, empty after
make_bar() {
  local pct="${1:-0}" proj="${2:-0}" width="${3:-12}"
  pct=$(( pct > 100 ? 100 : pct ))
  proj=$(( proj > 100 ? 100 : proj ))
  local filled=$(( pct * width / 100 ))
  local pfilled=$(( proj * width / 100 ))
  [ "$pfilled" -lt "$filled" ] && pfilled=$filled
  repeat_char "█" "$filled"
  repeat_char "▒" "$(( pfilled - filled ))"
  repeat_char "░" "$(( width - pfilled ))"
}

RED='\033[0;31m'; YEL='\033[0;33m'; GRN='\033[0;32m'; DIM='\033[2m'; BLD='\033[1m'; RST='\033[0m'

color_for_pct() {  # green < 60, yellow 60-80, red >= 80
  local p="$1"
  if   [ "$p" -ge 80 ]; then printf '%s' "$RED"
  elif [ "$p" -ge 60 ]; then printf '%s' "$YEL"
  else                       printf '%s' "$GRN"
  fi
}

fmt_tokens() {  # 1234567 → 1.2M, 12345 → 12.3k
  local n="$1"
  if   [ "$n" -ge 1000000 ]; then awk "BEGIN{printf \"%.1fM\", $n/1000000}"
  elif [ "$n" -ge 1000 ];    then awk "BEGIN{printf \"%.1fk\", $n/1000}"
  else                            printf '%s' "$n"
  fi
}

fmt_left() {  # seconds → "3d15h" / "1h4m" / "12m" / "resetting"
  local s="$1"
  [ "$s" -le 0 ] && { printf 'resetting'; return; }
  local d=$(( s / 86400 )) h=$(( (s % 86400) / 3600 )) m=$(( (s % 3600) / 60 ))
  if   [ "$d" -gt 0 ]; then printf '%dd%dh left' "$d" "$h"
  elif [ "$h" -gt 0 ]; then printf '%dh%dm left' "$h" "$m"
  else                      printf '%dm left' "$m"
  fi
}

now=${SKEIN_STATUSLINE_NOW:-$(date +%s)}

# limit_block <LABEL> <pct> <resets_at> <window_secs> : a "5H ▓▒░ 79%→100% 3d15h left" segment
limit_block() {
  local label="$1" pct="$2" reset="$3" window="$4"
  { [ -z "$pct" ] || [ -z "$reset" ]; } && return
  local int; int=$(printf '%.0f' "$pct")
  local left=$(( reset - now ))
  local elapsed=$(( window - left )); [ "$elapsed" -le 0 ] && elapsed=1

  # Linear projection to the end of the provider-reported window. Projected level can exceed
  # 100% (e.g. 79%→165%) — that overshoot is the signal.
  # The number/colour use the true value; the bar itself clamps to full (make_bar).
  local proj=$int
  if [ "$int" -gt 0 ]; then
    proj=$(awk "BEGIN{printf \"%.0f\", ($int/$elapsed)*$window}")
  fi

  # Colour by the worse of current vs projected — so "will blow the cap" reads red
  # even while current usage still looks calm.
  local worst=$(( proj > int ? proj : int ))
  local col; col=$(color_for_pct "$worst")
  local bar; bar=$(make_bar "$int" "$proj" 12)
  printf '%s' "${DIM}${label}${RST}  ${col}${bar}${RST} ${BLD}${int}%${RST}→${proj}% ${DIM}$(fmt_left "$left")${RST}"
}

# ── parse JSON ────────────────────────────────────────────────────────────────

ctx_used=$(  echo "$input" | jq -r '.context_window.used_percentage     // empty')
ctx_total=$( echo "$input" | jq -r '.context_window.context_window_size // 0')
ctx_tokens=$(echo "$input" | jq -r '.context_window.total_input_tokens  // 0')

five_pct=$(  echo "$input" | jq -r '.rate_limits.five_hour.used_percentage // empty')
five_reset=$(echo "$input" | jq -r '.rate_limits.five_hour.resets_at       // empty')
week_pct=$(  echo "$input" | jq -r '.rate_limits.seven_day.used_percentage // empty')
week_reset=$(echo "$input" | jq -r '.rate_limits.seven_day.resets_at       // empty')

# Keep the limits on disk: Claude Code hands them to a status line on stdin and writes
# them nowhere else. The cockpit rail's limit gauges are this file, read from every box
# by the server (skein-server's claude_limits; tests/server/limits.rs runs this script
# and reads the rail back). The display below does not depend on it.
if [ -d "${HOME:-/tmp}/.claude" ]; then
  printf '{"written_at":%s,"five_pct":%s,"five_reset":%s,"week_pct":%s,"week_reset":%s,"ctx_pct":%s}\n' \
    "$now" "${five_pct:-null}" "${five_reset:-null}" "${week_pct:-null}" "${week_reset:-null}" \
    "$(echo "$input" | jq -r '.context_window.used_percentage // null')" \
    > "${HOME:-/tmp}/.claude/rate-limits.json" 2>/dev/null
fi

model=$(     echo "$input" | jq -r '.model.display_name // .model.id // empty')
model="${model// context)/)}"   # "Opus 4.8 (1M context)" → "Opus 4.8 (1M)"
model="${model// (/(}"          # → "Opus 4.8(1M)"
cost=$(      echo "$input" | jq -r '.cost.total_cost_usd // empty')

# ── context block ─────────────────────────────────────────────────────────────

ctx_line=""
if [ -n "$ctx_used" ]; then
  ctx_pct=$(printf '%.0f' "$ctx_used")
  ctx_col=$(color_for_pct "$ctx_pct")
  ctx_bar=$(make_bar "$ctx_pct" "$ctx_pct" 12)
  ctx_line="${DIM}CTX${RST} ${ctx_col}${ctx_bar}${RST} ${BLD}${ctx_pct}%${RST} ${DIM}$(fmt_tokens "$ctx_tokens")/$(fmt_tokens "$ctx_total")${RST}"
fi

five_line=$(limit_block "5H" "$five_pct" "$five_reset" 18000)
week_line=$(limit_block "7D" "$week_pct" "$week_reset" 604800)
cost_line=""
[ -n "$cost" ] && cost_line="${DIM}\$$(printf '%.2f' "$cost")${RST}"
model_line=""
[ -n "$model" ] && model_line="${DIM}${model}${RST}"

# ── the box's own resources ───────────────────────────────────────────────────
# Disk, memory and CPU in use, from the resource signal skein writes into this box every 60 s
# (`$SKEIN_STATE/signals/resources.json`; SKEIN_STATE is exported by the launcher before the agent
# starts). No signal, no jq, or a figure missing: that segment is left out, and nothing is said.

gib() { awk "BEGIN{printf \"%.1f\", $1/$2}"; }  # gib <n> <units per GiB>

pct_of() { awk "BEGIN{printf \"%.0f\", 100*$1/$2}"; }

# level <LABEL> <used> <limit> <units per GiB> : "DISK 10.3/25.0G", coloured by how full
level() {
  local label="$1" used="$2" limit="$3" per="$4"
  [ -z "$used" ] && return
  if [ -n "$limit" ] && [ "$limit" != 0 ]; then
    local col; col=$(color_for_pct "$(pct_of "$used" "$limit")")
    printf '%s' "${DIM}${label}${RST} ${col}$(gib "$used" "$per")${RST}${DIM}/$(gib "$limit" "$per")G${RST}"
  else
    printf '%s' "${DIM}${label}${RST} $(gib "$used" "$per")G"
  fi
}

disk_line=""; mem_line=""; cpu_line=""
signal="${SKEIN_STATE:+$SKEIN_STATE/signals/resources.json}"
if [ -n "$signal" ] && [ -r "$signal" ] && command -v jq >/dev/null 2>&1; then
  figures=$(jq -r '[.disk.mb, .disk.limit_mb, .memory.anon, .memory.high, .cpu.cores]
                   | map(if type == "number" then tostring else "" end) | join(",")' \
              "$signal" 2>/dev/null)
  IFS=, read -r disk_mb disk_limit mem_anon mem_high cpu_cores <<< "$figures"
  disk_line=$(level "DISK" "$disk_mb" "$disk_limit" 1024)
  mem_line=$(level "MEM" "$mem_anon" "$mem_high" 1073741824)
  [ -n "$cpu_cores" ] && cpu_line="${DIM}CPU${RST} $(awk "BEGIN{printf \"%.1f\", $cpu_cores}") ${DIM}cores${RST}"
fi

# ── assemble ──────────────────────────────────────────────────────────────────

parts=()
[ -n "$ctx_line"  ] && parts+=("$ctx_line")
[ -n "$five_line" ] && parts+=("$five_line")
[ -n "$week_line" ] && parts+=("$week_line")
[ -n "$disk_line" ] && parts+=("$disk_line")
[ -n "$mem_line"  ] && parts+=("$mem_line")
[ -n "$cpu_line"  ] && parts+=("$cpu_line")
[ -n "$cost_line" ] && parts+=("$cost_line")
[ -n "$model_line" ] && parts+=("$model_line")

out=""; sep="${DIM} │ ${RST}"
for part in "${parts[@]}"; do
  if [ -z "$out" ]; then out="$part"; else out="${out}${sep}${part}"; fi
done

printf '%b\n' "$out"

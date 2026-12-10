#!/usr/bin/env bash
# agent-guide.sh — take skein's old block out of a runtime's instruction file, and nothing else.
#
# Until SKEIN-1615 this wrote the shared-home rules between the two markers below into
# `~/.claude/CLAUDE.md`, a second copy of what skein's plugin already puts in the system prompt.
# The box guide's one source is now `src/plugin/guide/box-guide.md`, so this removes the block a
# box's file still carries and leaves every other line of it, the owner's own, as it was.
set -euo pipefail

store="${1:-}"
relative="${2:-}"
override="${3:-}"
[ -d "$store" ] || { echo "[skein-agent-guide] store unavailable" >&2; exit 1; }
case "$relative" in ""|/*|..|../*|*/..|*/../*) echo "[skein-agent-guide] unsafe instruction path" >&2; exit 1 ;; esac
case "$override" in /*|..|../*|*/..|*/../*) echo "[skein-agent-guide] unsafe override path" >&2; exit 1 ;; esac

begin='<!-- skein:shared-home:start -->'
end='<!-- skein:shared-home:end -->'
for target in "$HOME/$relative" ${override:+"$HOME/$override"}; do
  [ -f "$target" ] && grep -Fxq -- "$begin" "$target" || continue
  tmp="$(mktemp "$(dirname "$target")/.agent-guide.XXXXXX")"
  # The block as the old writer put it: one blank line before the start marker, then the block.
  awk -v begin="$begin" -v end="$end" '
    $0 == begin { inside=1; if (held) held=0; next }
    $0 == end { inside=0; next }
    inside { next }
    held { print ""; held=0 }
    $0 == "" { held=1; next }
    { print }
    END { if (held) print "" }
  ' "$target" >"$tmp"
  if cmp -s "$tmp" "$target"; then rm -f "$tmp"; else mv "$tmp" "$target"; fi
done

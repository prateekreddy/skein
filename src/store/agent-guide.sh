#!/usr/bin/env bash
# agent-guide.sh — keep skein's blocks in a runtime's instruction file right, and nothing else.
#
#   agent-guide.sh <store> <instruction file> [override file] [plugin dir] [guide file]
#
# Until SKEIN-1615 this wrote the shared-home rules between the `shared-home` markers below into
# `~/.claude/CLAUDE.md`, a second copy of what skein's plugin already puts in the system prompt.
# That block is only ever taken out now.
#
# The box guide's one source is `src/plugin/guide/box-guide.md`, which the plugin's hooks module
# puts in the system prompt (`hooks/guide.ts`). A session whose hooks module will not load gets
# no guide that way (SKEIN-1661), so for it this writes the same file, byte for byte, between the
# `box-guide` markers at the top of the instruction file; for a session whose module will load it
# takes that block out, so the model never reads the guide twice. Which it is, is read off what
# the session will load, never told: `plugin dir` is the plugin the caller is about to pass to
# `--plugin-dir` (the module loads only if its `hooks/hooks.json` names one, and only the full
# variant's does), and the account's `tengu_plugin_hooks_modules` as Claude Code last cached it in
# `~/.claude.json` (off there, the module is left out; nothing cached, the build's default, on,
# stands). A caller that does not know which plugin the session gets passes none, and the guide
# block is left as it is.
#
# Every line of the file that is not one of skein's blocks is the owner's, and is kept byte for
# byte: the blocks are cut out by byte offset, not rewritten line by line.
set -euo pipefail

store="${1:-}"
relative="${2:-}"
override="${3:-}"
plugin="${4:-}"
guide="${5:-}"
[ -d "$store" ] || { echo "[skein-agent-guide] store unavailable" >&2; exit 1; }
case "$relative" in ""|/*|..|../*|*/..|*/../*) echo "[skein-agent-guide] unsafe instruction path" >&2; exit 1 ;; esac
case "$override" in /*|..|../*|*/..|*/../*) echo "[skein-agent-guide] unsafe override path" >&2; exit 1 ;; esac

old_begin='<!-- skein:shared-home:start -->'
old_end='<!-- skein:shared-home:end -->'
begin='<!-- skein:box-guide:start -->'
end='<!-- skein:box-guide:end -->'

# Print FILE without the first BEGIN..END block in it and the blank line on one side of it
# (`before`: the one just above BEGIN, as the old writer put it; `after`: the one just below END, as
# this one does). Everything else is copied by byte range, so a file with no final newline keeps it.
cut_block() {
  local file="$1" b="$2" e="$3" side="$4" first last total skip_to
  first="$(awk -v b="$b" '$0 == b { print NR; exit }' "$file")"
  [ -n "$first" ] || { cat -- "$file"; return; }
  last="$(awk -v e="$e" -v f="$first" 'NR > f && $0 == e { print NR; exit }' "$file")"
  [ -n "$last" ] || { cat -- "$file"; return; }
  if [ "$side" = before ] && [ "$first" -gt 1 ] && [ -z "$(sed -n "$((first - 1))p" -- "$file")" ]; then
    first=$((first - 1))
  fi
  if [ "$side" = after ] && [ -z "$(sed -n "$((last + 1))p" -- "$file")" ] \
    && [ "$(wc -l <"$file")" -gt "$last" ]; then
    last=$((last + 1))
  fi
  head -n "$((first - 1))" -- "$file"
  skip_to="$(head -n "$last" -- "$file" | wc -c)"
  total="$(wc -c <"$file")"
  [ "$skip_to" -lt "$total" ] && tail -c +"$((skip_to + 1))" -- "$file"
  return 0
}

# Whether the session the caller is about to start will load skein's hooks module: `on`, `off`,
# or `unknown` when the caller named no plugin.
hooks_module() {
  [ -n "$plugin" ] || { echo unknown; return; }
  grep -Eq '"modules"[[:space:]]*:' "$plugin/hooks/hooks.json" 2>/dev/null || { echo off; return; }
  if [ -f "$HOME/.claude.json" ] && command -v python3 >/dev/null 2>&1 \
    && python3 -c 'import json, sys
flags = json.load(open(sys.argv[1])).get("cachedGrowthBookFeatures") or {}
sys.exit(0 if flags.get("tengu_plugin_hooks_modules") is False else 1)' "$HOME/.claude.json" 2>/dev/null
  then
    echo off
    return
  fi
  echo on
}

hooks="$(hooks_module)"
if [ "$hooks" = off ] && [ ! -r "$guide" ]; then
  echo "[skein-agent-guide] this session loads no hooks module and the box guide is unreadable at ${guide:-(none given)}; leaving the instruction file's guide as it is" >&2
  hooks=unknown
fi

for target in "$HOME/$relative" ${override:+"$HOME/$override"}; do
  if [ "$target" = "$HOME/$relative" ] && [ "$hooks" = off ]; then
    mkdir -p "$(dirname "$target")"
    [ -f "$target" ] || : >"$target"
  fi
  [ -f "$target" ] || continue
  tmp="$(mktemp "$(dirname "$target")/.agent-guide.XXXXXX")"
  mine="$(mktemp "$(dirname "$target")/.agent-guide.XXXXXX")"
  cut_block "$target" "$old_begin" "$old_end" before >"$mine"
  if [ "$hooks" = unknown ]; then
    cat -- "$mine" >"$tmp"
  else
    cut_block "$mine" "$begin" "$end" after >"$tmp"
    # Only the instruction file gets the guide; the override is one the owner made, and is read
    # beside it, so a copy there would be the second.
    if [ "$hooks" = off ] && [ "$target" = "$HOME/$relative" ]; then
      cat -- "$tmp" >"$mine"
      {
        printf '%s\n' "$begin"
        cat -- "$guide"
        [ -z "$(tail -c 1 -- "$guide")" ] || printf '\n'
        printf '%s\n\n' "$end"
        cat -- "$mine"
      } >"$tmp"
    fi
  fi
  rm -f "$mine"
  if cmp -s "$tmp" "$target"; then rm -f "$tmp"; else mv "$tmp" "$target"; fi
done

#!/usr/bin/env bash
# sync-install.sh — wire this box to the `sync` work tracker, and install the discipline for it.
#
# Runs from skein's read-only plugin under the fleet root's `.skein` (SKEIN-1149), which the launcher
# rewrites on every start and heal. That is deliberately not the kit: a kit only reaches boxes
# created after it changed, and the whole point is that an EXISTING box can be wired up too, so a box
# picks up a newer version of this script by doing nothing. It used to run from the store's
# `skein/bin/`, which is just as live but which every box of the repo can write, so one box could
# choose what a sibling runs as it starts. The store still gets a copy, which nothing skein runs uses.
#
# Runs from two places, and must behave the same in both:
#   - the kit's startup hook, on every box start (silently does nothing until credentials exist);
#   - `skein::sync_provision_box`, right after it writes those credentials.
#
# The `sync` MCP server is upstream's PLUGIN's, signed in over OAuth — unless skein placed a token
# in this box, and then it is a user-scope entry that reads that token (SKEIN-1650). Never both: see
# "the box's own token" below for how the plugin's is skipped.
#
# Installs three things, and only AFTER the tools exist:
#   - a "Work tracking" section in CLAUDE.md (and so in AGENTS.md) — always in context, because
#     "claim before you start" has to fire when the agent was not thinking about tools at all;
#   - a memory, so the rules that must fire unprompted survive into a fresh session;
#   - the `work-tracking` skill — but only where the plugin is not already shipping it.
# An instruction to "call capture" in a box with no sync server is a rule the agent cannot follow
# and will learn to read past, which is worse than no instruction at all.
#
# ONCE per box, then hands off. Non-destructive copying is not enough on its own: after setup the box
# owns all of this, and owning it includes deleting the parts it does not want. A script that
# re-asserts on every start makes an edit the box cannot make stick. SKEIN_SYNC_FORCE=1 re-applies —
# that is how a rotated token gets installed.
#
# Fail-soft throughout: this runs during startup, and a work-tracking problem must never stop a box.
set -uo pipefail

# Every `claude` call below reaches the network, and this script is the LAST thing box provisioning
# runs — so anything unbounded here is unbounded in the caller's deadline. It was: the marketplace
# `add`/`install` branch had no limit while the `update` branch beside it had one, and a fleet with no
# GitHub token sat on a credential prompt until provisioning was killed. The box came up anyway, its
# startup marker was never written, and the next agent launch read that as "box setup failed".
#
# **A per-call bound is not a bound.** Four calls of 150s is ten minutes, and the startup that
# invoked this has less than that. So the budget is the SCRIPT's, one deadline, and each call spends
# what is left of it — the same shape `fleet-agent.py` uses for the request it is serving.
#
# Refusing outright when there is no `timeout(1)` rather than falling back to running unbounded: the
# fallback is the bug. A box is a GNU userland and has it; anywhere that does not, a tracker this
# script could not wire is the box we had yesterday, which is what fail-soft means here.
SYNC_BUDGET="${SKEIN_SYNC_BUDGET:-240}"
sync_deadline=$(( $(date +%s) + SYNC_BUDGET ))
# No single call gets the whole budget: one stuck clone would otherwise spend every second the
# later steps need, and the box would end up with a marketplace and no registration.
SYNC_CALL_MAX=120
claude_bounded() {
  local left
  if ! command -v timeout >/dev/null 2>&1; then
    echo "[sync] no timeout(1) here, so a network call cannot be bounded — skipping rather than \
risking an unbounded startup" >&2
    return 1
  fi
  left=$(( sync_deadline - $(date +%s) ))
  if [ "$left" -le 0 ]; then
    echo "[sync] out of time; the rest is left for the next start" >&2
    return 1
  fi
  [ "$left" -le "$SYNC_CALL_MAX" ] || left="$SYNC_CALL_MAX"
  # `-k` because SIGTERM is a request, not a guarantee. Without it a `claude` that declines to
  # die leaves this call unbounded, the script sails past its own deadline, and the caller's
  # outer timeout is what finally lands — which is how a 210s budget was observed spending
  # exactly 240.
  timeout -k 5 "$left" claude "$@"
}

# Fail rather than ask. The marketplace is cloned over HTTPS (below), and git's default for a
# missing login is to PROMPT — on a stdin that is a pipe, which is a wait with nothing at the other
# end of it. This turns that wait into an error, which is a thing this script can report and
# recover from. And never over ssh: skein speaks only HTTPS to git hosts
# (docs/decisions/https-only.md), so a `marketplace update` of one added over ssh before fails at
# once instead of reaching for a key the box does not have.
export GIT_TERMINAL_PROMPT=0
export GIT_ALLOW_PROTOCOL=https:http:file


project="${WORKSPACE_DIR:-}"
[ -n "$project" ] || project="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
# The store, found through box-self.sh beside this script (SKEIN-1174), as every script skein
# ships into a box finds it. Two copies of this one exist — the store's own and skein's read-only
# plugin's, which is the one skein runs (SKEIN-1149) — and both ask the same question. Empty when
# there is none, and nothing below writes anywhere then: the checkout's own `.claude` is not a store.
self="$(cd "$(dirname "$0")" 2>/dev/null && pwd)"
store=""
if . "$self/box-self.sh" 2>/dev/null; then
  store="$(skein_box_store "$project")" || store=""
fi
src="${store:+$store/skein/sync}"

# Credentials: the environment first, then the box-private file skein writes. Never the store — the
# agent token is a bearer credential and the store is mounted live into every box for this repo.
cred="$HOME/.config/sync/env"
# shellcheck disable=SC1090
[ -r "$cred" ] && . "$cred" 2>/dev/null
url="${SYNC_GATEWAY_URL:-}"

# The URL is what makes a box wired. A placed token, read further down, decides only how the box
# signs in: with it, or over the plugin's OAuth.
#
# The URL can arrive three ways, in order of how specific they are: the box's own credential file,
# an environment override, then the repo-wide gateway the host publishes into the store. The last is
# what makes wiring a repo one action — every box of it reads the same file on start.
#
# Read here and written into this box's OWN `~/.claude/settings.json` further down, rather than left
# for Claude Code to pick up from the store's settings: project-scope `env` does not reach the
# plugin's `.mcp.json`. Measured, not assumed — with the variable set only in project settings, the
# plugin still resolved to the default gateway compiled into it. User scope does work.
#
# **What skein wrote is recorded, beside the file it wrote it into** (SKEIN-1343), so a URL skein put
# there can be told from one a person set by hand. Two things need that. A box whose repo is no
# longer wired must lose the URL skein gave it, or its plugin goes on reaching the old gateway; and a
# session's environment carries `~/.claude/settings.json`'s `env`, so under Claude Code
# `$SYNC_MCP_URL` is usually skein's own earlier write read back, not an override. Taken as one, it
# would keep the old gateway alive for ever and hide the repo's gateway file behind it. A value equal
# to the record is that echo and is passed over; any other value is a person's, and is honoured.
url_record="$HOME/.claude/skein-sync-url"
written="$(sed -n '1p' "$url_record" 2>/dev/null)"
url_is_skeins="yes"
if [ -z "$url" ] && [ -n "${SYNC_MCP_URL:-}" ] && [ "$SYNC_MCP_URL" != "$written" ]; then
  url="$SYNC_MCP_URL"
  url_is_skeins="no"
fi
[ -n "$url" ] || [ -z "$src" ] || url="$(sed -n '1s/[[:space:]]*$//p' "$src/gateway" 2>/dev/null)"

# Take back the `SYNC_MCP_URL` skein wrote, and only that one: a value that differs from the record
# was set or changed by hand, and it stays. Merged like the write below, and fail-soft like it.
unset_sync_url() {
  python3 - "$HOME/.claude/settings.json" "$1" <<'PY' 2>/dev/null
import json, os, sys, tempfile
path, ours = sys.argv[1], sys.argv[2]
try:
    with open(path) as f:
        data = json.load(f)
except FileNotFoundError:
    sys.exit(0)
except Exception:
    sys.exit(1)
env = data.get("env") if isinstance(data, dict) else None
if not isinstance(env, dict) or env.get("SYNC_MCP_URL") != ours:
    sys.exit(0)
del env["SYNC_MCP_URL"]
if not env:
    del data["env"]
fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path))
with os.fdopen(fd, "w") as f:
    json.dump(data, f, indent=2)
os.replace(tmp, path)
PY
}

if [ -z "$url" ]; then
  # The common case at box startup. Quiet on purpose: a box with no tracker is not a broken box.
  # But a box that HAD one, from a repo since unwired, gives back the URL skein wrote for it.
  if [ -n "$written" ] && unset_sync_url "$written"; then
    rm -f "$url_record"
  fi
  exit 0
fi
if [ -z "$store" ]; then
  echo "[sync] this box's store could not be found, so the tracker was not installed" >&2
  exit 0
fi
if [ ! -d "$src" ]; then
  echo "[sync] $src is missing — restart the host server to refresh this store" >&2
  exit 0
fi

slug="$(printf '%s' "$project" | sed 's#/#-#g')"
state="$HOME/.local/state/skein"
stamp="$state/sync-$slug.done"

# --- the plugin, BEFORE the stamp gate ------------------------------------------------------------
#
# Ahead of the gate on purpose, and it is the only thing that is. The stamp means "this box owns its
# CLAUDE.md, its memory and its skill now" — earned, and re-asserting over it is exactly what that
# gate exists to prevent. The plugin is a different claim: upstream started shipping one after those
# boxes were wired, so it is not a re-assertion of something the box already owns, it is a thing the
# box never had. Behind the gate it would reach only boxes created from here on, which for an
# established fleet means none of them.
#
# It gets its own marker for the same reason the stamp exists: install once, then the box owns that
# too. A box that removes the plugin has made a decision, and a script that reinstalls it every
# start makes that decision unmakeable.
#
# Per box rather than per project, because `plugin install` is user-scoped — one box, one answer,
# whatever repo it is working in.
#
# **And kept beside the plugin, in `~/.claude`, because a marker must live where the thing it
# records lives** (SKEIN-1233). It used to be `~/.local/state/skein/sync-plugin.done`, and the
# launcher seeded a new box's `~/.local/state` by copying the sandbox's, which is the privileged
# box's own home (the launcher's seed list, until SKEIN-1234 removed it). So every box
# created after that box once installed the plugin arrived believing it had done so too, while its
# own `~/.claude`, where the plugin actually lives, had none: one box in eighteen had the plugin.
# That old marker is no longer read, because nothing can tell a copy of another box's from this
# box's own — so a box holding only the old one is asked afresh, and one that never had the plugin
# gets it. What this box has is read from Claude Code's own record of it, `installed_plugins.json`,
# first: a file test, not a subprocess, and not a claim anything else can make on the box's behalf.

# Which version this box is serving, read from the marketplace checkout the plugin loads from.
plugin_version() {
  sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
    "$HOME/.claude/plugins/marketplaces/sync/plugin/.claude-plugin/plugin.json" 2>/dev/null | head -1
}

# Keep it CURRENT, not merely present.
#
# The marker answers "does this box have the plugin", and that is the only question it should be
# answering. It was quietly answering "which version" as well: a box that installed once never looked
# again, so the fleet sat on 0.2.0 for months — the version whose lease monitor reads a session id
# Claude Code does not set, polls a file nothing writes, and therefore keeps no claim alive at all.
# Silently, which is the worst way for a guard to fail: everything looks armed. Presence stays a
# decision the box owns; the version is not a decision and must not be frozen by one.
#
# `marketplace update` is the whole mechanism — the marketplace checkout IS what the plugin loads
# from, so refreshing it refreshes the plugin. Time-boxed and fail-soft, because a box that cannot
# reach the marketplace must still start, with whatever it already has.
#
# Announced only when the version actually moves. A coordination plugin changing under you without a
# word is how a confusing morning starts, and silence is the default the rest of this script keeps.
refresh_plugin() {
  local before after
  before="$(plugin_version)"
  claude_bounded plugin marketplace update sync >/dev/null 2>&1 || return 0
  after="$(plugin_version)"
  if [ -n "$after" ] && [ "$before" != "$after" ]; then
    echo "[sync] plugin updated ${before:-none} -> $after" >&2
  fi
  return 0
}

# Where the plugin's marketplace is cloned from. Public, so HTTPS needs no credential.
SYNC_MARKETPLACE="https://github.com/prateekreddy/sync.git"

plugin="no"
plugin_marker="$HOME/.claude/skein-sync-plugin.done"
plugin_installed() {
  grep -q '"sync@sync"' "$HOME/.claude/plugins/installed_plugins.json" 2>/dev/null
}
mark_plugin() {
  mkdir -p "$HOME/.claude" 2>/dev/null && : > "$plugin_marker" 2>/dev/null
  return 0
}
if [ -z "${SKEIN_SYNC_FORCE:-}" ] && plugin_installed; then
  # Here, so the presence question is a file test rather than a subprocess. The version question
  # is not answerable from a file test, and is the one that went stale. Marked as well, because a
  # box that had the plugin before the marker moved has no marker yet, and without one its own
  # later removal would read as "never had it" and be undone at the next start.
  plugin="yes"
  mark_plugin
  command -v claude >/dev/null 2>&1 && refresh_plugin
elif [ -z "${SKEIN_SYNC_FORCE:-}" ] && [ -e "$plugin_marker" ]; then
  # Installed here once, and gone now: this box removed it, and that decision is its own. Not
  # "yes": the tools are not here, and what follows must not be told they are.
  :
elif command -v claude >/dev/null 2>&1; then
  # The plugin carries three things skein has no copy of and cannot write: the lease MONITOR, which
  # keeps a claim alive as a process rather than as an obligation the model must remember; the
  # session HOOKS (hand work back on exit, report what is still held on resume, fence `git push`
  # against a lapsed lease); and the skill, now three files where skein vendored one.
  #
  # The monitor is the one that matters most here. A box compacts constantly, and a lease kept alive
  # by "call heartbeat periodically" is a promise across a context boundary — upstream removed it for
  # exactly the failure it caused: the lease lapsed, another agent took the item, and the two
  # collided. A process cannot be talked out of running.
  #
  # Asked before installed, because a box may already have it by hand — the sync repo's own box does,
  # with its own OAuth grant. Reinstalling over that would be skein taking something that was not
  # its to take.
  if claude_bounded plugin list 2>/dev/null | grep -q 'sync@sync'; then
    plugin="yes"
    # Installed by hand, and still kept current. `marketplace update` pulls from whatever source that
    # marketplace was added from, so a box pointed at a local checkout stays pointed at it — this
    # updates the plugin without taking the decision of where it comes from.
    refresh_plugin
  # By its HTTPS URL, not the `owner/repo` shorthand, which the CLI may clone over ssh: the repo is
  # public (SKEIN-880), and a box scoped to its own repository has no forwarded ssh-agent, so an ssh
  # clone is the one way this install fails on every such box (SKEIN-1616). Fail-soft like
  # everything else here: a box without the plugin is the box we had yesterday.
  elif claude_bounded plugin marketplace add "$SYNC_MARKETPLACE" >/dev/null 2>&1 \
       && claude_bounded plugin install sync@sync >/dev/null 2>&1; then
    plugin="yes"
    echo "[sync] installed the sync plugin — lease monitor, session hooks and the skill" >&2
  else
    echo "[sync] could not install the sync plugin from $SYNC_MARKETPLACE, so this box has no tracker tools; it is tried again at the next start" >&2
  fi
  # Only on success, so a box that failed on a network blip tries again next start rather than
  # recording a plugin it does not have.
  [ "$plugin" = "yes" ] && mark_plugin
fi

# The gateway URL is a base; the MCP endpoint is /mcp under it. Accept either spelling so a pasted
# endpoint URL does not silently become /mcp/mcp.
url="$(printf '%s' "$url" | sed 's#/*$##')"
case "$url" in
  */mcp) ;;
  *) url="$url/mcp" ;;
esac

# Point the plugin's server at THIS fleet's gateway.
#
# The plugin declares its url as `${SYNC_MCP_URL:-<upstream's own>}`, so this variable is the
# supported seam and the only one that survives a plugin update — there is nothing to edit inside the
# plugin, and nothing to redo when it changes. The gateway URL still comes from the same place it
# always did: the connection configured in Settings, written into this box by `sync_provision_box`.
# What changed is where it lands, not where it comes from.
#
# `~/.claude/settings.json` is Claude Code's own and is bound private per box, so this is box-local
# and cannot leak one repo's gateway into another's. Merged rather than written: the file already
# carries marketplaces, enabled plugins and notification settings that are none of our business.
set_sync_url() {
  python3 - "$HOME/.claude/settings.json" "$1" <<'PY' 2>/dev/null
import json, os, sys, tempfile
path, url = sys.argv[1], sys.argv[2]
try:
    with open(path) as f:
        data = json.load(f)
    if not isinstance(data, dict):
        raise ValueError
except FileNotFoundError:
    data = {}
except Exception:
    # A settings file we cannot parse is one we must not rewrite: replacing it would take out
    # whatever Claude Code is keeping there. Failing here leaves the fallback below to register.
    sys.exit(1)
env = data.get("env")
if not isinstance(env, dict):
    env = {}
if env.get("SYNC_MCP_URL") == url:
    sys.exit(0)
env["SYNC_MCP_URL"] = url
data["env"] = env
os.makedirs(os.path.dirname(path), exist_ok=True)
fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path))
with os.fdopen(fd, "w") as f:
    json.dump(data, f, indent=2)
os.replace(tmp, path)
PY
}

# **Ahead of the stamp gate, as the plugin is, and for the same reason** (SKEIN-1340). The stamp
# guards what the box owns once it is set up — its CLAUDE.md block, memory and skill — and the
# gateway is none of those: it is the repo's connection, published in the store so that every box of
# the repo "picks the URL up by starting" (`publish_sync_gateway`). Behind the gate it never did for
# a stamped box: a box set up before this setting existed, one whose repo moved to another gateway,
# and every box whose `~/.local/state` was seeded with another box's stamps (SKEIN-1233) went on
# without it, and the plugin then reached its own built-in gateway, not this fleet's. It writes
# only when the value differs, so a box already pointed here is not touched.
url_set="no"
command -v claude >/dev/null 2>&1 && set_sync_url "$url" && url_set="yes"
# Recorded only when the URL is skein's to take back: one that came in by hand is not.
if [ "$url_set" = "yes" ] && [ "$url_is_skeins" = "yes" ]; then
  printf '%s\n' "$url" > "$url_record" 2>/dev/null || true
fi

# --- the box's own token, as the `sync` server's credential (SKEIN-1650) ---------------------------
#
# The plugin's server signs in over OAuth, and finishing that needs a browser a box does not have:
# a box wired after it started came up with the plugin and no tools. The owner chose (2026-12-10)
# that a box signs in with the token `sync_provision_box` mints into `~/.config/sync/env` instead.
#
# So this registers a user-scope `sync` server whose `headersHelper` reads that file each time
# Claude Code connects. The token stays in the 0600 file and never enters any config: the entry
# carries the COMMAND, and the command prints the header to Claude Code alone. A rotated token is
# picked up at the next connect, with nothing here rewritten.
#
# **Exactly one server, not two.** Claude Code skips a plugin's server whose URL matches a server
# configured by hand ("skipped — same command/URL as"), and it matches on the URL, not the name.
# Both URLs are written from `$url` in this one run — the plugin's through `SYNC_MCP_URL` above —
# which is why this is written only when that write succeeded. Measured with the pinned build: with
# the two equal `claude mcp list` shows the one `sync`; with them different it shows both. The
# plugin's hooks still fire, because they match `mcp__.*sync__claim`, and its lease monitor reads
# the watch URL a claim returns, not the credential.
#
# Ahead of the stamp gate, as the URL is: a box stamped before this existed is exactly the box this
# is for. Rewritten only when the entry differs from what it should be, so a start costs one file
# read. Only where the file holds a token: without one the plugin's own entry, and its OAuth, is
# what a box has, as before.
#
# `X-Sync-Session` comes from the same place the plugin's own entry takes it, a static header from
# the session's id, and from the helper as well when the helper can see that id.
SYNC_HEADERS_HELPER='f="$HOME/.config/sync/env"; [ -r "$f" ] || exit 1; SYNC_AGENT_TOKEN=; . "$f" >/dev/null 2>&1 || exit 1; case "$SYNC_AGENT_TOKEN" in ""|*[!A-Za-z0-9_.-]*) exit 1 ;; esac; s="${CLAUDE_CODE_SESSION_ID:-}"; case "$s" in *[!A-Za-z0-9_.-]*) s= ;; esac; if [ -n "$s" ]; then printf "{\"Authorization\":\"Bearer %s\",\"X-Sync-Session\":\"%s\"}" "$SYNC_AGENT_TOKEN" "$s"; else printf "{\"Authorization\":\"Bearer %s\"}" "$SYNC_AGENT_TOKEN"; fi'

# Does the box-private file hold a token? Asked of the file, not of `$SYNC_AGENT_TOKEN`, because the
# file is what the helper reads: a token only in this script's environment is one no session sees.
has_placed_token() {
  [ -r "$cred" ] && ( SYNC_AGENT_TOKEN=; . "$cred" >/dev/null 2>&1; [ -n "${SYNC_AGENT_TOKEN:-}" ] )
}

# The entry this box should have, as JSON.
sync_entry_json() {
  python3 - "$1" "$SYNC_HEADERS_HELPER" <<'PY' 2>/dev/null
import json, sys
print(json.dumps({
    "type": "http",
    "url": sys.argv[1],
    "headers": {"X-Sync-Session": "${CLAUDE_CODE_SESSION_ID:-}"},
    "headersHelper": sys.argv[2],
}))
PY
}

# Is that what `~/.claude.json` already holds at user scope? Read, never written: that file is
# Claude Code's live state and a running session rewrites it, so only `claude mcp` changes it.
sync_entry_current() {
  python3 - "$HOME/.claude.json" "$1" <<'PY' 2>/dev/null
import json, sys
try:
    with open(sys.argv[1]) as f:
        data = json.load(f)
    have = data.get("mcpServers", {}).get("sync")
except Exception:
    sys.exit(1)
sys.exit(0 if have == json.loads(sys.argv[2]) else 1)
PY
}

token_entry="no"
if [ "$url_set" = "yes" ] && has_placed_token; then
  want="$(sync_entry_json "$url")"
  if [ -z "$want" ]; then
    echo "[sync] could not build the sync server entry, so this box's token is not used" >&2
  elif sync_entry_current "$want"; then
    token_entry="yes"
  else
    # Removed first because `add-json` refuses a name that exists, and at local scope too because a
    # local entry outranks a user one — every box skein wired before the plugin carries one.
    claude_bounded mcp remove sync -s local >/dev/null 2>&1 || true
    claude_bounded mcp remove sync -s user >/dev/null 2>&1 || true
    if claude_bounded mcp add-json -s user sync "$want" >/dev/null 2>&1; then
      token_entry="yes"
      echo "[sync] the sync server signs in with this box's own token" >&2
    else
      echo "[sync] could not register the sync server with this box's token; the plugin's sign-in is all it has" >&2
    fi
  fi
fi

if [ -e "$stamp" ] && [ -z "${SKEIN_SYNC_FORCE:-}" ]; then
  echo "[sync] already set up — this box owns its tracker config now (SKEIN_SYNC_FORCE=1 to re-apply)" >&2
  exit 0
fi

registered="no"

# Without a placed token, Claude Code gets the `sync` server from the PLUGIN, over its OAuth.
#
# A hand-added entry at the same URL wins and the plugin's is skipped. Every box skein wired before
# the plugin carries one, with a long-lived token written into the config itself, so on a box with
# no token of its own that entry is taken away and the plugin's sign-in is what is left. On a box
# with one, the entry above IS the server, and removing it here would undo it.
if command -v claude >/dev/null 2>&1; then
  if [ "$token_entry" != "yes" ]; then
    claude_bounded mcp remove sync -s user >/dev/null 2>&1 \
      || claude_bounded mcp remove sync >/dev/null 2>&1 || true
  fi
  if [ "$url_set" = "yes" ]; then
    { [ "$plugin" = "yes" ] || [ "$token_entry" = "yes" ]; } && registered="yes"
  else
    echo "[sync] could not write SYNC_MCP_URL into ~/.claude/settings.json — the plugin would reach its built-in default gateway, not yours" >&2
  fi
fi

if [ "$registered" != "yes" ]; then
  echo "[sync] no runtime registered — work-tracking docs not installed" >&2
  exit 0
fi

# --- the discipline, now that the tools behind it exist -------------------------------------------

# What we installed, by content hash, so a later correction can tell "skein put this here and
# upstream has moved" from "the box rewrote it". Without this record the two are identical on disk,
# and sync-refresh.sh would have to either touch nothing or overwrite the box's own edits.
manifest="$state/sync-$slug.manifest"
note() {
  [ -r "$2" ] || return 0
  local h
  h="$(sha256sum < "$2" 2>/dev/null | cut -d' ' -f1)" || return 0
  [ -n "$h" ] || return 0
  mkdir -p "$state" 2>/dev/null || return 0
  # One that is there and cannot be read is left: rewriting it would lose its other lines.
  if [ -e "$manifest" ] && ! cat "$manifest" >/dev/null 2>&1; then
    echo "[sync] cannot read what skein installed here ($manifest), so the $1 it just installed is not recorded and will not refresh by itself" >&2
    return 0
  fi
  local tmp="$manifest.tmp.$$"
  { [ -r "$manifest" ] && awk -F'\t' -v k="$1" '$1!=k' "$manifest"; printf '%s\t%s\n' "$1" "$h"; } \
    > "$tmp" 2>/dev/null && mv "$tmp" "$manifest" 2>/dev/null || rm -f "$tmp" 2>/dev/null
}

# 1. The always-in-context rules. Appended once to CLAUDE.md; AGENTS.md is normally the same file
# through a symlink and is skipped as such. If they are two real files, both get it.
# A file git tracks is the repo's own, and is never written (SKEIN-1052): appending to it would put
# the owner's tracker section into every checkout's diff, and into a public repo's history. The
# heading check stays behind it, for an untracked file that already has the section.
for doc in CLAUDE.md AGENTS.md; do
  path="$project/$doc"
  [ -f "$path" ] || continue
  [ -L "$path" ] && continue
  git -C "$project" ls-files --error-unmatch -- "$doc" >/dev/null 2>&1 && continue
  grep -Fq '## Work tracking' "$path" 2>/dev/null && continue
  printf '\n---\n\n' >> "$path" 2>/dev/null || continue
  if cat "$src/work-tracking.block.md" >> "$path" 2>/dev/null; then
    echo "[sync] added the Work tracking section to $doc" >&2
    # Recorded only on the branch that actually wrote it. Noting a hash for a section we found
    # already there would claim the box's own words as ours, and a later refresh would overwrite them.
    note block "$src/work-tracking.block.md"
  fi
done

# 2. The memory, plus its line in the index loaded every session. A memory file with no index entry
# is never recalled, so the two are one step. Both land in the STORE, which is this repo's `.claude`
# — so every box of the repo sees them, not just this one.
mkdir -p "$store/memory" 2>/dev/null || true
if [ ! -e "$store/memory/work-tracking.md" ] \
   && cp "$src/work-tracking.memory.md" "$store/memory/work-tracking.md" 2>/dev/null; then
  note memory "$src/work-tracking.memory.md"
fi
idx="$store/memory/MEMORY.md"
[ -f "$idx" ] || printf '# Memory index\n' > "$idx" 2>/dev/null
if [ -f "$idx" ] && ! grep -Fq '(work-tracking.md)' "$idx" 2>/dev/null; then
  printf '\n## 🗂 Work tracking\n- [Work tracking](work-tracking.md) — `capture` on notice, `claim` before you work, `held` after a restart; the `work-tracking` skill has the rest\n' \
    >> "$idx" 2>/dev/null || true
fi

# 3. The skill. Loaded only when the model judges it relevant, which is why it can afford to be the
# long one — Plane's whole surface and what each tool answers.
#
# Skipped when the plugin is here, because the plugin ships this skill itself and keeps it current.
# Two copies of one skill is not a redundancy, it is a fork: the vendored one is pinned to whatever
# upstream commit was last pulled into skein, so the moment an argument name changes the box is being
# taught two contradictory versions of the same tool and nothing says which is older.
want_skill="yes"
if [ "$plugin" = "yes" ]; then
  want_skill="no"
fi
if [ "$want_skill" = "yes" ] \
   && mkdir -p "$store/skills/work-tracking" 2>/dev/null \
   && [ ! -e "$store/skills/work-tracking/SKILL.md" ] \
   && cp "$src/work-tracking.skill.md" "$store/skills/work-tracking/SKILL.md" 2>/dev/null; then
  # The two pages SKILL.md links to. Copied without guarding on their own absence, because they are
  # only ever written together with it — and a SKILL.md whose links go nowhere is the one outcome
  # worth avoiding here.
  cp "$src/work-tracking.organising.md" "$store/skills/work-tracking/organising.md" 2>/dev/null || true
  cp "$src/work-tracking.troubleshooting.md" "$store/skills/work-tracking/troubleshooting.md" 2>/dev/null || true
  note skill "$src/work-tracking.skill.md"
fi

# Stamped last, and only on a run that got this far: a box left half-wired by a failure should be
# finished on the next start, not frozen in that state.
mkdir -p "$state" 2>/dev/null && : > "$stamp" 2>/dev/null || true
echo "[sync] work tracking ready — tracker at $url" >&2
exit 0

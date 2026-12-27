#!/usr/bin/env bash
# skein-startup.sh — the kit: provisions a box at every start (`fleet::provision_script`).
# Repo-agnostic: takes the repo's store skein names for this box, checks out the branch skein
# recorded for it, and links the store into the clone so Claude loads the project
# settings/skills/hooks + skein's probe. Idempotent; missing required session/probe tools block
# agent startup with a diagnostic rather than degrading silently.
#
# printenv reads the env without braces and exits nonzero when unset, safe under `set -u`.
set -uo pipefail

# The first attach waits on this handshake so it cannot race dependency or hook installation.
#
# The markers carry the START's id when there is one. In the fleet, /tmp is the box's $root/tmp on
# disk and a restart keeps it, so a bare `ready` from the previous start would satisfy the next
# start's wait before this script had done anything — and a leftover `failed` would refuse starts
# it knows nothing about. The launcher writes `/tmp/skein-start-id` fresh on every launch
# (box-session.sh), this suffixes both markers with it, and the setup wait
# (`fleet::initial_setup_wait`) reads the same id — so a stale marker is inert rather than deleted,
# which matters because deleting is not an option: a persistent `failed` is tested FIRST by the
# wait, and a start that cleaned it up could not be told apart from one that never failed. With no
# id the bare names are used.
# $SKEIN_STARTUP_MARKERS is the test seam for the directory; a box never sets it.
markers="$(printenv SKEIN_STARTUP_MARKERS 2>/dev/null || true)"
[ -n "$markers" ] || markers=/tmp
start_id="$(cat "$markers/skein-start-id" 2>/dev/null | tr -cd 'A-Za-z0-9._-' || true)"
suffix=""
[ -z "$start_id" ] || suffix=".$start_id"
startup_ready="$markers/skein-startup.ready$suffix"
startup_failed="$markers/skein-startup.failed$suffix"
startup_done="false"
# Every start's markers, not only this one's: earlier starts' are inert now, so they are litter,
# and /tmp here is disk that a box keeps for as long as it lives.
rm -f "$markers"/skein-startup.ready* "$markers"/skein-startup.failed*
trap '[ "$startup_done" = "true" ] || touch "$startup_failed" 2>/dev/null || true' EXIT

# Each step this takes names itself as it begins, on one stderr line of its own (SKEIN-409). The fleet
# runs this whole script as one command that can take minutes, and skein reads these lines while it
# runs, so a person watching a box start sees which step it is on rather than minutes of nothing. Only
# lines that begin `skein-step: ` are read that way; the rest of what this says stays diagnosis.
skein_step() { printf 'skein-step: %s\n' "$*" >&2; }

# The fleet's Playwright browsers, one link per entry in this box's own browsers directory
# (SKEIN-1341). Inside the box and as the box, by `skein-link-browsers.sh` beside this script, which
# is the one copy of that logic: skein runs the same file in a running box after a fill, and the
# box's agent can run it too (SKEIN-1355). Before the early exit below, so every start relinks.
skein_step "linking the browsers"
skein_linker="$(cd "$(dirname "$0")" 2>/dev/null && pwd)/skein-link-browsers.sh"
[ ! -f "$skein_linker" ] || bash "$skein_linker" || true
unset skein_linker

# Only skein's provisioning runs this, and it says so: with no `SKEIN_PROVISION` there is no
# skein-managed tree to provision.
if [ -z "$(printenv SKEIN_PROVISION 2>/dev/null || true)" ]; then
  touch "$startup_ready"
  startup_done="true"
  exit 0
fi

# The clone root, which provisioning names in WORKSPACE_DIR; fall back to git/pwd.
clone_root="$(printenv WORKSPACE_DIR 2>/dev/null || true)"
[ -n "$clone_root" ] || clone_root="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"

# The helpers this runs from here on are skein's read-only copies, not the store's (SKEIN-1149): the
# store is writable by every box of the repo, so a helper run from there is one a sibling box can
# rewrite and this box then runs as it starts. They are installed with this script, under the fleet
# root's `.skein`, in the plugin variant every box loads whichever way the fleet's switch is set, and
# the launcher binds that directory read-only into every box. Found from this script's own path,
# which is where the fleet runs it from (`fleet::box_provision_path`).
skein_probe="$(cd "$(dirname "$0")" 2>/dev/null && pwd)/plugin-turn-state/probe"
# Which box this is, and the second way of finding its store: box-self.sh, the one answer every
# script skein ships into a box uses (SKEIN-1174).
box_self="false"
# shellcheck disable=SC1091
. "$skein_probe/box-self.sh" 2>/dev/null && box_self="true"

# The box identity: SKEIN_BOX, which provisioning passes. Never the sandbox's SANDBOX_VM_ID: every
# box in the sandbox would write one boot report — one box's diagnosis for all of them. So a box
# that cannot say which box it is has no name here: it writes no boot report, rather than the
# sandbox's.
vmid=""
if [ "$box_self" = "true" ]; then
  vmid="$(skein_box_name)" || vmid=""
fi

# The store: `$SKEIN_STORE`, which provisioning passes at every start (`fleet::provision_script`),
# and failing that `skein_box_store` (box-self.sh): what skein recorded in this checkout's git
# directory, then the `.claude/skein` link an earlier start made — its target's parent is the store
# — and never the checkout's own `.claude`. The answer every probe and the bootstrap get, so the kit
# cannot link one store while they report into another. Nothing else is tried: a box with neither
# has no store, and says so below.
skein_step "finding the repo's store"
store="$(printenv SKEIN_STORE 2>/dev/null || true)"
[ -n "$store" ] && [ -d "$store" ] || store=""
# The host named it, so it is recorded where box-self.sh looks first: the checkout's git directory,
# beside this script's other markers there. The launcher writes the same record at every start.
if [ -n "$store" ]; then
  record_dir="$(git -C "$clone_root" rev-parse --git-common-dir 2>/dev/null || true)"
  case "$record_dir" in "") ;; /*) ;; *) record_dir="$clone_root/$record_dir" ;; esac
  [ -z "$record_dir" ] || printf '%s\n' "$store" > "$record_dir/skein-store" 2>/dev/null || true
fi
if [ -z "$store" ] && [ "$box_self" = "true" ]; then
  store="$(skein_box_store "$clone_root")" || store=""
fi

# The launch spec skein recorded for this box, its branch and its runtime, as provisioning hands
# them over (`fleet::provision_script`). Never read from the store: its `skein/launch/<box>.json`
# was every box of the repo's to write, so a sibling could choose the branch this box checks out
# and the agent it starts (SKEIN-1954). skein keeps the spec in its own home now.
branch="$(printenv SKEIN_BRANCH 2>/dev/null || true)"
selected_agent="$(printenv SKEIN_BOX_AGENT 2>/dev/null || true)"
[ -n "$branch" ] || echo "[skein-kit] no branch from provisioning — staying on the clone's default branch" >&2

# Check out the branch skein recorded for this box (creating it if it's new) — but ONLY on
# the box's first-ever startup. This hook re-runs on every `sbx run` including reattaches
# (see the top comment), while the launch spec is written once at creation time. Without a
# once-only guard, an agent that switches branches mid-session (e.g. branch-per-slice work)
# gets silently reverted to the creation branch on its next reconnect — a real incident:
# unattributed `git checkout` in the reflog clobbering an active slice branch. The marker
# lives in $clone_root/.git (persists exactly as long as the clone's branch state does), so
# "first startup" and "branch not yet asserted" are the same condition.
marker="$clone_root/.git/skein-branch-checked-out"
if [ -n "$branch" ] && [ ! -e "$marker" ]; then
  skein_step "checking out the branch"
  git -C "$clone_root" checkout "$branch" 2>/dev/null \
    || git -C "$clone_root" checkout -b "$branch" 2>/dev/null \
    || echo "[skein-kit] could not checkout $branch" >&2
  touch "$marker" 2>/dev/null || true
fi

# The box-side tools a start cannot do without:
#   jq   — the bootstrap's registry writer (its reports' `registry.json`) uses it, so without jq a box never
#          registers.
#   tmux — the persistent shell/agent sessions (`tmux new-session -A`). Without it, a UI
#          reload would kill or fork in-progress work, so it is part of the box contract.
# Checked, never installed: `ensure_substrate` installs both into the shared sandbox before any box
# starts, and refuses the start when it cannot, while a box runs in an unprivileged user namespace,
# where a setuid `sudo` has nothing to escalate to. One missing here fails the startup once the boot
# report is written, which keeps the failure diagnosable without ever launching an unsafe direct
# agent.
skein_step "checking the box's tools"
tools_ok="true"
missing=""
for tool in jq tmux; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    tools_ok="false"
    missing="$missing $tool"
  fi
done
[ "$tools_ok" = "true" ] \
  || echo "[skein-kit] required box tools unavailable:$missing" >&2

# Link the shared store into the clone (idempotent) so project .claude + skein's probe resolve.
# `.claude` is a directory of this box's own in both layouts (SKEIN-1053), and every run leaves a
# boot report, because a silent miss here is the #1 way a box ends up with zero hooks while
# looking perfectly healthy:
#   1. the repo tracks nothing under .claude/ → skein makes the directory and links into it the
#      store's `skein/` and the entries Claude Code itself reads from a project's `.claude` —
#      `skills/`, `commands/`, `agents/`, `output-styles/`, `rules/` — one by one, and nothing else
#      (SKEIN-1330). Not the store's `settings.json` or `settings.local.json`: every box of the repo
#      can write the store, so a settings file read from there is one where a box plants a hook or
#      a status line that its siblings run (SKEIN-1153). And not `memory/`, `mailbox/` or the rest:
#      Claude Code asks before every write to a path under a `.claude` directory, judging the path
#      as written as well as where it leads, so a box's memory reached as `.claude/memory` prompted
#      whatever the store was called. Memory is `autoMemoryDirectory` below, pointing at the store
#      itself; the mailbox is `mailbox.sh`'s; the rest is skein's runtime. A link an earlier start
#      made to the store for any other entry is removed — the link, never what it points at;
#   2. the repo tracks files under .claude/ (committed settings, commands, skills) → link only the
#      store's skein/ into it (the probes resolve the true store through that link). A link an
#      earlier start made for layout 1 goes, the link and never what it points at.
# In both, skein's settings go into `.claude/settings.local.json`: untracked, this box's own, and
# never the repo's `settings.json`, which the repo may track and which is left exactly as it is
# (SKEIN-1048). Two settings point Claude at the store and the shared home without a prompt
# (SKEIN-1330): `autoMemoryDirectory` is the store's `memory/` (unless the person set their own), so
# memory is read and written there directly rather than through a link under `~/.claude`, which
# Claude Code guards; and `$HOME/shared` is in `permissions.additionalDirectories`, so default and
# acceptEdits mode write it as they write the checkout. The store's `skills/` is deliberately not
# there: a shared skill reaches every box of the repo, so writing one asks. The defaults' `allow` goes into
# `permissions.allow`, once: the tracker's read-only `held` and `why` and nothing else (SKEIN-1404), so
# skein's mod can ask them without a prompt, each under the plugin's server and under the `sync`
# server a box with a placed token has instead (SKEIN-1666). Claude honours a local `autoMemoryDirectory`
# only in a trusted folder, and the launcher trusts this one. What else goes in is skein's `tui`,
# `subagentPromptCacheTtl` and `statusLine` defaults, read from the plugin's read-only
# `settings-defaults.json` and never from the store. Each default
# goes in only where neither file sets one.
#
# A `.claude` that is a link is somebody's own choice, and is left as it is.
skein_step "linking the repo's settings and hooks"
link_state="failed"
claude_note=""
rc="$clone_root/.claude"
if [ ! -d "$store" ]; then
  link_state="no-store"
  echo "[skein-kit] no store found — probes will not report; check the store provisioning names" >&2
else
  if [ -L "$rc" ]; then
    link_state="linked"
  else
    tracked="$(git -C "$clone_root" ls-files -- .claude 2>/dev/null | head -n 1)"
    mkdir -p "$rc" 2>/dev/null || true
    # The entries this checkout's `.claude` links from the store: `skein` alone where the repo tracks
    # its own `.claude`, and with the entries Claude Code reads from a project's `.claude` where it
    # does not (SKEIN-1330, docs/decisions/store-is-not-dot-claude.md).
    if [ -n "$tracked" ]; then keep="skein"; else keep="skein skills commands agents output-styles rules"; fi
    unlinked=""
    for entry in "$rc"/*; do
      [ -L "$entry" ] || continue
      name="$(basename "$entry")"
      [ "$(readlink "$entry")" = "$store/$name" ] || continue
      case " $keep " in *" $name "*) continue ;; esac
      rm -f "$entry" || continue
      if [ -n "$unlinked" ]; then unlinked="$unlinked, $name"; else unlinked="$name"; fi
    done
    if [ -n "$unlinked" ]; then
      claude_note="removed the .claude links to the store's $unlinked, where every write asked for permission; memory is the store's memory/ through autoMemoryDirectory, and nothing was deleted"
    fi
    if [ -n "$tracked" ]; then
      [ -e "$rc/skein" ] || [ -L "$rc/skein" ] || ln -s "$store/skein" "$rc/skein" 2>/dev/null || true
    else
      for name in $keep; do
        [ -e "$store/$name" ] || continue
        [ -e "$rc/$name" ] || [ -L "$rc/$name" ] || ln -s "$store/$name" "$rc/$name" 2>/dev/null || true
      done
    fi
    defaults="$skein_probe/settings-defaults.json"
    if [ -L "$rc/skein" ] && [ -r "$defaults" ] && command -v jq >/dev/null 2>&1; then
      shared="/dev/null"
      [ -f "$rc/settings.json" ] && shared="$rc/settings.json"
      # An empty one is made `{}` too: `jq -s` below takes its inputs by place, and one with nothing
      # in it would put the defaults in its place.
      local_settings="$rc/settings.local.json"
      if [ ! -e "$local_settings" ] \
          || { [ -r "$local_settings" ] && ! grep -q '[^[:space:]]' "$local_settings"; }; then
        echo '{}' > "$local_settings"
      fi
      # NOT the store's skills: a skill written there reaches every box of the repo, so a write to one
      # still asks (the owner, 2026-10-26). An entry an earlier start added for them is taken out.
      skills_dir="$store/skills"
      merged="$(jq -s --arg mem "$store/memory" --arg shared "$HOME/shared" --arg skills "$skills_dir" '
        (.[0] | if type == "object" then . else {} end) as $l
        | .[1] as $d | (.[2] // {}) as $s
        | $d.settings.statusLine as $line
        | $l
        | (if .tui == null and $s.tui == null then .tui = $d.settings.tui else . end)
        | (if .subagentPromptCacheTtl == null and $s.subagentPromptCacheTtl == null
           then .subagentPromptCacheTtl = $d.settings.subagentPromptCacheTtl else . end)
        | (if .statusLine == null and $s.statusLine == null then .statusLine = $line else . end)
        | (if .autoMemoryDirectory == null
              or ((.autoMemoryDirectory | tostring) | test("/repos/[^/]+/store/data/memory/?$"))
           then .autoMemoryDirectory = $mem else . end)
        | (if (.permissions | type) == "object" or .permissions == null
           then .permissions = ((.permissions // {})
             | [$shared] as $ours
             | .additionalDirectories = (((.additionalDirectories // []) | map(select(. as $dir | ($ours + [$skills]) | index($dir) | not))) + $ours)
             | ($d.allow // []) as $allow
             | if ($allow | length) > 0
               then .allow = (((.allow // []) | map(select(. as $tool | $allow | index($tool) | not))) + $allow)
               else . end)
           else . end)
      ' "$rc/settings.local.json" "$defaults" "$shared" 2>/dev/null)"
      if [ -n "$merged" ]; then
        if [ "$(printf '%s' "$merged" | jq -S -c .)" = "$(jq -S -c . "$rc/settings.local.json" 2>/dev/null)" ]; then
          link_state="merged"
        else
          tmp="$(mktemp "$rc/.settings.XXXXXX" 2>/dev/null)" \
            && printf '%s\n' "$merged" > "$tmp" && mv "$tmp" "$rc/settings.local.json" \
            && link_state="merged"
        fi
      fi
    fi
    if [ -n "$tracked" ]; then
      [ "$link_state" = "merged" ] \
        || echo "[skein-kit] repo ships .claude/ and the settings merge failed — probes will not report" >&2
    elif [ -L "$rc/skein" ]; then
      link_state="linked"
    else
      link_state="failed"
      echo "[skein-kit] could not link $store -> $clone_root/.claude" >&2
    fi
  fi
fi
# The mounted store is infrastructure, never a worktree change. Exclude it immediately;
# waiting for SessionStart is too late when a runtime blocks on first-run trust.
#
# What is excluded is what skein put there, and only that (SKEIN-1049). Where the repo tracks
# nothing under `.claude`, that is the whole of it. Where it does, it is the `skein` link and this
# box's `settings.local.json`: excluding the directory would
# hide a file a contributor adds there, such as a new skill, from `git status` and `git add`. A clone
# that was the first shape and is now the second loses the old `/.claude` line.
git_dir="$(git -C "$clone_root" rev-parse --git-dir 2>/dev/null || true)"
case "$git_dir" in "") ;; /*) ;; *) git_dir="$clone_root/$git_dir" ;; esac
if [ -n "$git_dir" ]; then
  mkdir -p "$git_dir/info" 2>/dev/null || true
  exclude="$git_dir/info/exclude"
  if [ -n "$(git -C "$clone_root" ls-files -- .claude 2>/dev/null | head -n 1)" ]; then
    if grep -qxF '/.claude' "$exclude" 2>/dev/null; then
      { grep -vxF '/.claude' "$exclude" || true; } > "$exclude.skein" \
        && mv "$exclude.skein" "$exclude"
    fi
    for own in /.claude/skein /.claude/settings.local.json; do
      grep -qxF "$own" "$exclude" 2>/dev/null || printf '%s\n' "$own" >> "$exclude"
    done
  else
    grep -qxF '/.claude' "$exclude" 2>/dev/null || printf '/.claude\n' >> "$exclude"
  fi
fi
# Agents make their worktrees under `.worktrees/` in the checkout, as the agent guide tells them
# (SKEIN-1336): inside the directory the runtime trusts, so their working directory is not reset.
# None of them is a change to the checkout.
if [ -n "$git_dir" ]; then
  grep -qxF '/.worktrees/' "$git_dir/info/exclude" 2>/dev/null \
    || printf '/.worktrees/\n' >> "$git_dir/info/exclude"
fi

# Expose the project-scoped durable workspace without sharing literal HOME. The helper is
# provider-neutral and refuses to overwrite a real HOME/shared path. Keep startup gated on its
# verified result: silent non-sharing would risk data loss.
skein_step "linking the shared folder"
shared_home_state="failed"
shared_home_helper="$skein_probe/shared-home.sh"
if [ -r "$shared_home_helper" ] && bash "$shared_home_helper" "$store"; then
  shared_home_state="linked"
else
  echo "[skein-kit] shared home unavailable — agent startup is blocked" >&2
fi

# Put persistent product guidance in the runtime's native instruction file, not a turn hook.
# The adapter manifest owns the paths, so a future runtime adds one registry row rather than
# another provider conditional here. Existing user instructions are preserved around one
# replaceable Skein-managed block.
skein_step "writing the agent's guide"
agent_guide_state="failed"
instruction_file=""
instruction_override=""
# The runtime manifest is skein's, beside these helpers and read-only to every box (SKEIN-1962): the
# store's `skein/runtimes.tsv` was every box of the repo's to rewrite, and so to choose which
# runtime's guidance a sibling's start wrote and which runtimes its boot report claimed.
runtimes="$skein_probe/runtimes.tsv"
if [ -r "$runtimes" ]; then
  # A spec can name a runtime this build no longer has (a box created as Codex, SKEIN-1511). The host
  # starts such a box on the fleet's default, so its guidance is the first row's rather than none.
  if [ -n "$selected_agent" ] && ! cut -f1 "$runtimes" | grep -Fxq -- "$selected_agent"; then
    echo "[skein-kit] this box was created for $selected_agent, which skein no longer runs; using $(head -n 1 "$runtimes" | cut -f1)" >&2
    selected_agent="$(head -n 1 "$runtimes" | cut -f1)"
  fi
  while IFS="$(printf '\t')" read -r runtime_id runtime_label runtime_exe runtime_instruction runtime_override; do
    if [ "$runtime_id" = "$selected_agent" ]; then
      instruction_file="$runtime_instruction"
      instruction_override="$runtime_override"
      break
    fi
  done < "$runtimes"
fi
if [ -n "$instruction_file" ] && [ -r "$skein_probe/agent-guide.sh" ] \
  && bash "$skein_probe/agent-guide.sh" "$store" "$instruction_file" "$instruction_override"; then
  agent_guide_state="installed"
else
  echo "[skein-kit] durable agent guidance unavailable — check runtime manifest" >&2
fi

# WHETHER CLAUDE CODE WILL ASK TO TRUST THIS TREE BEFORE IT CAN START (SKEIN-1628), read off the
# file it decides that from, so the cockpit need not read the screen to know a box is stuck at it.
#
# A setup fault, not an agent state: the launcher marks this tree trusted (box-session.sh), so a
# prompt here means that step did not land. It comes before Claude Code loads skein's mod, so the
# mod cannot say it.
#   * `agent_trust`: Claude Code asks "Do you trust the files in this folder?" unless
#     `projects[<dir>].hasTrustDialogAccepted` is true in `~/.claude.json` for the tree or a folder
#     above it (trust is inherited). `accepted` | `asks` | `unknown` (the file is not JSON, no jq).
# Read as this box, in its own HOME, after the launcher's writes. Empty for another runtime. The
# sign-in screen is not judged here: skein reads the box's credential from its home whenever it
# asks (`health::box_login`, SKEIN-1516), since a login shared in after this start changes it.
agent_trust=""
if [ "$selected_agent" = "claude" ]; then
  agent_trust="unknown"
  if command -v jq >/dev/null 2>&1; then
    agent_config="$HOME/.claude.json"
    if [ ! -s "$agent_config" ]; then
      agent_trust="asks"
    else
      agent_trust="$(jq -r --arg tree "$clone_root" '
        def ups: if . == "/" or . == "" then ["/"]
          else [.] + (sub("/[^/]*$"; "") | ups) end;
        if type != "object" then "unknown"
        else (.projects // {}) as $p
          | if ($p | type) != "object" then "unknown"
            elif any(($tree | ups)[]; ($p[.] | type) == "object" and $p[.].hasTrustDialogAccepted == true)
            then "accepted" else "asks" end
        end' "$agent_config" 2>/dev/null)" || agent_trust="unknown"
    fi
    case "$agent_trust" in accepted | asks) ;; *) agent_trust="unknown" ;; esac
    unset agent_config
  fi
fi

# Boot report: one small JSON the cockpit (and `skein doctor`) can read instead of guessing
# why a box is dark. Written into the box's own reports (`skein_box_reports`, box-self.sh), which no
# other box can write (SKEIN-1954): it was the store's `skein/boot/<box>.json`, every box of the
# repo's to write, and it decides the row's `stale` hook health and the health page's boot lines.
# Best-effort, and under the box's own name only: a box that cannot say which it is has no reports.
skein_step "writing the boot report"
boot_reports=""
[ -n "$vmid" ] && boot_reports="$(skein_box_reports 2>/dev/null)" || boot_reports=""
if [ -n "$boot_reports" ]; then
  jqp="false"; command -v jq >/dev/null 2>&1 && jqp="true"
  tmuxp="false"; command -v tmux >/dev/null 2>&1 && tmuxp="true"
  cap=""
  if [ -r "$runtimes" ]; then
    while IFS="$(printf '\t')" read -r runtime_id runtime_label runtime_exe runtime_instruction runtime_override; do
      [ -n "$runtime_id" ] && [ -n "$runtime_exe" ] || continue
      if [ "$runtime_id" = "$selected_agent" ] \
        || command -v "$runtime_exe" >/dev/null 2>&1 \
        || bash -lc 'command -v "$1" >/dev/null 2>&1' bash "$runtime_exe"; then
        [ -n "$cap" ] && cap="$cap,"
        cap="$cap$runtime_id"
      fi
    done < "$runtimes"
  fi
  # The hook wiring this start loads, as skein installed it beside these helpers, read-only to every
  # box (`probes::plugin_install`): the store's copy was every box of the repo's to rewrite.
  revision="$(sed -n '1p' "$skein_probe/probe-revision" 2>/dev/null || true)"
  # The words as JSON strings hold them: a branch may have a quote in its name, and one bare quote
  # would leave the whole report unreadable.
  json_text() { printf '%s' "$1" | tr -d '\000-\037' | sed 's/[\\"]/\\&/g'; }
  printf '{"ts":"%s","claude_link":"%s","claude_note":"%s","shared_home":"%s","agent_guide":"%s","agents":"%s","jq":%s,"tmux":%s,"probe_revision":"%s","branch":"%s","agent_trust":"%s"}\n' \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$link_state" "$(json_text "$claude_note")" "$shared_home_state" "$agent_guide_state" "$(json_text "$cap")" "$jqp" "$tmuxp" "$(json_text "$revision")" "$(json_text "$branch")" "$agent_trust" \
    > "$boot_reports/boot.json" 2>/dev/null || true
fi
[ "$tools_ok" = "true" ] || exit 1
[ "$shared_home_state" = "linked" ] || exit 1
touch "$startup_ready"
startup_done="true"

# Work tracking: wire this box to the `sync` gateway if credentials are already present.
# The script is skein's read-only copy (reinstalled with this one on every start and heal), so it
# reaches boxes created before it existed too — this line only decides whether a box wires itself up at
# START, which is what makes a NEW box come up already tracking once Skein has provisioned
# its token. A box with no tracker is not a broken box, so this can never gate startup.
#
# **After the marker, and detached — because "cannot gate startup" was still false.** Bounding it
# stopped it FAILING a start; it went on COSTING one. Measured on the owner's fleet, 2026-09-03:
# nine boxes out of nine spent 240s here, every one of them within a second of the others, on trees
# from 130 MB to 1.5 GB. A number that ignores the size of the work is a wall, not work — and it was
# this budget, spent in full and then killed. Not one box on that fleet had a single artifact to
# show for it: no `~/.local/state/skein/sync-*.done`, no marketplace checkout, anywhere. Four
# minutes of every box creation, for nothing.
#
# So the marker is touched first and this runs behind it. `setsid` and the redirections are what
# make backgrounding real: the fleet agent reads the script's output to EOF, so a child still
# holding the pipe would keep the create waiting exactly as before — `&` alone is not detaching.
# `-k` because SIGTERM is a request. The inner `claude` calls bound themselves against
# `$SKEIN_SYNC_BUDGET`, and this outer one only ever fires when one of them declined to die.
sync_install="$skein_probe/sync-install.sh"
if [ -r "$sync_install" ]; then
  sync_budget=240
  if command -v timeout >/dev/null 2>&1; then
    detach=""
    command -v setsid >/dev/null 2>&1 && detach="setsid"
    SKEIN_SYNC_BUDGET=$((sync_budget - 30)) \
      $detach timeout -k 10 "$sync_budget" bash "$sync_install" \
      >"$markers/skein-sync.log" 2>&1 </dev/null &
  else
    echo "[skein-kit] no timeout(1), so tracker wiring cannot be bounded — skipped" >&2
  fi
fi

exit 0

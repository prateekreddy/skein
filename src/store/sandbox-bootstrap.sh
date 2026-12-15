#!/usr/bin/env bash
# sandbox-bootstrap.sh — skein's SessionStart hook. The hook runs the copy in skein's read-only plugin
# (`probe/`, SKEIN-1144); ensure_store also puts a copy in <store>/skein/bin, which no hook runs.
#
# Makes a box's shared store fully live, so an EMPTY shared folder still works end-to-end:
#   - bridges this box's per-$HOME memory dir to the store's memory/ (Claude's memory tool then
#     reads/writes the shared folder → cross-box memory, scoped to this one project's store);
#   - registers the box (who is on what);
#   - materialises the settings' enabled plugins once;
#   - surfaces unread mailbox hand-offs addressed to this box.
#
# Repo-agnostic. Observability helpers remain fail-soft, but the shared-home contract fails loudly:
# silently presenting a private directory as shared would risk data loss. Branch checkout is the
# kit's job (skein-startup.sh), not this.
set -uo pipefail

input="$(cat 2>/dev/null || true)"
cwd="$(printf '%s' "$input" | jq -r '.cwd // empty' 2>/dev/null || true)"
[ -z "$cwd" ] && cwd="${CLAUDE_PROJECT_DIR:-$PWD}"
root="$(git -C "$cwd" rev-parse --show-toplevel 2>/dev/null || echo "$cwd")"
# The helpers this runs are the ones BESIDE it, not the store's (SKEIN-1144). The hook runs this
# script from skein's read-only plugin; running a helper out of the store would hand whatever a
# sibling box wrote there to this box's SessionStart, which is the hole moving this script closed.
here="$(cd "$(dirname "$0")" 2>/dev/null && pwd)"
# Which store, decided in box-self.sh beside this script. **Never the checkout's own `.claude`**:
# in a repo that tracks one, taking it for the store pointed `$HOME/shared` and the memory bridge
# into the clone and wrote a boot report there (SKEIN-1174). A box whose store cannot be found
# shares nothing and writes nothing, and says so.
. "$here/box-self.sh" 2>/dev/null || { echo "[skein-bootstrap] box-self.sh is missing beside $0 — skipping" >&2; exit 0; }
store="$(skein_box_store "$root")" \
  || { echo "[skein-bootstrap] this box's store could not be found from $root — skipping" >&2; exit 0; }

# --- durable project workspace: private $HOME/shared -> the store's shared home -----------------
# (beside the store's `.claude` for a store skein manages; box-self.sh's `skein_shared_home`)
# The same provider-neutral helper runs during durable kit startup. Running it again here self-heals
# boxes created with an older kit as soon as their live shared probe refreshes.
shared_home="$here/shared-home.sh"
[ -r "$shared_home" ] || {
  echo "[skein-bootstrap] shared-home helper missing at $shared_home" >&2
  exit 1
}
bash "$shared_home" "$store" || exit 1

# Materialise each runtime's native durable-instruction file. This hook self-heals older boxes; the
# kit performs the same step before a newly-created agent starts. No prompt-hook context is emitted.
# The manifest is the one beside this script, in skein's read-only plugin, not the store's, which
# every box of the repo could rewrite (SKEIN-1962).
agent_guide="$here/agent-guide.sh"
runtime_manifest="$here/runtimes.tsv"
if [ -r "$agent_guide" ] && [ -r "$runtime_manifest" ]; then
  while IFS="$(printf '\t')" read -r runtime_id runtime_label runtime_exe instruction_file instruction_override; do
    [ -n "$instruction_file" ] || continue
    bash "$agent_guide" "$store" "$instruction_file" "$instruction_override" \
      || echo "[skein-bootstrap] could not install $runtime_id agent guidance" >&2
  done <"$runtime_manifest"
fi

# The BOX, not the VM: decided in box-self.sh, which gives the argument in full.
#
# Empty rather than `exit 0`, because most of what this hook does is not keyed on identity at all —
# the shared-home contract and the memory bridge are what make the box usable, and they are the
# same work whoever it turns out to be. Only the parts that write
# under a name are skipped, each at its own use below.
vmid="$(skein_box_name)" || {
  echo "[skein-bootstrap] no SKEIN_BOX in a shared sandbox: this box cannot say which box it is, so it registers and reports under no name" >&2
  vmid=""
}
# Echo the exact installed probe contract from SessionStart. The host compares this with the
# revision it installed and can offer a targeted agent-session restart when a long-running process
# is old (`signals::probe_is_stale`). Both halves are out of every sibling's reach (SKEIN-1954): the
# revision is read from beside this script, in skein's read-only plugin, and the record goes into
# this box's own reports, `boot.json`. They were the store's `skein/probe-revision` and
# `skein/boot/<box>.json`, which every box of the repo can write. Skipped without an identity or
# without reports: a box with neither has nowhere of its own to say it.
revision="$(sed -n '1p' "$here/probe-revision" 2>/dev/null || true)"
if [ -n "$vmid" ] && boot_dir="$(skein_box_reports)"; then
  boot="$boot_dir/boot.json"
  if command -v jq >/dev/null 2>&1; then
    tmp="$(mktemp "$boot_dir/.boot.XXXXXX" 2>/dev/null || true)"
    if [ -n "$tmp" ]; then
      [ -s "$boot" ] || printf '{}\n' >"$boot"
      jq --arg r "$revision" --arg t "$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo '?')" \
        '. + {probe_revision:$r,ts:$t,jq:true}' "$boot" >"$tmp" 2>/dev/null \
        && mv "$tmp" "$boot" || rm -f "$tmp" 2>/dev/null
    fi
  elif [ ! -s "$boot" ]; then
    printf '{"ts":"%s","jq":false,"probe_revision":""}\n' \
      "$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo '?')" >"$boot" 2>/dev/null || true
  fi
fi

# --- memory bridge: per-$HOME memory dir → the shared store's memory/ (live, cross-box) ----------
# Claude's memory tool writes to ~/.claude/projects/<slug>/memory. Point that at the store's memory/
# (a RW mount) so memory is the project's, shared across its boxes.
#
# The slug is Claude Code's: EVERY character that is not an ASCII letter or digit becomes '-', not
# only '/' (SKEIN-1346), so `/home/agent/.cache` is `-home-agent--cache`. Mapping '/' alone put the
# link in a directory Claude Code never reads for any path with a dot in it, and a box name may hold
# one (`util::valid_name`). `LC_ALL=C` so the class means ASCII whatever the box's locale.
slug="$(printf '%s' "$cwd" | LC_ALL=C sed 's#[^A-Za-z0-9]#-#g')"
home_proj="$HOME/.claude/projects/$slug"
mem_link="$home_proj/memory"
canonical_mem="$store/memory"
mkdir -p "$home_proj" "$canonical_mem" 2>/dev/null || true
if [ -L "$mem_link" ]; then
  [ "$(readlink "$mem_link")" = "$canonical_mem" ] || { rm -f "$mem_link"; ln -s "$canonical_mem" "$mem_link"; }
elif [ -d "$mem_link" ]; then
  # Rescue any box-local notes by READING them, through tar, never with cp (SKEIN-1528). This
  # directory is under ~/.claude/projects, which box-session.sh binds from the host, so it is
  # virtiofs, and Claude's memory tool has just written into it. On 2026-09-15 a just-written file
  # on such a mount reported no blocks and no data to an extent probe, so cp (coreutils 9.7, with
  # any --sparse or --reflink) copied it as one hole: the right size, every byte NUL. GNU tar reads
  # each byte unless told --sparse. Not reproduced on 2026-12-14, so the cause is unconfirmed; a
  # read costs nothing here, and a lost note is the person's.
  tar -C "$mem_link" -cf - . 2>/dev/null | tar -C "$canonical_mem" -xf - 2>/dev/null || true
  # `${vmid:-unknown}` and not a skip: this suffix only keeps two rescued directories apart, and a
  # box that cannot name itself still has notes worth not overwriting.
  mv "$mem_link" "$mem_link.pre-skein.${vmid:-unknown}" 2>/dev/null || true
  ln -s "$canonical_mem" "$mem_link"
else
  ln -s "$canonical_mem" "$mem_link" 2>/dev/null || true
fi

# --- memory index coverage: warn about a memory file MEMORY.md does not link --------------------
# Recall goes through MEMORY.md, so a file it does not link is never read: it is there and does
# nothing. Only a markdown link `](<file>)` counts — a name mentioned in prose is not an entry.
# Warning only: a gap in the index is the person's to fix, never a reason for this box not to start,
# so nothing here changes the exit status, with no memory dir, an empty one, or no MEMORY.md.
mem_index="$canonical_mem/MEMORY.md"
for mem_file in "$canonical_mem"/*.md; do
  [ -f "$mem_file" ] || continue
  mem_name="${mem_file##*/}"
  [ "$mem_name" = "MEMORY.md" ] && continue
  grep -qF "]($mem_name)" "$mem_index" 2>/dev/null \
    || echo "[skein-bootstrap] memory/$mem_name is not linked from MEMORY.md, so recall never reads it: add a line for it there" >&2
done

# --- register this box (who is on what) ---------------------------------------------------------
# Gated on the identity, and this is the entry with the longest reach of any of them: the registry
# is keyed by box name and the host reads it every couple of seconds, so a row under the sandbox's
# name is a box the board can be asked to show and nothing will ever clean up — `delist_box` and
# `destroy_box` remove a box's rows BY NAME, and no box is named after the sandbox. One is already
# on disk, in sync's registry, from before this guard existed.
#
# Twice (SKEIN-1948). The entry skein reads is this box's own reports' `registry.json`, which no
# other box can write. The store's `sandboxes.json` is every box of the repo's to write, so skein
# reads nothing from it; it is kept for `mailbox.sh`, which asks it who in the repo can be mailed.
branch="$(git -C "$cwd" rev-parse --abbrev-ref HEAD 2>/dev/null || echo '?')"
reg="$store/sandboxes.json"
ts="$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo '?')"
if [ -n "$vmid" ] && command -v jq >/dev/null 2>&1; then
  (
    flock -w 5 9 || exit 0
    [ -s "$reg" ] || echo '{}' > "$reg"
    # same-dir mktemp: a $TMPDIR temp makes the mv a cross-device copy (not atomic) and the host
    # reads this registry every 2s — a reader mid-copy sees a torn file. Same-dir rename is atomic.
    tmp="$(mktemp "$store/.sbxreg.XXXXXX")" || exit 0
    if jq --arg v "$vmid" --arg b "$branch" --arg d "$root" --arg t "$ts" \
          '.[$v] = ((.[$v] // {started:$t}) + {branch:$b, dir:$d, lastSeen:$t})' \
          "$reg" > "$tmp" 2>/dev/null; then mv "$tmp" "$reg"; else rm -f "$tmp"; fi
  ) 9>"$store/.sandboxes.lock" 2>/dev/null || true
  # The same entry in this box's own reports, under box-status.sh's lock for it. None when the
  # launcher made no reports for this box (one started before SKEIN-1896).
  if own="$(skein_box_reports)"; then
    (
      flock -w 5 9 || exit 0
      [ -s "$own/registry.json" ] || echo '{}' > "$own/registry.json"
      tmp="$(mktemp "$own/.reg.XXXXXX")" || exit 0
      # No `dir`: where the box's checkout is, skein reads off its placement record (SKEIN-1954).
      if jq --arg b "$branch" --arg t "$ts" \
            '({started:$t} + .) + {branch:$b, lastSeen:$t} | del(.dir)' \
            "$own/registry.json" > "$tmp" 2>/dev/null; then mv "$tmp" "$own/registry.json"; else rm -f "$tmp"; fi
    ) 9>"$own/registry.lock" 2>/dev/null || true
  fi
fi

# --- materialise the settings' enabled plugins (backgrounded) ------------------------------------
#
# The marker records WHICH plugins are known to be installed, not merely that this ran once. Both
# halves of that matter, and the earlier version got both wrong:
#
#   * it wrote the marker unconditionally, and every step here is `|| true`. A box that could not
#     reach the marketplace — no network yet, an unauthenticated agent, a slow first boot — finished
#     having installed nothing and was marked done for good. Silently, and permanently.
#   * it recorded nothing about *what* was wanted, so enabling a plugin later never reached a box
#     that already existed. The setting would look applied and only new boxes would have it.
#
# So: re-run whenever the wanted set differs from what was last confirmed, and record only what is
# actually present afterwards. A failure leaves the marker alone and the next box start tries again.
marker="$HOME/.claude/.skein-plugins-materialized"
settings="$store/settings.json"
wanted=""
if [ -f "$settings" ] && command -v jq >/dev/null 2>&1; then
  # Sorted, so the same set never looks like a different one and re-installs on every start.
  wanted="$(jq -r '.enabledPlugins // {} | to_entries[] | select(.value==true) | .key' "$settings" 2>/dev/null | sort | tr '\n' ' ')"
fi
if [ -n "$wanted" ] && [ "$wanted" != "$(cat "$marker" 2>/dev/null || true)" ] \
   && command -v claude >/dev/null 2>&1; then
  (
    claude plugin marketplace add anthropics/claude-plugins-official >/dev/null 2>&1 || true
    have="$(claude plugin list 2>/dev/null || true)"
    for id in $wanted; do
      printf '%s' "$have" | grep -qF "$id" || claude plugin install "$id" --scope project >/dev/null 2>&1 || true
    done
    # Asked again rather than assumed: `plugin install` is best-effort above, so the only honest
    # record of what happened is what the agent lists now. Anything missing means this box is not
    # done, and leaving the marker unwritten is what brings it back here next start.
    have="$(claude plugin list 2>/dev/null || true)"
    for id in $wanted; do
      printf '%s' "$have" | grep -qF "$id" || exit 0
    done
    printf '%s' "$wanted" > "$marker"
  ) >/dev/null 2>&1 &
fi

# --- surface unread mailbox hand-offs addressed to this box --------------------------------------
# Handed over as SKEIN_BOX, not SANDBOX_VM_ID. The identity resolved above is a BOX name, and
# putting a box name in the variable that means "the sandbox" made mailbox.sh re-derive it through
# the same chain this file just fixed — so it inherited the fault instead of the answer. Skipped
# outright when there is no identity: an inbox read under the wrong name delivers nothing that was
# addressed to this box and marks other boxes' mail seen by a name nobody owns.
[ -n "$vmid" ] && [ -r "$here/mailbox.sh" ] \
  && SKEIN_BOX="$vmid" CLAUDE_PROJECT_DIR="$root" bash "$here/mailbox.sh" inbox 2>/dev/null || true

exit 0

# skein shared store

This folder (`~/.skein/repos/<id>/store/data`; it was `store/.claude` until SKEIN-1330, when skein
renamed it because Claude Code asks before every write to a path under a `.claude` folder) is **one
project's shared data**.
It is not a transcript store. Every sandbox skein launches
for this repo mounts it live, so memory and the mailbox are shared across the
project's parallel boxes — and stay scoped to *this* project (see "Talking across
projects" below for the one exception).

**You don't have to put anything here for it to work.** skein installs and maintains
all the machinery itself (under `skein/`): provider-neutral probes, runtime hook adapters, a startup
bootstrap that bridges memory and surfaces mailbox hand-offs, the mailbox, and a
default status line, set in each box's own `.claude/settings.local.json`. An empty folder
comes up fully working.

The same file also gets `"subagentPromptCacheTtl": "1h"`, which keeps Claude Code's prompt cache
for subagents and other background requests for an hour instead of five minutes. A repo that wants
five minutes sets `"subagentPromptCacheTtl": "5m"` in its own `.claude/settings.json`, and skein
then leaves the key out of every box's local file.

Skein installs `jq` during box setup as the single JSON dependency. It does not install Python or a
second agent CLI. A failed `jq` install is recorded in the box's boot report, `boot.json` in its own
reports (`<fleet root>/.skein/reports/<box>/`), and shown by the cockpit health banner instead of silently pretending signals work.

**Box-to-box: talk directly, and fall back to the mailbox.** Claude Code's own
session messaging works across this fleet — `ListAgents` names every live box,
`SendMessage` reaches one, and the reply comes back. Skein carries it with two binds and
they are one decision: the session registry `~/.claude/sessions/`, which is how a box is
found, and the sandbox's socket directory `/run/user/<uid>/cc-socks/`, which is how it is
reached. A box gets both or neither — a box that were findable but unreachable would be
addressed by peers and hear nothing, which is the state this fleet was in until SKEIN-572.
Sessions are named after their box, so the name in `ListAgents` is the name you already
use everywhere else, and a peer shown as **local** is one this sandbox reaches without a
network. Every box of every repo is on it, and there is no switch (SKEIN-1618): a box of
another repo is found and reached the same way, and that is the one thing that crosses
between repos.

Prefer it for anything conversational — it is synchronous, and the other box can answer
rather than merely receive. The mailbox keeps the job messaging cannot do, for a box of this
repo, addressed by name: **the box is not running.** A message needs a live session; mail
waits on disk and is delivered at the box's next turn boundary, whenever that is. (It had a
second job, a Codex box with no `SendMessage`, until SKEIN-1511 removed Codex.)

Durability is the real distinction: mail is a file, so it survives a box that dies before
reading it. A message to a session that goes away is simply gone.

**Mailbox delivery is turn-boundary, not just SessionStart.** `mailbox.sh inbox` runs
on every `UserPromptSubmit` (surfaces unread mail as context at the start of a turn)
and `mailbox.sh stop-check` runs on every `Stop` (blocks the stop with an error if mail
arrived mid-turn, so it can't be missed just because nobody asked). A message is
marked seen the instant it's delivered, so it never fires twice. `mailbox.sh send`
takes `--body-file <path|->` (a file, or stdin with `-`) in addition to `--body TEXT` —
prefer it for anything with backticks/`$`/quotes, since a shell-interpolated `--body`
argument is mangled before the script ever sees it.

**Mail stops at the repo.** `mailbox.sh send --to <box>` names one box of this repo, and the
mailbox is a directory in this repo's store, which no other repo's box sees. There is no
`broadcast`, `all-projects` or `project:<repo-id>` address any more and nothing relays mail
between repos (SKEIN-1618): `send` refuses them and says what to use, and it refuses a name that is
not a box of this repo the same way (SKEIN-1682). A running box of another repo is reached with
`SendMessage`; one that is not running cannot be reached from here.

What you *optionally* add is your own project content:

    memory/        project memory. Each box's own .claude/settings.local.json sets Claude's
                   autoMemoryDirectory to this folder, so it's live and shared across this
                   project's boxes and written without a prompt. Starts empty and
                   accumulates as boxes work; drop in notes to seed it.
    skills/        project skills (one dir per skill). Linked into each box's .claude, with
                   commands/, agents/, output-styles/ and rules/ if you add them; nothing else
                   here is.
    hooks/         your own hook scripts, if you reference them from settings.json.
    ../shared-home/  durable project working files, exposed as $HOME/shared in every
                   box. BESIDE this folder, not in it. (A store kept elsewhere with the
                   old --store keeps it here, as shared-home/.) Real $HOME remains box-private. Writes are live across the
                   repo's boxes; coordinate concurrent edits (last-writer-wins).
                   A file the project keeps out of git (a .env, local config) goes here
                   too, and the agent copies it into its checkout.
    settings.json  NOT loaded as a box's settings. Every box of the repo can write this
                   folder, so a hook or status line set here could run in every other
                   box; each box's settings are its own `.claude/settings.local.json`
                   instead. A box's start still reads `enabledPlugins` from here.

Managed by skein (don't edit):

    skein/         the probe + machinery scripts + launch specs.
                   skein/imports/ contains audit receipts for explicit shared-home imports.
    mailbox/       the mail this project's boxes send each other.
    skein/handoff-snapshots/ no longer written or read: what wrote it is deleted (SKEIN-1289), and
                   so is the restore that read it (SKEIN-1513). One left on disk is old data, safe
                   to inspect.
    skein/runtimes.tsv  no longer written or read (SKEIN-1962): the runtime manifest is skein's
                   read-only plugin's, beside the helpers that read it. skein deletes a store's
                   old copy when it provisions the store.
    skein/launch/, skein/probe-revision   no longer written or read (SKEIN-1954): the launch spec
                   is in skein's own home, and the hook revision is its read-only plugin's.
    shared-paths.txt, shared-rw/   no longer read or made (SKEIN-1619). They once put
                   gitignored files into every checkout. Ones left in an old store are yours:
                   move what you still want from shared-rw/ to ../shared-home/.

**What skein records as it runs is not here** (SKEIN-1083). What each box says about itself, its
turn state, last words, task, heartbeat, diff badge, journal, token counts and registry entry, is in
that box's own reports, `<fleet root>/.skein/reports/<box>/`, which no other box can write. What
outlives a box is in the repo's own directory in skein's home, `~/.skein/repos/<id>/runs/`, which no
box sees:

    journals/<box>.md      the box's `.skein/journal.md` as it was when the box last stopped
    telemetry/<box>.jsonl  one line a turn: {ts, input, output, cache_read, cache_creation, total,
                           duration_secs, tools}
    destroyed.jsonl        one line for each box destroyed
    handoffs/              briefs an old skein's takeover left (SKEIN-1511)

skein files the first two there each time the box stops and when it is destroyed. An older skein kept
all of these in this folder, as `status/`, `sessions/`, `tasks/`, `hook-log/`, `diffs/`, `journals/`,
`telemetry/`, `handoffs/`, `sandboxes.json` and `history.jsonl`; skein's server moves what is left of
them at its start and removes the folders. A file in one that skein did not write is left where it is,
and the server's log names the folder.

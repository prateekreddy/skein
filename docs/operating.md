# Operating skein

[`README.md`](../README.md) installs skein, opens the cockpit and puts a box in front of you. This
document is everything after that: the repos a fleet manages, the backlog its boxes claim from, the
credential each one holds, what they may install, and every knob underneath.

It is for the person **running** a fleet rather than deciding whether to try one, so it assumes the
cockpit is already open and does not re-introduce what the README has shown you. Read it through
once and the fleet stops surprising you; past that it is a reference, and every section stands on
its own. The order is the order you meet these things in rather than a sequence you have to follow:
the machine the fleet runs in, then repos, then what boxes do with work and credentials, then the configuration underneath all of
it.

It is not a design document. [`ARCHITECTURE.md`](../ARCHITECTURE.md) is the signpost to those, and
they answer why skein is shaped the way it is; this one answers what it does today and how to drive
it.

## Looking after skein's own VM

This section is for a fleet in [skein's own VM](../README.md#skeins-own-vm). For an sbx sandbox or
an Incus container, go on to [Adding repos](#adding-repos).

`skein-fleet` on your computer looks after the VM. skein itself runs inside it, and you use that in
the cockpit. Each command prints what it runs, with a `+` in front. Commands below that start with
`sbx exec skein-fleet skein` are for an sbx sandbox: from the computer there is no way yet to run
`skein` inside the VM, so use the cockpit, which has a page or a button for the everyday ones.

### Day to day

| | |
|---|---|
| `skein-fleet status` | says whether the VM is running, and what its first install said if that failed |
| `skein-fleet wait` | waits until the cockpit answers, says every half minute what the VM is doing, and gives the link that signs a browser in |
| `skein-fleet log` | the last 200 lines the VM wrote; `-n 1000` for more |
| `skein-fleet stop` | powers the VM off, and frees its memory and CPUs |
| `skein-fleet start` | starts it again |

<!-- run: day -->
```sh
skein-fleet status
skein-fleet log -n 1000
skein-fleet stop
skein-fleet start
skein-fleet wait
```

**A stop ends everything running in the boxes.** Their files and chats are kept. A box starts again
when you open it in the cockpit, and its agent goes on with the same conversation.

**On Linux the VM starts with the computer and goes on when you log out.** On a Mac it runs only
while you are logged in: it starts when you log in and stops when you log out.

### Its size

A new VM has 2 CPUs, 4096 MiB of memory and disks of up to 64 GiB. Every box shares them. Name only
the ones you want to change:

<!-- run: size -->
```sh
skein-fleet resize --cpus 4 --memory 8192 --disk 100
skein-fleet wait
```

This stops the VM and starts it again, so what is running in the boxes ends.

* **CPUs**: leave at least one for the computer.
* **Memory** is in MiB, and is the most the VM can take. What it does not use goes back to the
  computer.
* **Disk** is in GiB, for each of the VM's five disks. A disk takes only the room that has been
  written to it, and it can grow and never shrink, so a smaller number is refused.

Settings → Fleet in the cockpit writes this line for you from the sizes you choose there.

### Updating

There are two things to update, and each leaves the other alone. The cockpit says when a new release
of skein is out, beside Settings, and Settings → Update says which of the two are older than it:

* **skein**, the cockpit and what runs the boxes: Settings → Update, in the cockpit.
* **the VM**: its Debian system, its kernel and `skein-fleet` itself. They come with a
  [release](https://github.com/prateekreddy/skein/releases) of skein.

<!-- run: update -->
```sh
skein-fleet update
skein-fleet wait
```

It downloads the newest release, stops the VM, and starts it on that release. Boxes and their files
are kept, and packages you approved are installed again. Any other change to the VM's own system
files is lost. If you are on the newest release already, it says so, and downloads and stops nothing.

In between, the VM installs Debian's security updates by itself, once a day. It restarts nothing: when
a program that was running still uses an old version, the Inbox says so, and the VM can be restarted
when it suits you. Fixes to the kernel come only with a release.

If the new one is worse, go back to the one before. Only the VM goes back: skein and your boxes stay
as they are.

<!-- run: rollback -->
```sh
skein-fleet rollback
skein-fleet wait
```

### Moving from an sbx sandbox, and back

1. **Install the VM** with the line in the [README](../README.md#skeins-own-vm). While your sandbox is
   running it has the cockpit's address, so the install does not start the VM. It ends by saying so.
2. **Move:**

   <!-- run: move -->
   ```sh
   skein-fleet migrate
   skein-fleet wait
   ```

   The boxes stop once each is idle, and are copied to the VM. The sandbox is stopped. Your
   settings, repos, rules and logins do not move: both fleets read them from `~/.skein`. The VM
   builds skein first if it has not run before, which takes minutes. If your sandbox is not called
   `skein-fleet`, add `--sandbox` and its name.

The sandbox keeps its copy of every box, so you can go back, and what was done in the VM comes with
you:

<!-- run: back -->
```sh
skein-fleet migrate --back
```

If either is cut off, run the same line again. A move that cannot finish says how things stand and
what to run. Once you are happy with the VM, the sandbox is yours to remove; the move's last lines
give the command, and after it there is no way back.

### When something is wrong

**The cockpit does not open.** Ask what the VM is doing. This waits for the cockpit, and if it cannot
come it says why and what to run:

<!-- run: wrong -->
```sh
skein-fleet wait
```

**The VM is running and the cockpit still does not answer.** Restart it. What is running in the boxes
ends:

<!-- run: wrong -->
```sh
skein-fleet stop
skein-fleet start
skein-fleet wait
```

| what you see | what to do |
|---|---|
| `skein-fleet: command not found` | `~/.local/bin` is not on your `PATH`: the [README](../README.md#skeins-own-vm) has the line |
| a page that asks for the cockpit's token | `skein-fleet wait` gives a link that signs you in. In a script or a log it does not show the link |
| "the VM's first install has stopped" | the lines after it say why, and "to go on" says what to run: most often more memory or more disk |
| "has 127.0.0.1:7878" | another program has the cockpit's address. The message names it, and says what to run. An sbx fleet is one: only one of the two runs at a time |
| "this computer has no /dev/kvm" or "cannot open /dev/kvm" | the [README](../README.md#skeins-own-vm) says what each means |
| "an older copy of passt" | Ubuntu has a newer `passt` than the VM is using. The message has the line that brings it up to date |
| it went wrong after an update | [go back](#updating) |

**There is no way yet to open a shell in the VM when the cockpit does not answer.** `skein-fleet log`
is what there is to read. When you ask for help, send the output of `skein-fleet status` and
`skein-fleet log -n 1000`. Read it first, and take out anything that looks like a password or a
token.

### Changing the cockpit's token

This ends every browser's access, and every script's. It restarts the VM.

<!-- run: token -->
```sh
rm ~/.skein/private/api-token
skein-fleet stop
skein-fleet start
skein-fleet wait
```

The last line gives the new link. Open it once at each address and device you use.

### What is on your computer

| where | what |
|---|---|
| `~/.skein` | skein's settings, repos, rules, memory and logins. The one folder the VM can see |
| `~/.local/share/skein-fleet/state` | the VM's disks. Every box is in here: its files, its chats and its work that is not pushed |
| `~/.local/share/skein-fleet/releases` | the release in use, and the one before it |
| `~/.config/skein-fleet/settings` | the VM's size, and where releases and skein's source come from |
| `~/.local/bin/skein-fleet` | the command |

On Linux the install also puts a few files outside your home, with `sudo`. They are listed, one a
line, in `~/.local/share/skein-fleet/installed`, and an uninstall takes away those and nothing else.
The [top of `skein-fleet`](../krunboot/install/skein-fleet) says what each is and what each setting
does.

### Removing it

This takes the VM away and keeps your data: `~/.skein`, the VM's disks and its settings. The
[install line](../README.md#skeins-own-vm) brings the same fleet back.

<!-- run: remove -->
```sh
skein-fleet uninstall
```

This deletes the data too, **with every box's work**. `~/.skein` stays if it was there before the
install, as it is if you moved from sbx:

<!-- run: delete -->
```sh
skein-fleet uninstall --delete-data
```

If you ran the first and now want the second, use the `rm` line that the first one printed: by then
`skein-fleet` itself has gone.

## Adding repos

skein manages a set of repos itself — you don't wire anything into the repo. Add one by its git
URL; **a repo is a remote**, and a local path is refused, because skein runs inside the
fleet and cannot reach a checkout on your machine:

```
sbx exec skein-fleet skein add https://github.com/org/app.git   # mirrors it into ~/.skein/repos/app/mirror
sbx exec skein-fleet skein repos                                 # list managed repos
```

…or in the cockpit: **⌘K → "Add a repo…"**. Adding a repo provisions a shared store at
`~/.skein/repos/<id>/store/data` from scratch (memory, mailbox, skills and skein's turn-state probe); how its boxes
push is the GitHub identity it uses, set up under Settings → GitHub identities (below). Create a box
with **New box** on the repo's page, or ⌘K → "New box…" and the repo; it is named
`<repo>-<two words>`, such as `app-quiet-otter`.

A repo is called by the last part of its address. To give it another name in skein, as a second repo
with the same name on GitHub needs, type it under **Name in skein** in Add a repo, or pass
`--id <name>` to `skein add`.

Removing a repo deletes its boxes and leaves its files: its mirror, memory, shared files and rules.
Add the same repo again and it finds them. Another repo whose address ends in the same name is
refused, as it is while the first one is still here, and the refusal gives the command that adds it
under a name of its own (`--id`).

The registry lives at `~/.skein/repos.json` (override the home with `$SKEIN_HOME`). The kit that
provisions a box is embedded in the binary and installed under the fleet root — no repo-side kit
needed. The agent runs inside a `skein-agent` tmux session, so reconnecting (attach) re-joins the **same** live
terminal instead of spawning a parallel `claude --continue`.

**Settings** (⌘K → "Settings", stored in `~/.skein/config.json`): Cost, GitHub identities, Update,
Fleet, Other machines, Work tracking, Import a repo and Keyboard shortcuts. Where the table below lists a matching
`$SKEIN_*` variable, that variable can hold the matching switch off, and never on. The branch a new
box starts from is per repo, on its page (`base_branch` in `repos.json`), and `fleet::base_branch` checks it against what the remote
actually has (`git ls-remote --symref`) before using it.

**Git auth inside boxes.** HTTPS remotes push with no setup. Every box reaches GitHub **direct**
(the GitHub hosts are in `NO_PROXY`), so git presents the per-repo token skein placed and GitHub
enforces it; no box keeps the sbx proxy's account credential for GitHub any more (SKEIN-1643) —
see [One repo to write, the rest to read](#one-repo-to-write-the-rest-to-read), and SKEIN-548. skein
speaks only HTTPS to git hosts (`docs/decisions/https-only.md`): `skein add` refuses an SSH address
(`git@…`/`ssh://…`) and names the https one to give instead. A repo registered by an SSH address before that is not
moved: add it again by its https address.
Note that scoping does **not** cover SSH: `github.com:22` is reachable direct and the host agent is
also reachable at `SSH_AUTH_SOCK_GATEWAY=gateway.docker.internal:3129`, so any key in the host agent is usable by every box for
every repo it reaches (SKEIN-929) — the launcher's socket cover blanks only the box's local agent.

## Transcript — the conversation that survives

The terminal is a *view* of a box's conversation, and the most fragile copy of it: it dies with the
browser tab, with a skein-server restart, with the tmux session, and silently with the scrollback
limit. When a box reboots, `claude --continue` restores the agent's memory from disk and the screen
comes back empty — the agent remembers everything and you can read none of it.

The **Transcript** tab reads the record instead: the JSONL the runtime itself writes inside the box
(`~/.claude/projects/…`), discovered by mtime so it works on a box whose probes were never
installed. Tail-first — these files reach tens of megabytes — with "load older" doubling the window
back to the beginning. Tool calls are summarised as `Bash(cargo test)` rather than inlined, and
tool results and thinking are left out, because the point is the conversation.

It reads Claude's transcript format, the only one skein runs.

**Chats are kept.** Claude Code by itself deletes a chat 30 days after anything last wrote it. Each
time a box starts, skein sets `cleanupPeriodDays` in the box's `~/.claude/settings.json` to 36500
(a hundred years) if it is not set, so no chat is deleted by age. The same setting covers what
Claude Code keeps beside its chats, so skein clears the parts that are named for a session when the
box starts, once nothing in them has changed for 30 days: its scratch files, the file snapshots
`/rewind` uses, the environment its hooks set, its task list and its debug log. They stay while the
session runs, while its chat was written in the last 30 days, and for the chat a restart continues.

The rest is no longer cleared by age, and stays until you delete it: plans, large pastes, files you
attached, reports from `/insights`, removed skills and plugins, and worktrees agents left behind.

To have old chats deleted, set `cleanupPeriodDays` in that file to the number of days you want, at
least 1: skein leaves a value you set alone, and Claude Code then clears everything by it. Removing
the key brings the hundred years back at the next start. A chat deleted before this was set is not
brought back.

## Per-repo settings

Each repo has its own page (click it in the rail, or ⌘K and its name), and every per-repo setting
is there with a label and a line saying when it takes effect: its **GitHub identity**, the branch
**new boxes branch from**, the **shared caches** its boxes get, whether **heavy jobs may run on
other machines**, which **work-tracking connection** its boxes claim from (picked from the
connections you set up under Settings → Work tracking), and the **Plane project** its boxes' tracker
tokens bind to. The connection is a picker, not a URL, because a gateway and the token that mints at
it are one thing (see below). Each setting saves as you change it; they live in `repos.json`.

## Using your other machines for heavy jobs

Each machine is its own skein, and any two of them are paired once:

1. On one, Settings, Other machines, turn on **Let my other machines reach this skein**, and copy the
   line that appears. It works once, within 10 minutes.
2. On the other, Settings, Other machines, paste it.

Both pages then list the other machine and say which way works. Jobs run on a machine only while
its **Takes jobs from other machines** is on, on the same page, and leave a repo's boxes only while
that repo's page allows it. Turning the first switch off closes the port at once and says what stops.

The machines need a network in common: the same local network, or a private one such as Tailscale. On
an sbx sandbox or an Incus container the page also shows one command to run on the computer around
it, and one that takes it back. A firewall on the computer has to let port 7879 in. `skein-warden`
takes that port too unless it is told otherwise, so on a computer that runs both, start it with
`SKEIN_WARDEN_PORT` set to another port, and do what its start line then says.

## Work tracking — a backlog the fleet claims from

Boxes each keep their intentions in their own context, which is exactly where an intention goes to
die. **Settings → Work tracking** points repos at a [`sync`](https://github.com/prateekreddy/sync)
gateway: Plane as the system of record, behind a gateway that adds the one thing Plane cannot do —
an *atomic claim*, so two boxes never work the same item. Assigning yourself in Plane reserves
nothing; both boxes read back their own name and both proceed.

The unit is a **connection**, and it is one card holding both halves:

- **Gateway URL** — `https://plane.example.com`. This is what a box talks to.
- **Plane personal token** — used **only here, on the host**, to mint each box its own tracker
  token. A box never receives this one, deliberately: a Plane token can set `assignees` directly,
  which walks straight around the claim. It is stored in `~/.skein/private/tokens/<id>` at mode 0600, never
  in `connections.json`, and there is no route that reads it back — the cockpit is only ever told
  *whether* one is set.

The two halves are one thing because a token minted with PAT *A* is only valid at the gateway *A*
authenticates to. So a repo **picks a whole connection** rather than naming a URL: add as many as
you have backlogs (a self-hosted Plane alongside the shared one, a second product in its own
instance), then choose one per repo. **Not tracked** is a first-class choice, not a blank field, and
a box's **Wire up** is pressable only once it has a usable connection and is running — a button that
can only fail is worse than no button. Removing a connection is refused while a repo still selects it, by
name, because silently untracking three repos is a bigger edit than the click asked for.

Give a repo its Plane project on its page (paste the project URL; skein reads the uuid out of it),
then open a box's settings and press **Wire up** under Work tracking. The host mints that box its
own token, writes it into the box over stdin at `~/.config/sync/env`, and registers the `sync` MCP
server there for whichever runtime the box runs. Nothing triggers it: it spends a network round
trip and creates a real credential, so it is always your click.

**Existing boxes work too, and nothing of theirs is overwritten.** The installer rides the *store* —
mounted live into every box for the repo — rather than the kit, because a kit only reaches boxes
created after it changed. On a box that has been running for weeks, every write is an append or a
create, never a replace: the Work tracking section is appended to `CLAUDE.md` only if it isn't
already there; the memory and the skill are copied only if absent; one line is appended to
`MEMORY.md`. Then
it stamps itself and stops — the box owns all of it from that point, including deleting the parts it
doesn't want, and a later start will not put them back. The single exception is the box's own `sync`
MCP registration, which a re-apply deliberately replaces: that is how a rotated token gets in.

**Every box writes to Plane as you.** The gateway keeps your PAT against each agent it mints, so
Plane's activity log shows your name, not a per-box user — `<you>/<box>` is the gateway's *holder*
string, not a Plane account. What one token per box buys is the lease: a distinct holder, so two
boxes cannot both hold the same item, plus `held` telling a box what it was in the middle of, and
revocation that retires one box without disarming the fleet. Destroying a box revokes its token
once the box is gone; if the gateway can't be reached, the destroy still completes and says so, and
skein tries again by itself when the gateway answers.

The box then gets `capture` / `claim` / `complete` / `release` plus Plane's own tools — cycles,
modules, labels, comments, worklogs — and the installer lays down the discipline that goes with them:
the rules in `CLAUDE.md`, a memory so they survive a fresh session, and a `work-tracking` skill for
the full surface. Those three documents are derived from the `sync` repo rather than invented here;
`src/store/sync/UPSTREAM.md` records which upstream file each claim comes from, the commit they were
last checked against, and what to re-read when the gateway moves.

## The agent runtime

skein runs Claude Code. Codex was removed (SKEIN-1511): a box whose record still names it starts on
the fleet's default runtime, and its `~/.codex` is left where it is.

Reconnects reuse the existing `skein-agent` tmux session. If the tmux process no longer exists, skein
runs `claude --continue` inside a new tmux session.

**An agent in a box runs on its Claude login, never on the sandbox's placeholder key**
(SKEIN-1813). sbx gives every box `ANTHROPIC_API_KEY=proxy-managed`, for its credential proxy to
swap a real key into. Claude Code prefers an API key to a stored login, so with no real key behind
it that placeholder made an agent fail with "Invalid API key" beside a good login. The launcher now
removes that one value from every box as it starts, so the pane, every window, every crossing and
every agent session are without it, and a login that lands after the box started is used at the
agent's next start. A key with any other value is somebody's own and is left as it is.

**The cost, accepted by the owner on 2026-12-14:** a fleet that runs only on the proxy's real
Anthropic key, with no Claude login, no longer gets that key in its boxes. Sign the fleet in once
from the cockpit instead: the first-run walk's sign-in step, or the Inbox item for a dead login,
opens the sign-in terminal.

**Starting an agent reaches for nothing over the network** (SKEIN-403). It used to run the
runtime's native updater first, on every session start — 1.9–3.2 s, and it failed every time,
because the CLI is root-owned in the sandbox and a box maps only its own uid, so npm cannot write
it and the error was swallowed. `shell_and_attach_argv_differ` asserts the absence, which is the
only way anyone would notice it coming back short of timing a box.

**A newer Claude Code rolls out by itself** (SKEIN-1617). skein fetches npm's newest into the fleet
depot, tests it against its own mod, and makes the newest version that passes the one boxes start
on; `src/claude-code.version` is the floor, the oldest version allowed, moved by a reviewed commit.
A running box keeps the CLI it started with, shows "restart to apply", and is restarted onto the
new one only when it is truly idle: its turn over with no subagent running, nothing it asked of
you waiting, and no process in it but its agent's. Its conversation is reopened, and an agent that
had shells or monitors running in the background is told which, so it can start them again. A box
with anything else running (a command in its Shell tab, a dev server left running, a job) waits
until that ends or you restart it. Settings → Update shows each
version, its tests and the boxes waiting to move; it offers "Roll out" only for a Rust toolchain.
The decision is `docs/decisions/versions-roll-out-when-idle.md`. Nothing installs a newer CLI into
the sandbox's own npm prefix any more: the in-place update and its per-box restart button were
removed (SKEIN-1655).

tmux is deliberately invisible: its status bar is disabled, mouse/copy scrolling is enabled, and
pane history is enlarged.

Each Claude box also keeps the prompt cache for subagents, workflows and background requests for an
hour instead of Claude Code's five minutes: the kit sets `"subagentPromptCacheTtl": "1h"` in the
box's own `.claude/settings.local.json` at every start, unless the repo's `.claude/settings.json` or
that local file already sets the key, so a repo that commits `"5m"` keeps it.

Claude Code's built-in `telemetry` plugin is off in every box unless the fleet allows it. At every box
start the launcher sets `"telemetry@builtin": false` under `enabledPlugins` in the box's own
`~/.claude/settings.json`, the one settings file every Claude session in the box reads, so Claude
Code does not load that plugin and the analytics rows other built-in plugins log through it are
neither queued nor sent. That is all it turns off. Claude Code's own usage statistics still go to
Anthropic, and its feature flags still evaluate, so Remote Control, push notifications and your
plugins synced from claude.ai behave as they would anyway. To allow the plugin, turn on
**Claude Code's telemetry plugin** in Settings → Fleet, which saves `"anthropic_telemetry": true`
into skein's `config.json`, one setting for the whole fleet; each box
picks it up at its next start, when the launcher takes skein's `false` back out. A value somebody else wrote for that key
is left alone either way.

Skein installs `jq` and mandates `tmux` as the minimal box substrate. Hooks and the
start run skein's own scripts, read-only to every box; the repo's shared store holds a second copy
for the agent's own use. `GET /api/health` exposes dependency/hook failures.

### Restarting every box after an update

A running box keeps the launcher and setup scripts of the build that started it until the whole box
restarts, and its agent keeps that build's tools until the agent does. Settings, Update lists the boxes still on the old build, and **Restart them all** restarts
them. It first says which are idle and what each of the others has running.

- An idle box restarts at once, and three restart at a time. A question, package or write request
  waiting for you in the Inbox does not hold a box back: it still waits after the restart.
- A box with work running gets two minutes' notice, less if it goes idle sooner. Its agent is told
  once, and may ask once for up to ten more minutes with `skein-more-time <minutes> "<why>"`; you are
  shown the reason. No heavy job starts in it meanwhile.
- Update and the top of the Inbox count the time down, with **Restart now** and **Cancel**. Cancel
  leaves every box that has not begun as it is.
- A box cut off mid-work is told so when it is back, and carries on in the same conversation. One
  that does not come back shows as any failed start does, and the rest go on.

A box's own Restart and Stop never wait. `skein archive <id>` and `skein send-repo <id> <file>` name
the boxes with work running and stop nothing, unless you add `--now`.

Stop on a box that is still starting ends its start at the step it is on and leaves the box stopped,
to start again or delete. What the start shares with other boxes' starts, such as fetching the repo's
mirror, goes on.

Delete on a box whose first start failed or was stopped removes the folder that start made, and the
name can be used again. It first says which folder that is and what in it is not pushed. A folder
skein has no record of making is left.

### One disk or two

An sbx sandbox carries two disks: the root filesystem the boxes live on (`DOCKER_SANDBOXES_ROOT_SIZE`)
and a second mounted at `/var/lib/docker` (`DOCKER_SANDBOXES_DOCKER_SIZE`). Both are fixed when the
sandbox is created — sbx has no resize — so changing either destroys and recreates the VM.

Two ceilings means guessing the split in advance and rebuilding when the guess is wrong. **Docker
shares the fleet disk** (Settings → Fleet) removes the guess: dockerd's data root moves to `<fleet-root>/.docker`,
on the boxes' own filesystem, and the next create's disk (Settings → Fleet) sizes the lot. One generous number instead of two exact
ones.

The trade is real and worth stating. Two disks are also two firewalls — a runaway `docker build`
fills Docker's disk and cannot touch the boxes. Measured on this fleet: the root hit 100% while
Docker's disk sat at 63% and every container kept running. Share them and one runaway takes out both.
Off by default for that reason; on when fungible space is worth more than the wall.

It takes effect at dockerd's next start, in practice the next sandbox. Turning it on moves nothing:
images and volumes on the old disk stay there, whole, and simply stop being visible to a dockerd now
reading elsewhere. Turning it off again never *removes* the setting, for the same reason — off means
"stop moving it", not "move it back onto a disk nothing has written to since".

### Asking for a system package

A box cannot install one: it is a user namespace mapping a single uid, so `sudo` inside it is
unfixable rather than unconfigured. The sandbox *around* the boxes has a working root, and one
install there serves every box in the fleet — which is exactly why it is a decision rather than
something a box does for itself.

So the install an agent typed becomes a request. Inside a box:

```
$ sudo apt-get install libnss3
skein: asked the fleet for apt (libnss3). Request 20260812-093132-560434 is pending approval.
skein: it installs for every box once approved in the cockpit; nothing is installed yet.
```

Nothing is installed, and the command still fails. The ask is filed in the box's own outbox, the
cockpit's Inbox lists it, and the fleet's owner approves or denies it there. **Approve** installs it once, for every box, and records it in
`~/.skein/substrate.json` on the **host** so a rebuilt sandbox reinstalls it; **Approve once**
installs it now without recording it. A recorded package that cannot be installed when a box starts
does not stop the others or the box: the health report names it and says what apt or npm said, and
the next box start tries it again. **Settings, System packages** lists what is recorded: which boxes
asked, when you approved it, and whether it is installed. **Remove** there takes the approval back.
It uninstalls nothing, since every box shares the one install: the package stays until the sandbox
is made again, and is not installed after that unless you approve it again. Identical asks collapse into one
decision however many boxes make them, or however often an agent retries.

This is a chokepoint and an audit trail, not a security boundary: what is approved is installed for
every box, and skein does not judge what a package does. What it buys is that a package changing the toolchain under every box does not get installed because one agent decided to.
Package names are validated on both sides of the wire, because a name approved here ends up on a
command line running as root.

### One repo to write, the rest to read

Every box used to hold the same GitHub credential. Measured on a live fleet, that was a user token
carrying `repo`, `admin:public_key`, `gist` and `read:org` — **460 repositories, read and write** —
plus a forwarded ssh-agent signing for anything the host's key could reach. Ten boxes, one identity.
An agent that misread a remote could push to any of them, and `admin:public_key` let a box add a key
to the account: access that outlives the sandbox and appears nowhere in skein.

Now every box is scoped to its own repository, with no setting that turns it off (SKEIN-1643), and
a box whose repository has a GitHub identity gets:

* a **write** token scoped to its own repository — `contents`, `pull_requests` and `issues` write,
  valid an hour, minted by the host and placed in the box's own state directory;
* a **read-only** token covering the repos the App is installed on, also hourly;
* nothing at all for anything else, so git falls through to whatever the network answers a request
  carrying no credential — every public repo still clones and fetches, and today more than that
  (the retraction below).

A box whose repository has **no** identity gets none of these: no token, no read credential, and
no fleet-wide token in their place, until you choose one. The Inbox asks, and the repository's page
is where it is answered, by choosing the identity it belongs to
([`one-identity.md`](decisions/one-identity.md)).

`gh` holds the write token, so `gh pr create` and `gh pr comment` work against the box's own repo.
Remotes are rewritten to HTTPS with `insteadOf`, so existing `git@github.com:…` remotes keep working
untouched, and the forwarded ssh-agent socket is bound over rather than merely unset.

Unlike the package gate above, the **token** boundary is real: GitHub enforces it server-side, so a
box acting with its own token cannot touch another repository. Nor can it read the
token another box holds — each box's mount namespace hides every other box's directories ([what one
box can see of another](../README.md#what-one-box-can-see-of-another)); the exception is skein's developer box, which
opts out of that on purpose.

**The token is not the only route out of a box, so the boundary is made real by taking the box off
the proxy for GitHub.** Measured inside a live box (2026-09-06, re-measured 2026-09-15): `sbx` routes
the sandbox's HTTP through a credential-injecting proxy. Left on it, a request that carries *no*
Authorization header is answered as the account — and one carrying a deliberately invalid token, or
the box's own per-repo token, is too, because the proxy terminates TLS and replaces the credential.
So skein routes every box's GitHub traffic **direct**: startup adds the GitHub hosts to `NO_PROXY`,
and git and gh then present the token this box actually holds, which GitHub enforces server-side — a
private repo the box was not granted comes back `401` rather than the account's `200`. There used to
be an account mode (`SKEIN_GIT_SCOPE=fleet`) that stayed on the proxy with the account-wide
credential; the owner removed it on 2026-12-10.

So scoping now narrows **what a box's normal tools reach**, not only what its token can do. What it
still does not contain is a process that deliberately routes back through the proxy or reaches the
host ssh-agent gateway — a firewall-grade boundary is the sandbox's egress policy to set, not this
setting's (SKEIN-548, closed for the git/gh path; the residual is SKEIN-926/SKEIN-929).

**Which repository "its own" means.** The URL the repo was added by, or — for an entry written back
when a local path could still be registered — the `origin` on that repo's mirror. Such an entry is
not unscopable: skein's own repo was registered that way, and a mirror with a GitHub origin gets a
token like any other. A repo with no origin at all is the one case with nowhere to push: no token is
placed, and its page says so rather than offering a field that could not work.

#### Setting it up

Create a GitHub App — no domain, no webhook, no hosting; it is a credential-minting primitive, and
the traffic is outbound only. Untick **Webhook → Active**, leave the callback blank, set permissions
to **Contents: write**, **Pull requests: write**, **Issues: write**, **Checks: read** and
**Actions: read**, choose *Only on this account*, and generate a private key. Then, under Settings →
GitHub identities, open the identity it is to act as, press **Set up a GitHub App** and give the App
ID and the key: skein asks GitHub whether they belong together before keeping either, and then
offers the App's install link. Install it on the repos you want reachable.

The two reads are required (SKEIN-1344): they are how an agent sees whether CI passed. An App
without them still mints tokens that push, because skein asks again without them when GitHub
refuses; grant them under the App's *Permissions & events → Repository permissions*. A
permission added to an App only applies once the installation accepts it, on GitHub's page for
the installation.

The installation list is then the only control: a repo the App is installed on is readable, and one
it is not is not. Adding one takes effect at the next refresh with nothing to re-mint.

Until an identity holds an App or a token (below), boxes hold no GitHub credential at all: there is
no fleet-wide credential to fall back to.

#### Two paths, both opt-in

Both live under an identity on Settings → GitHub identities, and **neither is a default**:

| Path | What a box holds | What it costs you |
|---|---|---|
| **GitHub App** | a write token for its own repo, an hour at a time, plus read over your installs | one App, installed where you want it readable |
| **Write token** | the token ticked for its repo — and so write access to every repo ticked on that token | one token per identity, rotated by hand, with its expiry shown on the page |

Prefer not to run an App? Add a **write token** — a fine-grained GitHub token — to an identity with
**Add a token**, and tick the repos it is for. The App asks for one key and derives every token from
it; a token is a credential of its own for every set of repos. Cross-repo reads of private repos
then need an optional read-only token, kept on the same page (**Add a read-only token**), which
nothing prompts for. To let a box read one private repo and nothing else, keep a token for reading
only instead ("Letting a box read one repo", below).

**A token is asked about before it is saved.** Adding one, replacing one, or ticking another repo on
one first asks GitHub whether it can push to every repository it is to cover (SKEIN-1239,
SKEIN-1670). If GitHub rejects it or says it cannot push, nothing is saved, the token stored before
keeps working, and the refusal names each repository and what GitHub said. If GitHub cannot be
reached it is saved and the page says it has not been checked yet; the server's twenty-minute tick
asks again and either clears that or shows what GitHub answered.

**Ticking a token for several repos widens every box that holds it.** A box is handed the token its
repo is ticked on, and a box can read anything it holds, because the credential helper runs inside
the box as the agent's own uid and can route but never contain — so the boxes of every repo ticked
on one token can push to all of them. That is the owner's decision of 2026-09-29 (SKEIN-1231:
"Allow sharing, with a warning"); since 2026-12-09 several ticks are not refused where tokens are
handed out (`src/gitgate/credentials.rs`, `WriteCredential::problem`). Removing a repo from skein
takes its tick off without taking the token from the others.

**What a write token needs**, chosen per repository when it is made on GitHub: **Contents: read and
write** to push, **Pull requests: read and write** and **Issues: read and write** to open a PR and
comment on it, and **Checks: read** and **Actions: read** so agents can see whether CI passed.
skein asks GitHub before saving: a token that cannot push is not saved, and one that pushes but
cannot read check runs or Actions is saved and shown as **Working, cannot read CI**, naming the
permissions to add (SKEIN-1338).

`skein doctor` names which path you are on, and says so plainly when you are on none — boxes then
hold no GitHub credential of their own. For every box that means what it says: with nothing placed
and the GitHub hosts in `NO_PROXY`, the box reaches GitHub direct and unauthenticated, so it clones
public repos and is refused everything else. There is no exception since SKEIN-1643: no box stays on
the proxy for GitHub, so none reaches it as the account. `skein doctor` also carries a reachability
line: where the direct path cannot connect it says that GitHub cannot be reached, and what to look at.
It says that the sandbox's egress policy blocks GitHub only once that is known, which is when the
sandbox's own proxy still gets there; either way it prints the one `sbx policy allow network` command
that clears such a block, rather than silently falling back to the proxy. In an Incus container or skein's own VM there is no such policy, and it says what to look at on the host
instead (`place::Way`).

#### Asking to write another repo

A push elsewhere has no credential of this box's to make it with, and the push itself files the ask:

```
$ git push origin HEAD
skein: asked to write someone-else/private. Request 20260815-101122-4711 is pending approval in the cockpit.
skein: this box's GitHub helper hands a token to push with only to this box's own repository, so
nothing here lets it push to someone-else/private. That is deliberate, not a misconfiguration —
re-authenticating, switching to SSH or editing the remote will not change it.
error: failed to push some refs to 'github.com:someone-else/private.git'
```

That comes from a `git` shim, and it is **the message, not the boundary**: it never blocks, it files
the ask and then runs the real git, so the push gets whatever answer it would have got without the
shim, and an agent calling the real binary directly gets the same one. Everything that is not a push
execs the real git on the shim's first line, and any surprise on the push path execs it too — the
token is what isolates, so the shim can afford to be timid. **What the shim does not do is promise a
particular outcome** — it states only that no *write* grant for that repo exists in this box, not
what the push returns. For a scoped box the push now goes direct and is bounded by the token, so a
repo the box holds nothing for is refused by GitHub itself (SKEIN-548, closed for the git path); the
shim also adds the same hint if the direct connection is blocked outright.

```
$ /boxes/.skein/skein box-request write "$SKEIN_BOX" acme/thing "fix the shared type"
skein: asked to write acme/thing. Request 20260815-101122-4711 is pending approval in the cockpit.
```

The ask lands in the box's outbox, `$SKEIN_FLEET_ROOT/.skein/outbox/<box>`, the cockpit's Inbox lists it, and
approving mints a token for that repo within a tick. The approver picks what the box may do and how long: **Read only, for a day** or **with no
expiry**, which lets it fetch and never push; **Read and push, for 1 hour**, **for a day** or **with
no expiry**; or **Always for this pair of repos**, which lets in any box of this repo that asks to
push there — unlike an approved package, which should survive a rebuild, write
access to someone else's repository usually wants to lapse. **How many days**, above the
answers, is 1 until you change it: set it to 7 and the answers for a day are for 7 days, up to 365. Grants are listed with what is left of
them under Settings → GitHub identities, and **End now** revokes one, which takes effect on the next
refresh.

#### Letting a box read one repo

A box that needs to fetch one other private repo, a submodule for instance, asks for reading only:
its agent calls `skein_request_write` with `reading_only` set, or

```
$ /boxes/.skein/skein box-request write "$SKEIN_BOX" --read acme/thing "the build needs its submodule"
```

The Inbox shows it as any other ask, and letting it push as well is a separate choice there. An ask
to push can be answered with reading only too. **A box let read only never holds a token that can
push to that repo, and gets no use of one through the broker.** What serves it is the box's own
repo's identity:

- **A GitHub App** installed on the repo: skein mints a token for that one repo with contents read
  and nothing else. There is nothing to add.
- **A token for reading only**: on Settings → GitHub identities, open the identity, **Add a token**,
  tick **For reading only** and the repo. Make it on GitHub as a fine-grained token with
  **Contents: Read-only**. skein asks GitHub before it stores one, and refuses a token that can push.
  The identity's one read-only token serves too, when it reaches the repo and cannot push there.
- **A token that can push to the repo** is never given for reading only. With nothing else, the Inbox
  says so before anything is pressed.

When GitHub does not say whether a token can push, it is treated as one that can: nothing new is
given. A token already found unable to push stays while GitHub is out of reach, and is taken back as
soon as GitHub says it can push. GitHub refuses every push to an archived repo, whatever the token,
so there only the App can serve a new grant.

"Cannot push" is the whole of the promise. A token you made with other permissions, **Issues: write**
for instance, keeps them.

A push after that files an ask to push, once, as it would with no grant. Letting the box push
replaces the reading grant, and ending that leaves the box with neither.

**On going back to a skein from before this**: it does not see a grant for reading only at all, so the
box loses the read until skein is updated again, and it never takes one for a grant to push. If that
older skein changes the list of grants in the meantime, the ones for reading only are dropped and
have to be given again.

## Shared working files

Every managed box exposes the repo's durable working-data directory at
`/home/agent/shared` (`$HOME/shared`). Its canonical host location is
`~/.skein/repos/<id>/store/shared-home/`, beside the store (`store/data`) rather than inside it. A
store kept elsewhere with the old `--store` (gone since SKEIN-1607) keeps it at `<store>/shared-home/`. Writes are visible live in
every box for that repo; concurrent edits use ordinary filesystem/last-writer-wins semantics. A box
writes it without a prompt: it is in the box's `permissions.additionalDirectories`.

Real `$HOME` remains private to each box. Skein never shares agent/auth state (`.claude`),
credentials (`.ssh`, `.aws`, gh config), caches, toolchains, sockets, or locks. Startup creates or
repairs the `shared` symlink but refuses to replace a real file/directory at that path, and box startup
fails visibly if the canonical mount is unavailable or unwritable.

To rescue durable files from an older box, inventory first (read-only), review, then name every
top-level entry explicitly:

```sh
sbx exec skein-fleet skein shared import gadget-demo-feat-topic-research
sbx exec skein-fleet skein shared import gadget-demo-feat-topic-research \
  --include CASE_PREP.md --include reference-documents --apply
```

Hidden state, workspaces/repos, symlinks, sockets/devices, credentials, dependencies, and build
outputs are excluded. Unreadable source files are skipped and reported without privilege escalation.
Apply never overwrites or merges an existing destination and records imported names plus warnings in
a receipt under `~/.skein/repos/<id>/runs/imports/`.

## What a repo keeps of its past boxes

`~/.skein/repos/<id>/runs/`, on the machine skein's home is on, is plain files to open or `jq`: each
box's journal (`journals/<box>.md`) as of its last stop, one line for each box destroyed
(`destroyed.jsonl`, which was the store's `history.jsonl`), import receipts (`imports/`) and the hand-off briefs an old skein left (`handoffs/`). No box sees the
directory, so give an agent a file from it by copying it into `~/shared` or the box.

What a box has spent is on Settings → Cost, which reads its conversations and still counts a box that was
destroyed. A `telemetry/<box>.jsonl` there is an older skein's own count, which nothing adds to now.
Do not compare the two: that count took an answer once for each block of it (its text, each
tool call), so its token totals are too high, nearly twice in the one conversation measured.
Delete them if you have no use for them (SKEIN-2117).

## The store is `store/data`, not `store/.claude`

Claude Code asks before every write to a path under a `.claude` directory, judging the path as
written and where it leads, in auto mode and with `--add-dir` alike. Each repo's store was
`~/.skein/repos/<id>/store/.claude`, so every memory note, every mailbox post and every edit of a
surfaced file asked. It is `store/data` now (SKEIN-1330, `docs/decisions/store-is-not-dot-claude.md`).

- **A store made by v0.1.0** is not moved by this skein: its row in `~/.skein/repos.json` still
  names `store/.claude`, and it is read and written there, with the prompts above. Do not empty that
  directory: skein makes a new, empty store wherever the row points. To move one, stop the server
  and every box of the repo, rename `store/.claude` to `store/data`, move `shared-home/` out of it to
  stand beside it if it is there, change the row's `store` to the new path, and start again.
- **Memory** is the store's `memory/`, set as `autoMemoryDirectory` in the box's own
  `.claude/settings.local.json` rather than reached through a link under `~/.claude`. The checkout's
  `.claude` links only the store's `skein/` and what Claude Code reads there (`skills/`,
  `commands/`, `agents/`, `output-styles/`, `rules/`); a link a box had to its memory or mailbox
  is removed at its next start.
- **A file a project keeps out of git** (a `.env`, local config) goes in the repo's `~/shared`,
  and the agent copies it into its checkout. The store's `shared-paths.txt` and `shared-rw/`, which
  once put such files into every checkout, are no longer read (SKEIN-1619); a store that still
  holds them keeps them, and what is in `shared-rw/` can be moved to `shared-home/` beside the
  store by hand.

## Configuration

In an sbx sandbox, `sbx exec skein-fleet skein doctor` reports the resolved registry, the bind address, the cockpit URL, whether `git` and
`curl` are on `PATH`, and the warden (`cmd_doctor`, `src/bin/skein.rs`) — run it first if something
looks off. Most settings live in the cockpit, under Settings, and are saved to
`~/.skein/config.json`; the variables below are the rest, plus the few that override a setting for
headless use. Set them inline, or drop them in a **`.env`** (loaded automatically at startup from
the cwd upward; real env vars still win). Copy [`.env.example`](../.env.example) to `.env` and you
can just run `skein` / `skein-server` with no prefix:

| var | what | default |
|-----|------|---------|
| `SKEIN_HOME` | skein's own dir (`repos.json`, embedded `kit/`, cloned repos) | `~/.skein` |
| `SKEIN_ADDR` | server bind address | `127.0.0.1:7878` |
| `SKEIN_ALLOWED_ORIGINS` | where a reverse proxy of yours serves the cockpit: a comma-separated list of hosts, `host:port` or whole origins. An entry with no port means the scheme's own port, or the port the proxy passes on in `Host`. Needs no entry: loopback, any `*.ts.net` host, and any Tailscale IP — CGNAT `100.64.0.0/10` and `fd7a:115c:a1e0::/48` (`from_the_cockpit`, `src/bin/skein-server/door.rs`) | — |
| `SKEIN_LAUNCH_CMD` | launch-a-box template — `{branch}`/`{name}` substituted; a relative path resolves against the server's working directory. **Optional**: unset, skein builds the launch itself (below), so the repo needs no launch script | _(native builder)_ |
| `SKEIN_ATTACH_CMD` | agent-terminal attach — `{name}`/`{dir}` substituted | the box's `skein-agent` tmux session (`agent_session_name`, `src/runtime.rs`) |
| `SKEIN_SHELL_CMD` | shell-terminal command (the **Shell** tab) — `{name}`/`{dir}` substituted | the box's `skein-shell` tmux session (`shell_argv`, `src/sandbox.rs`) |
| `SKEIN_NO_API_AUTH` | `1`, `true`, `yes` or `on` turns off the API token check, so every route answers whoever reaches the port (`switch_set` and `authorised`, `src/apiauth.rs`). For a `skein-server` run outside a fleet, by an owner who has some other boundary. **Refused inside a fleet**: a server under the fleet's doorway or inside a box serves only the reason why, because every box shares the cockpit's network (`off_switch_refused`, `src/apiauth.rs`; [Opening the cockpit](../README.md#opening-the-cockpit)) | off |
| `SKEIN_WARDEN` | `host:port` of the host warden. Set it when the warden was started on another port; the warden's own start line prints the export (`Warden::configured`, `src/warden_client.rs`) | `host.docker.internal:7879` |

`bootstrap.sh` reads a few more. They are not read from `.env`: put them on the `sbx exec … env …
bash < bootstrap.sh` line, as [An sbx sandbox](../README.md#an-sbx-sandbox) does.

| var | what | default |
|-----|------|---------|
| `SKEIN_FLEET_MEMORY`, `SKEIN_FLEET_CPUS` | the sandbox's `-m` and `--cpus`, said again to the install. It refuses unless they match what the sandbox got, then records them in `fleet-size` so an update need not say them again (the size gate in `bootstrap.sh`, before the toolchain is installed). In an Incus container and in skein's own VM, whose size a host command changes in place, an update measures the size again and records it. The numbers to choose are in the README's [sizing table](../README.md#an-sbx-sandbox) | none: the install refuses |
| `SKEIN_SOURCE_URL` | the repository the fleet builds skein from: a fork, or a private mirror with an `sbx secret` behind it | the address last built from, and `https://github.com/prateekreddy/skein.git` on a first install |
| `SKEIN_SOURCE_REF` | the branch or tag to build, or, once there is an install to update, a sha. The cockpit's Update fetches the address and the branch last built; run the install again with these set to change them, and with this one set to nothing for the remote's `HEAD` | the one last built, and the remote's `HEAD` on a first install |
| `SKEIN_NET_STALL_SECS` | seconds a download may stall before the install gives up on it; a whole number, or it is ignored | `60` |

> The `*_CMD` templates run via `sh -c`; values you substitute are shell-quoted, but only
> point them at trusted commands.

**One credential, doing every job it can.** skein needs GitHub in two places: inside a box (push,
open a PR) and on the host (fetching mirrors, reading CI results, the update check). The box side is
a choice of two — a GitHub App or a write token, both under an identity; the account token was a
third until no box could hold it (SKEIN-1643). The host side needs no `gh` CLI: it talks to the API
itself, with `curl`.

Every host call about a repository resolves its credential the same way (`credential_for_repo`,
`src/gitgate/credentials.rs`): the token stored for that repository — the one its boxes push with —
then an exported `GH_TOKEN`/`GITHUB_TOKEN`, then the read-only token under Settings → GitHub
identities, for reads only, and only then a `gh` login if the host has one. The mirror, the CI
check and the update check of one repository therefore use the same token. Everything but `gh` is
read again on each call, so a token replaced in Settings is used at once, without a restart; `gh`
is asked once per run, because asking it can unlock a keyring. `skein doctor` says, per repository,
which one reads and which one writes. Host calls never use the App: an installation token
authenticates an installation, not a person.

**Sizing the fleet.** Every box shares the fleet's memory, CPUs and disk. skein's own VM and an Incus
container change size in place: [Its size](#its-size) is the VM's line, and Settings → Fleet writes
either one's. An sbx sandbox's size is fixed when it is created, since sbx has no resize, so changing
it means making a new one. You choose it on the `sbx create` line in the README's [An sbx
sandbox](../README.md#an-sbx-sandbox), and the table there has the sizes and their defaults. There,
Settings → Fleet shows what this machine has, and the lines to run on the host to make the sandbox
again at other numbers; skein cannot do that from inside the sandbox it would be destroying.

**How skein reaches a box.** skein runs inside the fleet, so it reaches a box by entering
the box's namespace directly (`Place::exec`, `src/place/mod.rs`). There is no `sbx exec` hop to fall
back from, and no transport to choose (`reach`, `src/place/argv.rs`).

## How it fits the sbx setup

skein **reads** each repo's store, which that repo's boxes maintain (its memory), and each box's own
reports (`<fleet root>/.skein/reports/<box>/`, its registry entry among them), and **drives** `git`
and GitHub's API. It owns no state the bootstrap owns. `sbx` is
host-only, so skein inside the fleet runs none of it; what needs `sbx` is a line it shows a person
to run.

## Terminal responsiveness (an invariant worth guarding)

The embedded terminal shares skein-server's async runtime with everything else: the SSE
fleet stream, every JSON handler, and the WS↔PTY bridge are all tasks on the same tokio
workers. So **no request handler or stream may run blocking work inline** — anything that
shells out (`git`, `curl`, a box's `tmux`) or touches the filesystem must go through
`tokio::task::spawn_blocking`. A single inline blocking call freezes its worker for the
whole duration and starves any terminal websocket scheduled on it: keystrokes stop echoing
until it returns.

The subtle case was the 2s fleet-snapshot tick (`load_views` — a per-box `git`,
1-2s for a busy fleet). Run inline it caused a periodic "typing lags **only when the box is
idle**" freeze — mid-stream the output flood hid the gap, but at rest a lone keystroke's
echo waited out the stall. Every `skein::` call in `src/bin/skein-server/` is on `spawn_blocking`
for this reason; the regression is guarded by
`a_stalled_fleet_read_does_not_hold_up_other_requests` in `tests/server/routes.rs` (pins the
server to one worker, makes the jobs queue `load_views` reads a FIFO so the snapshot parks on it,
and asserts a concurrent request isn't blocked). It replaces a test that made `load_views` sleep
through the `$SKEIN_LS_CMD` listing, which went with that listing (SKEIN-1513, SKEIN-1969). Separately, each accepted connection sets `TCP_NODELAY` (our own accept loop, not
`axum::serve`) so Nagle's algorithm can't coalesce single-keystroke packets. Both matter:
the socket must be fed promptly *and* flushed promptly.

## What only a live fleet can answer

The tests run against fakes, and against real `bwrap` where the question is a mount. What is left
needs a real sandbox, so it is written as checks a person runs
once after a rebuild: the command, what a pass looks like, and **what a failure means**, because
half of these fail in a way that looks like something else. `skein doctor | head -1` first — every
check is a claim about some build, and twice they have been pinned on the wrong one.

1. **The cockpit's door is open before any box exists.** Inside the sandbox, `ss -ltnp | grep
   :7878` names `server-doorway.py` on a fleet that has only been created. *Failure means* the port
   stood free for an interval after create, and the first box to bind it in that interval becomes
   the cockpit and is handed the fleet token (architecture §3) — the one failure here that is a
   security failure rather than an inconvenience. An upgrade must keep the same socket: re-running
   `bootstrap.sh` (or `-USR1` to the doorway) leaves its pid and its listening descriptor unchanged,
   and an open tab reconnects on the same URL. And the door comes back by itself: after `kill -9` of
   the doorway, the published port refuses for well under a second and then answers. A
   `skein-server` still holding :7878 with no doorway above it means `PR_SET_PDEATHSIG` did not take
   in that image; nothing on the port for two seconds or more means the supervisor's delay is not
   conditional in that shell.
2. **A squatter is not taken for the doorway.** Bind :7878 from inside a box, then restart
   `skein-server`: `door_holds_port` answers no, because the doorway's stamp is not on the port.
   *Failure means* the check was a TCP connect, which a squatter accepts exactly as the doorway
   does. skein publishes nothing itself (SKEIN-576), and since SKEIN-1515 nothing asks the warden
   to publish either: the create line's `-p 7878:7878` is the only publish.
3. **The volume a serving fleet mounts is covered.** From inside any ordinary box, `cat "$SKEIN_HOME/private/api-token"`, `ls "$SKEIN_HOME/credentials"` and `ls
   "$SKEIN_HOME/private/github-pats"` all fail, while the box's own store, checkout and git token still
   read — check one in the same breath, so a pass means "covered" rather than "broke everything".
   *Failure means* the fleet predates the cover or the launcher in the sandbox is stale; a box that
   can read `credentials/` is the fleet. Recreate the fleet, or at least restart every box.
4. **The disk figure names the filesystem that is full.** `skein doctor | grep -A1 "fleet disk"`
   names both filesystems with their percentages, and past 85% names what to clear on each. Compare
   with `du -sxm` over the boxes and `df -Pm /` in the sandbox: a disagreement larger than a box's
   churn means the in-fleet walk measures something `du` does not.
5. **The warden's record is off the volume.** On the host, the audit log and its tunnels' pids are
   under `~/.skein-warden/` and the warden directory under `$SKEIN_HOME` holds the secret and nothing else.
   *Failure means* the record sits where the thing being audited can rewrite it. And skein and the
   warden each read their own environment: point one at a volume with `SKEIN_HOME` and not the
   other, and every request is refused for a mismatched secret, which reads as a broken warden
   rather than as a disagreement — skein then shows the tunnel's line instead.
6. **Turn state is attributed to its box.** It is in the box's own reports, which no other box can
   write (`<fleet root>/.skein/reports/<box>/`, SKEIN-1896). A running box's `mod.json` there carries
   `"box":"<that box>"`, and one naming another box or none is read as no signal. Its hook edge,
   `turn.json`, carries the same; one without it is accepted on purpose, so a box on
   an older probe does not go dark, but it is not checked either.

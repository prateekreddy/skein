# Operating skein

[`README.md`](../README.md) installs skein, opens the cockpit and puts a box in front of you. This
document is everything after that: the repos a fleet manages, the backlog its boxes claim from, the
credential each one holds, what they may install, and every knob underneath.

It is for the person **running** a fleet rather than deciding whether to try one, so it assumes the
cockpit is already open and does not re-introduce what the README has shown you. Read it through
once and the fleet stops surprising you; past that it is a reference, and every section stands on
its own. The order is the order you meet these things in rather than a sequence you have to follow:
repos first, then what boxes do with work and credentials, then the configuration underneath all of
it.

It is not a design document. [`ARCHITECTURE.md`](../ARCHITECTURE.md) is the signpost to those, and
they answer why skein is shaped the way it is; this one answers what it does today and how to drive
it.

## Registry resolution (first match wins)

1. `$SKEIN_REGISTRY` — full path to `sandboxes.json`
2. `$SKEIN_SHARED/sandboxes.json`
3. `<git-toplevel>/../skein-shared/.claude/sandboxes.json`

## Adding repos

skein manages a set of repos itself — you don't wire anything into the repo. Add one by its git
URL; **a repo is a remote**, and a local path is refused, because skein runs inside the fleet
sandbox and cannot reach a checkout on your machine:

```
skein add https://github.com/org/app.git      # mirrors it into ~/.skein/repos/app/mirror
skein repos                                    # list managed repos
```

…or in the cockpit: **⌘K → "Add a repo…"**. Adding a repo provisions a shared store at
`~/.skein/repos/<id>/store/data` from scratch (memory, mailbox, skills and skein's turn-state probe); how its boxes
push is the credential you pick under Settings → GitHub & keys (below). Boxes are then named `<repo>-<branch>`; create
one from the **New box** dialog (which gains a repo selector once you manage more than one).

The registry lives at `~/.skein/repos.json` (override the home with `$SKEIN_HOME`). The kit that
provisions a box is embedded in the binary and installed under the fleet root — no repo-side kit
needed. The agent runs inside a `skein-agent` tmux session, so reconnecting (attach) re-joins the **same** live
terminal instead of spawning a parallel `claude --continue`.

**Branch names with slashes just work.** Type `feat/auth` in the New box dialog: the sbx box is
named with a slug (`<repo>-feat-auth`, since sbx names can't contain `/`) while the box actually
checks out the real `feat/auth` branch.

**Settings** (⌘K → "Settings…", stored in `~/.skein/config.json`): the default agent, among
others. Where the table below lists a matching `$SKEIN_*` variable, that variable
can hold the matching switch off, and never on. The branch a new box starts from is per repo, on its
card (`base_branch` in `repos.json`), and `fleet::base_branch` checks it against what the remote
actually has (`git ls-remote --symref`) before using it.

**Git auth inside boxes.** HTTPS remotes push with no setup. Every box reaches GitHub **direct**
(the GitHub hosts are in `NO_PROXY`), so git presents the per-repo token skein placed and GitHub
enforces it; no box keeps the sbx proxy's account credential for GitHub any more (SKEIN-1643) —
see [One repo to write, the rest to read](#one-repo-to-write-the-rest-to-read), and SKEIN-548. skein
speaks only HTTPS to git hosts (`docs/decisions/https-only.md`): `skein add` refuses an SSH address
(`git@…`/`ssh://…`) and names the https one to give instead, and a repo registered by a GitHub SSH
address before that is moved to HTTPS when skein starts, with nothing for you to do. One on another
host cannot be moved; the Inbox names it, and adding it again by its https address fixes it.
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

## Per-repo settings

Settings → Repositories is one card per repo: open it and every per-repo setting is there with a
label — the **Plane project** its boxes' tracker tokens bind to, and which **work-tracking
connection** its boxes claim from, picked from the connections you set up under Work tracking. The
connection is a picker, not a URL, because a gateway and the token that mints at it are one thing
(see below).
The card's tags say at a glance what each repo is actually configured to do. These save as you leave
a field — they live in `repos.json`, not in the settings form, so that pane has no Save button to
mislead you.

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
  which walks straight around the claim. It is stored in `~/.skein/tokens/<id>` at mode 0600, never
  in `connections.json`, and there is no route that reads it back — the cockpit is only ever told
  *whether* one is set.

The two halves are one thing because a token minted with PAT *A* is only valid at the gateway *A*
authenticates to. So a repo **picks a whole connection** rather than naming a URL: add as many as
you have backlogs (a self-hosted Plane alongside the shared one, a second product in its own
instance), then choose one per repo. **Not tracked** is a first-class choice, not a blank field, and
◇ Track work only appears on a box whose own repo has a usable connection — a button that can only
fail is worse than no button. Removing a connection is refused while a repo still selects it, by
name, because silently untracking three repos is a bigger edit than the click asked for.

Give a repo its Plane project on its row in Settings → Repositories (paste the project URL; skein
reads the uuid out of it), then open a box and press **◇ Track work**. The host mints that box its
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

**⟳ Update rules delivers a correction without taking the box's config back.** Installing once and
handing off is what makes the config the box's — but it left no way to fix a rule that turned out to
be wrong, and one did: upstream moved decomposition from `capture` per child to `decompose`, and
every box already wired kept the superseded version. The button appears on a box only when this
repo's store actually holds something newer, which the host answers from two file reads without
waking a single box. One rule governs what it does: **skein never overwrites an edit it can see.**
A document still byte-identical to what skein installed is replaced; one the box changed is reported
and kept. Boxes wired up before skein recorded what it wrote are a genuine third case — stale and
edited are indistinguishable there — so they are named rather than guessed at, and shift-click takes
them once you say so.

**Every box writes to Plane as you.** The gateway keeps your PAT against each agent it mints, so
Plane's activity log shows your name, not a per-box user — `<you>/<box>` is the gateway's *holder*
string, not a Plane account. What one token per box buys is the lease: a distinct holder, so two
boxes cannot both hold the same item, plus `held` telling a box what it was in the middle of, and
revocation that retires one box without disarming the fleet. Destroying a box revokes its token
first; if the gateway can't be reached, the destroy still completes and says so on stderr, so you
know to retire that one by hand.

The box then gets `capture` / `claim` / `heartbeat` / `complete` plus Plane's own tools — cycles,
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
with `skein login claude` instead.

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
is left alone either way. skein's own per-turn telemetry is separate and stays in the repo's store.

Skein installs `jq` and mandates `tmux` as the minimal box substrate. Probe scripts live once in the
mounted shared store. `GET /api/health` exposes dependency/hook failures.

### One disk or two

A fleet sandbox carries two disks: the root filesystem the boxes live on (`DOCKER_SANDBOXES_ROOT_SIZE`)
and a second mounted at `/var/lib/docker` (`DOCKER_SANDBOXES_DOCKER_SIZE`). Both are fixed when the
sandbox is created — sbx has no resize — so changing either destroys and recreates the VM.

Two ceilings means guessing the split in advance and rebuilding when the guess is wrong. **Docker
shares the fleet disk** (Settings) removes the guess: dockerd's data root moves to `<fleet-root>/.docker`,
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

Nothing is installed, and the command still fails. The ask lands in a queue in the fleet root
(`$SKEIN_FLEET_ROOT/.skein/substrate/requests`), the cockpit's package panel badges it, and the
fleet's owner approves or denies it there. Approving installs it once, for every box, and by default
records it in `~/.skein/substrate.json` on the **host** so a rebuilt sandbox reinstalls it — untick
"remember" at approval time to install it now without recording it. Identical asks collapse into one
decision however many boxes make them, or however often an agent retries.

This is a chokepoint and an audit trail, not a security boundary: any box can already reach the
fleet agent's token, and skein deliberately puts no wall between boxes. What it buys is that a
package changing the toolchain under every box does not get installed because one agent decided to.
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
no fleet-wide token in their place, until you choose one. The Inbox asks, and the repository's card
under Settings → Repositories is where it is answered, by giving it a token of the identity it
belongs to ([`one-identity.md`](decisions/one-identity.md)).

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
placed, and its card says so rather than offering a field that could not work.

#### Setting it up

Create a GitHub App — no domain, no webhook, no hosting; it is a credential-minting primitive, and
the traffic is outbound only. Untick **Webhook → Active**, leave the callback blank, set permissions
to **Contents: write**, **Pull requests: write**, **Issues: write**, **Checks: read** and
**Actions: read**, choose *Only on this account*, generate a private key to
`~/.skein/private/github-app.pem`, and install it on the repos you want reachable. Put the App ID in
Settings.

The two reads are required (SKEIN-1344): they are how an agent sees whether CI passed. An App
without them still mints tokens that push, because skein asks again without them when GitHub
refuses, and the repo card and the GitHub & keys status say **App misconfigured**, naming the
permission to grant under the App's *Permissions & events → Repository permissions*. A
permission added to an App only applies once the installation accepts it, on GitHub's page for
the installation.

The installation list is then the only control: a repo the App is installed on is readable, and one
it is not is not. Adding one takes effect at the next refresh with nothing to re-mint.

Until an App (or a stored token, below) exists, **nothing is scoped** — the setting has no effect and
every box keeps whatever fleet-wide credential you chose. That is deliberate: scoping with no way to
issue a write token would not narrow a box's reach, it would take pushing away from every box at once.

#### The three paths, all opt-in

There are exactly three ways a box gets GitHub credentials, and **none of them is a default**:

| Path | What a box holds | What it costs you |
|---|---|---|
| **GitHub App** | a write token for its own repo, an hour at a time, plus read over your installs | one App, installed where you want it readable |
| **Per-repo PAT** | a write token for that one repo — or, if you shared it, for every repo sharing it | one token per repo, rotated by hand |
| **This account's `gh` token** | your whole account, in every box | nothing to set up — and no narrowing either |

The third used to be on by default, which made the broadest of the three the one nobody chose. It also
announced itself: `gh` keeps its token in the system keyring on a modern Linux, so startup asked to
unlock your keyring — every launch — before you had said which path you wanted. It is now off until
picked, seeded once and remembered, and the first-run checklist asks for a choice rather than making
one. Turning it off changes nothing for a fleet already running on it: the secret lives in sbx's own
store, so it stays seeded and boxes keep pushing.

**A per-repo PAT is asked about before it is saved.** Storing one on a repo's card or under GitHub &
keys first asks GitHub whether it can push to every repository it is to cover (SKEIN-1239). If
GitHub rejects it or says it cannot push, nothing is saved, the token stored before keeps working,
and the refusal names each repository and what GitHub said. If GitHub cannot be reached it is saved
and its card says it has not been checked yet; the server's twenty-minute tick asks again and
either clears that or shows what GitHub answered.

**A per-repo PAT can be shared, and sharing widens every box that holds it.** When you add a repo,
the dialog offers "paste a new token" or "use the token another repo has", and an existing repo's
card offers the second too (SKEIN-1241). It adds the repo to that token's list in
`github-pats.json` — one token, one file, so replacing it on any of their cards reaches them all —
after GitHub has said the token can push to that repo; from a card, the token the repo had of its
own is forgotten. The cost, which the dialog and the card state before you confirm: a box is
handed its repo's token, and a box can read anything it holds, so the boxes of every repo sharing a
token can push to all of them. That is the
owner's decision of 2026-09-29 (SKEIN-1231: "Allow sharing, with a warning"); before it a stored
token covered exactly one repository and nothing else was accepted. A pasted token still covers
one, a list naming several that was not written by a share is refused where tokens are handed out
(`src/gitgate/credentials.rs`, `WriteCredential::problem`), and a repo removed from skein, or given
a token of its own from its card, leaves the share without taking the token from the others.

`skein doctor` names which path you are on, and says so plainly when you are on none — boxes then
hold no GitHub credential of their own. For every box that means what it says: with nothing placed
and the GitHub hosts in `NO_PROXY`, the box reaches GitHub direct and unauthenticated, so it clones
public repos and is refused everything else. There is no exception since SKEIN-1643: no box stays on
the proxy for GitHub, so none reaches it as the account. `skein doctor` also carries a reachability
line: if the sandbox's egress policy blocks GitHub, the direct path cannot connect, and it prints the
one `sbx policy allow network` command that clears it rather than silently falling back to the proxy.

Prefer not to run an App? Store a **write token** — a fine-grained GitHub token — on each repository's
own card under **Settings → Repositories**; **Settings → GitHub & keys → Without a GitHub App** lists
every stored one and takes one for a repository with no card. It is folded away because it
is the path that asks for more than one credential — the App asks for one key and derives every token
from it. One repository per token, enforced when stored *and* when used — a token covering three
repos is write access to three repos for whichever box receives it, because the credential helper
runs inside the box as the agent's own uid and can route but never contain. Cross-repo reads of
private repos then need an optional read-only PAT, which nothing prompts for.

**What a write token needs**, chosen per repository when it is made on GitHub: **Contents: read and
write** to push, **Pull requests: read and write** and **Issues: read and write** to open a PR and
comment on it, and **Checks: read** and **Actions: read** so agents can see whether CI passed.
skein asks GitHub before saving: a token that cannot push is not saved, and one that pushes but
cannot read check runs or Actions is saved with its card naming the permissions to add (SKEIN-1338).

#### Asking to write another repo

A push elsewhere has no credential of this box's to make it with, and the push itself files the ask:

```
$ git push origin HEAD
skein: asked to write someone-else/private. Request 20260815-101122-4711 is pending approval in the cockpit.
skein: this box's GitHub helper hands its token only to this box's own repository, so
nothing here grants you someone-else/private. That is deliberate, not a misconfiguration —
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
shim also adds the `sbx policy allow network` hint if the direct connection is blocked outright.

```
$ /boxes/.skein/box-session.sh --request-write "$SKEIN_BOX" acme/thing "fix the shared type"
skein: asked to write acme/thing. Request 20260815-101122-4711 is pending approval in the cockpit.
```

The ask lands in `$SKEIN_FLEET_ROOT/.skein/gitgate/requests`, the cockpit's **Repo write access**
panel badges it, and approving mints a token for that repo within a tick. Grants expire after 24
hours unless the approver ticks *keep indefinitely* — unlike an approved package, which should
survive a rebuild, write access to someone else's repository usually wants to lapse. Grants are
listed with their expiry and can be revoked, which takes effect on the next refresh.

Per-box, the switch lives in **box settings**; per-launch, in the launch dialog. Both take effect at
the box's **next start**, because a credential is placed as the box comes up.

## Shared working files

Every managed box exposes the repo's durable working-data directory at
`/home/agent/shared` (`$HOME/shared`). Its canonical host location is
`~/.skein/repos/<id>/store/shared-home/`, beside the store (`store/data`) rather than inside it. A
store kept elsewhere with the old `--store` (gone since SKEIN-1607) keeps it at `<store>/shared-home/`. Writes are visible live in
every box for that repo; concurrent edits use ordinary filesystem/last-writer-wins semantics. A box
writes it without a prompt: it is in the box's `permissions.additionalDirectories`.

A store from before the move has it at `store/.claude/shared-home/`. skein moves it beside the store
the next time it starts a box of that repo. If both places hold files, skein moves nothing and says
so, and boxes leave `$HOME/shared` unlinked until one is left: move what you want to keep into
`store/shared-home/`, remove `store/.claude/shared-home/`, and start the box again. A box that was
already running when the files moved gets `$HOME/shared` back when it restarts.

Real `$HOME` remains private to each box. Skein never shares agent/auth state (`.claude`),
credentials (`.ssh`, `.aws`, gh config), caches, toolchains, sockets, or locks. Startup creates or
repairs the `shared` symlink but refuses to replace a real file/directory at that path, and box startup
fails visibly if the canonical mount is unavailable or unwritable.

To rescue durable files from an older box, inventory first (read-only), review, then name every
top-level entry explicitly:

```sh
skein shared import gadget-demo-feat-topic-research
skein shared import gadget-demo-feat-topic-research \
  --include CASE_PREP.md --include reference-documents --apply
```

Hidden state, workspaces/repos, symlinks, sockets/devices, credentials, dependencies, and build
outputs are excluded. Unreadable source files are skipped and reported without privilege escalation.
Apply never overwrites or merges an existing destination and records imported names plus warnings in
a receipt under `<repo-store>/skein/imports/`.

## The store is `store/data`, not `store/.claude`

Claude Code asks before every write to a path under a `.claude` directory, judging the path as
written and where it leads, in auto mode and with `--add-dir` alike. Each repo's store was
`~/.skein/repos/<id>/store/.claude`, so every memory note, every mailbox post and every edit of a
surfaced file asked. It is `store/data` now (SKEIN-1330, `docs/decisions/store-is-not-dot-claude.md`).

- **When it moves.** At the next start of `skein-server`, by a rename, and `repos.json`'s `store`
  with it. A store kept elsewhere with the old `--store` is yours and is not renamed.
- **If it refuses.** Both `store/.claude` and `store/data` holding files, or a link at either name,
  is refused, the server log names both paths, and the repo keeps `store/.claude` and works as it
  did. Move what you want to keep into `store/data`, remove `store/.claude`, and restart the server.
- **A box already running** loses nothing. Its store is bound into it, and a bind follows the
  directory, not the name, so it goes on writing into the renamed one. What it gets only at its
  next restart: memory read straight from the store, and surfaced files editable. skein's developer box sees the volume itself; its hooks find the store at
  the new name on their own.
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

`skein doctor` reports the resolved registry, the bind address, the cockpit URL, whether `git` and
`curl` are on `PATH`, and the warden (`cmd_doctor`, `src/bin/skein.rs`) — run it first if something
looks off. Most settings live in the cockpit, under Settings, and are saved to
`~/.skein/config.json`; the variables below are the rest, plus the few that override a setting for
headless use. Set them inline, or drop them in a **`.env`** (loaded automatically at startup from
the cwd upward; real env vars still win). Copy [`.env.example`](../.env.example) to `.env` and you
can just run `skein` / `skein-server` with no prefix:

| var | what | default |
|-----|------|---------|
| `SKEIN_HOME` | skein's own dir (`repos.json`, embedded `kit/`, cloned repos) | `~/.skein` |
| `SKEIN_REGISTRY` | full path to `sandboxes.json` | (see resolution above) |
| `SKEIN_SHARED` | shared store dir (`/sandboxes.json` appended) | — |
| `SKEIN_ADDR` | server bind address | `127.0.0.1:7878` |
| `SKEIN_ALLOWED_ORIGINS` | extra WS origins to allow (comma-sep hosts). Always allowed: loopback, any `*.ts.net` host, and any Tailscale IP — CGNAT `100.64.0.0/10` and `fd7a:115c:a1e0::/48` (`origin_ok`, `src/bin/skein-server/door.rs`) | — |
| `SKEIN_SELF` | this box's vmid (kept `live` when its `lastSeen` is quiet) | `$SANDBOX_VM_ID`, which inside a box is the box's name (SKEIN-329) |
| `SKEIN_REPO` | working directory for the tools skein runs (`git`, host-side diffs) **and to launch/attach from** — so relative `*_CMD` paths resolve here | cwd |
| `SKEIN_LAUNCH_CMD` | launch-a-box template — `{branch}`/`{name}` substituted; relative to `$SKEIN_REPO`. **Optional**: unset, skein builds the launch itself (below), so the repo needs no launch script | _(native builder)_ |
| `SKEIN_AGENT` | sbx runtime override; must match a registered Skein runtime adapter | repo/default runtime |
| `SKEIN_ATTACH_CMD` | agent-terminal attach — `{name}`/`{dir}` substituted | the box's `skein-agent` tmux session (`agent_session_name`, `src/runtime.rs`) |
| `SKEIN_SHELL_CMD` | shell-terminal command (the **Shell** tab) — `{name}`/`{dir}` substituted | the box's `skein-shell` tmux session (`shell_argv`, `src/sandbox.rs`) |
| `SKEIN_LS_CMD` | fleet-liveness probe (run via `sh -c`); must emit the `sbx ls --json` shape. A running box shows `live` regardless of `lastSeen`; on any failure skein falls back to `lastSeen` | none: inside the fleet `sbx ls` cannot be asked, and boxes are read from their placement records (`src/sbx.rs`) |
| `SKEIN_RESUME_CMD` | one-click "continue" template — `{name}`/`{prompt}`/`{runtime}` substituted | runtime adapter's native headless resume |
| `SKEIN_NO_API_AUTH` | `1`, `true`, `yes` or `on` turns off the API token check, so every route answers whoever reaches the port (`switch_set` and `authorised`, `src/apiauth.rs`). For a `skein-server` run outside a fleet, by an owner who has some other boundary. **Refused inside a fleet**: a server under the fleet's doorway or inside a box serves only the reason why, because every box shares the cockpit's network (`off_switch_refused`, `src/apiauth.rs`; [Opening the cockpit](../README.md#opening-the-cockpit)) | off |
| `SKEIN_WARDEN` | `host:port` of the host warden. Set it when the warden was started on another port; the warden's own start line prints the export (`Warden::configured`, `src/warden_client.rs`) | `host.docker.internal:7879` |

`bootstrap.sh` reads a few more. They are not read from `.env`: put them on the `sbx exec … env …
bash < bootstrap.sh` line, as [Getting started](../README.md#getting-started) does.

| var | what | default |
|-----|------|---------|
| `SKEIN_FLEET_MEMORY`, `SKEIN_FLEET_CPUS` | the sandbox's `-m` and `--cpus`, said again to the install. It refuses unless they match what the sandbox got, then records them in `fleet-size` so an update need not say them again (the size gate in `bootstrap.sh`, before the toolchain is installed). The numbers to choose are in the README's [sizing table](../README.md#getting-started) | none: the install refuses |
| `SKEIN_SOURCE_URL` | the repository the fleet builds skein from: a fork, or a private mirror with an `sbx secret` behind it. The cockpit's Update passes its own value on (`bootstrap_env`, `src/fleet/server.rs`) | `https://github.com/prateekreddy/skein.git` |
| `SKEIN_SOURCE_REF` | the branch, tag or sha to build | the remote's `HEAD` |
| `SKEIN_NET_STALL_SECS` | seconds a download may stall before the install gives up on it; a whole number, or it is ignored | `60` |

> The `*_CMD` templates run via `sh -c`; values you substitute are shell-quoted, but only
> point them at trusted commands.

**One credential, doing every job it can.** skein needs GitHub in two places: inside a box (push,
open a PR) and on the host (the review queue, PR diffs, merges). The box side is a choice of
two — a GitHub App or a per-repo PAT; the account token was a third until no box could hold it
(SKEIN-1643). The host side used to be a
fourth: it went through the `gh` CLI, which only knows its own login, so choosing a PAT still meant
running `gh auth login` as well — and on Linux `gh` keeps that token in the system keyring, so a
queue polling every three minutes asked for a password every three minutes.

The host now talks to the API itself, and every call about a repository resolves its credential
the same way (`credential_for_repo`, `src/gitgate/credentials.rs`): the token you stored for that
repository — the one its boxes push with — then an exported `GH_TOKEN`/`GITHUB_TOKEN`, then the
read token in Settings for reads only, and only then a `gh` login if the host has one. The queue,
a verdict, a merge and the mirror of one repository therefore use the same token. Everything but
`gh` is read again on each call, so a token replaced in Settings is used at once, without a
restart; `gh` is asked once per run, because asking it can unlock a keyring. `skein doctor` says,
per repository, which one reads and which one writes.

A GitHub App is the one credential that cannot cover the host side: an installation token
authenticates an installation, not a person, so it cannot say whose review a PR is waiting on. The
queue reports that rather than listing nothing.

**Sizing the fleet.** Every box runs inside one sbx sandbox, and its memory, CPUs and disk are
fixed when that sandbox is created — sbx has no resize, so changing any of them means making a new
one. You choose them on the `sbx create` line in the README's [Getting
started](../README.md#getting-started), and its table is where the sizes and their defaults are
stated. Settings → Fleet shows what this machine has, and the lines to run on the host to make the
sandbox again at other numbers; skein cannot do that from inside the sandbox it would be destroying.

**How skein reaches a box.** skein runs inside the fleet sandbox, so it reaches a box by entering
the box's namespace directly (`Place::exec`, `src/place/mod.rs`). There is no `sbx exec` hop to fall
back from, and no transport to choose (`reach`, `src/place/argv.rs`).

## How it fits the sbx setup

skein **reads** the shared store the sandboxes already maintain (`mailbox/`) and each box's own
reports (`<fleet root>/.skein/reports/<box>/`, its registry entry among them), and **drives** `git`
and GitHub's API. It owns no state the bootstrap owns. `sbx` is
host-only, so skein inside the fleet runs none of it; what needs `sbx` is a line it shows a person
to run, and a read-only `ls` works from anywhere with `$SKEIN_REGISTRY` set.

## Terminal responsiveness (an invariant worth guarding)

The embedded terminal shares skein-server's async runtime with everything else: the SSE
fleet stream, every JSON handler, and the WS↔PTY bridge are all tasks on the same tokio
workers. So **no request handler or stream may run blocking work inline** — anything that
shells out (`git`, `curl`, a box's `tmux`) or touches the filesystem must go through
`tokio::task::spawn_blocking`. A single inline blocking call freezes its worker for the
whole duration and starves any terminal websocket scheduled on it: keystrokes stop echoing
until it returns.

The subtle case was the 2s fleet-snapshot tick (`load_views` — `sbx ls` + a per-box `git`,
1-2s for a busy fleet). Run inline it caused a periodic "typing lags **only when the box is
idle**" freeze — mid-stream the output flood hid the gap, but at rest a lone keystroke's
echo waited out the stall. Every `skein::` call in `src/bin/skein-server/` is on `spawn_blocking`
for this reason; the regression is guarded by
`slow_fleet_snapshot_does_not_starve_concurrent_requests` in `tests/server/routes.rs` (pins the
server to one worker, makes `load_views` sleep, and asserts a concurrent request isn't
blocked). Separately, each accepted connection sets `TCP_NODELAY` (our own accept loop, not
`axum::serve`) so Nagle's algorithm can't coalesce single-keystroke packets. Both matter:
the socket must be fed promptly *and* flushed promptly.

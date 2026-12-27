# skein

> See and steer your fleet of agent boxes. A thin control surface over one shared
> microVM (skein's own, or an `sbx` sandbox; a bwrap namespace per box) and a mounted shared
> store — the layer Conductor-likes have but that's missing from the sbx workflow. *Compose, don't
> reinvent* — see [`docs/architecture.md`](docs/architecture.md); the why is in
> [`VISION.md`](VISION.md). [`ARCHITECTURE.md`](ARCHITECTURE.md) is the signpost to the
> design documents.

**Status:** v0 — a live **web cockpit** (fleet board over SSE) with an **embedded
per-box terminal** (click a box → talk to that agent in the browser) + a CLI. The goal is the
web UI as the *single pane of glass*. What is being built next is in the
project's work tracker.

[![ci](https://github.com/prateekreddy/skein/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/prateekreddy/skein/actions/workflows/ci.yml?query=branch%3Amaster)

Pinned to `master`, deliberately: the archive branches carry old code and an old workflow, so an
unpinned badge would report their permanent red as this project's state.

## Getting started

skein runs a *fleet*: one machine inside your computer that holds every box, with the cockpit as a
page in your browser. That machine can be made in three ways. All three are supported, and skein is
the same in each.

| | needs | its size | the wall around it |
|---|---|---|---|
| [skein's own VM](#skeins-own-vm) | Linux with KVM, or a Mac with Apple silicon | changed at any time | a VM |
| [an sbx sandbox](#an-sbx-sandbox) | macOS or Linux, with Docker Sandboxes | fixed when it is made | a VM |
| [an Incus container](#linux-without-virtualisation-an-incus-container) | Linux; no virtualisation needed | changed at any time | your computer's own kernel, which is weaker |

If you already use Docker Sandboxes, sbx adds no program of skein's to your computer. If you do not,
skein's own VM needs nothing else installed first on Ubuntu or a Mac, and starts by itself. You can
[move from sbx to the VM and back](docs/operating.md#moving-from-an-sbx-sandbox-and-back) later.

skein does **not** need [`gh`](https://cli.github.com). It reads GitHub over the API with a token
you have already given it — see [One credential](docs/operating.md#configuration) — so there is no CLI to install and
nothing to authenticate. `curl` carries those calls and is on every macOS and ordinary Linux.

### skein's own VM

> **Not released yet.** The VM comes with skein v0.3. Until that is out, the install line below ends
> in a `404` and changes nothing, so use one of the other two ways.

**You need:**

* Linux on x86-64 or arm64, with KVM and systemd, and an account that can use `sudo`; or a Mac with
  Apple silicon.
* `curl`, which a Mac and most Linux systems have.
* 20 GB of free disk. The install takes about 6 GB, and your boxes need the rest.
* On Linux other than Ubuntu, the package `passt`, which is the VM's network. On Ubuntu the install
  brings it.

**On Linux, let your account use KVM**, once, and then restart the computer:

<!-- run: kvm -->
```sh
sudo usermod -aG kvm "$USER"
```

If the computer has no `/dev/kvm` at all, it has no virtualisation to give: it is turned off in the
firmware settings, or the computer is itself a rented VM. The install says so and stops. On a rented
VM, use [an Incus container](#linux-without-virtualisation-an-incus-container).

**Install:**

<!-- run: install -->
```sh
curl -fsSL https://github.com/prateekreddy/skein/releases/latest/download/install.sh | sh
```

It prints each command before it runs it, with a `+` in front. On Linux some of them use `sudo`, so
it may ask for your password. It downloads about 0.8 GB, starts the VM, and the VM builds skein.
The build takes about 5 minutes on a small server, and the install says every half minute what the VM
is doing. You can stop watching with Ctrl-C: the VM goes on, and `skein-fleet wait` watches again.

It ends with a link that signs your browser in to the cockpit. Open it, keep it to yourself, and go
on with [your first box](#your-first-box).

**The install puts one command on your computer, `skein-fleet`**, in `~/.local/bin`. If your shell
does not find it, run this, and add the same line to your shell's startup file (`~/.zprofile` on a
Mac, `~/.profile` on Linux):

<!-- run: install -->
```sh
export PATH="$HOME/.local/bin:$PATH"
```

The VM starts with 2 CPUs and 4 GB of memory, which every box shares. Give it more before you run
many boxes: [Its size](docs/operating.md#its-size) has the line. The same document says how to
stop, update, repair and remove it: [Looking after skein's own
VM](docs/operating.md#looking-after-skeins-own-vm).

**What the VM protects is your computer.** An agent runs any command it likes, and so does the code
it downloads. In the VM they can reach one folder of yours, `~/.skein`, and no other file. They
cannot reach a service that listens only on your computer (`127.0.0.1`). They can reach the
internet, and other machines your computer can reach. Between two boxes the walls stop accidents,
not an agent that means harm. [`docs/threat-model.md`](docs/threat-model.md#the-v03-vm) has each
claim with the test behind it. **Most of those tests run on Linux only**: nothing has yet tested the
VM running on a Mac.

### An sbx sandbox

**You need:** [`sbx`](https://docs.docker.com/ai/sandboxes/) (Docker Sandboxes) on your `PATH` with
Docker running, and `git`. macOS or Linux. `jq` inside the sandbox is installed for you. A Linux
machine with no hypervisor, where sbx cannot run, uses an Incus container instead:
[Linux without virtualisation](#linux-without-virtualisation-an-incus-container).

```sh
curl -fsSL https://raw.githubusercontent.com/prateekreddy/skein/HEAD/bootstrap.sh -o bootstrap.sh
mkdir -p "$HOME/.skein"
DOCKER_SANDBOXES_ROOT_SIZE=60g \
  sbx create --name skein-fleet -m 26g --cpus 7 -p 7878:7878 shell "$HOME/.skein"
sbx exec -i skein-fleet env SKEIN_FLEET_MEMORY=26g SKEIN_FLEET_CPUS=7 bash < bootstrap.sh
sbx stop skein-fleet
sbx run -d --name skein-fleet --kit "$HOME/.skein/fleet-kit"
```

**`--kit` on that last line is what makes the fleet survive a restart.** The sandbox has pid 1
`tini` and no init — no systemd, no cron, no `systemctl` — so nothing in it puts the cockpit back
after a stop, and every restart came back with the whole install intact on disk and nothing serving.
sbx's `commands.startup` runs at every sandbox start and is the only hook this sandbox has; the kit
`bootstrap.sh` just wrote is one command, `start-door.sh`, which is the same file a person runs by
hand. Safe to attach on a create as well as a re-attach — it does nothing at all until the fleet is
bootstrapped, so ordering it after the install is a convenience rather than a requirement.


**Those last two lines are not tidying up — without them the fleet stops within half a minute
and stays stopped.** A sandbox that a session started stops once its last session has
*disconnected*, and `sbx exec` is a session. So the install's own third line condemns the fleet it
just built. A sandbox started **detached** is not affected: it keeps running whoever comes and goes.

Measured on 2026-12-09 with sbx v0.55.1 against throwaway sandboxes, ninety seconds per phase:

| how the sandbox was started | then | what happened |
|---|---|---|
| by a session (`sbx exec`) | the `sbx exec` returned | **stopped 15-30s later** |
| by a session | an `sbx exec` held 20s, then closed | **stopped 15-30s after it closed** |
| `sbx run -d` | nothing | ran throughout |
| `sbx run -d` | one `sbx exec … true` | ran throughout |
| `sbx run -d` | one `sbx exec -i … bash` fed on stdin | ran throughout |

`sbx ls` tells the two apart: a fleet that will stay up reads `running (detached)`, and one a
session is holding up reads `running`.

**Starting it again is the same two lines, and they are the only start there is.** After the Mac
restarts, after Docker restarts, or when `sbx ls` shows the fleet as `stopped` or as `running`
without `(detached)`:

```sh
sbx stop skein-fleet
sbx run -d --name skein-fleet --kit "$HOME/.skein/fleet-kit"
```

Do not start it with `sbx exec`. That works, and the fleet then lasts exactly as long as that
terminal is open. Once it is detached nothing else is needed — no session to hold open, nothing
running on the host — and reaching in with `sbx exec` to look at something no longer stops it. An
earlier sbx stopped a detached sandbox too, 33-39s after any `sbx exec` returned (measured
2026-08-28); if yours does, the same two lines put it back. There is no setting for this:
`sbx daemon` offers only `log-level`, `logs`, `restart`, `start`, `status` and `stop`, and
`sbx policy` is network rules.

**The memory and CPUs are named twice on purpose, and the install refuses without them.** Once for
`sbx`, which is the only thing that can set them, and once for `bootstrap.sh`, which is the only
thing that can check them. Omit the flags on the `create` and sbx does not complain — it takes half
your host's memory and **every** one of its cores, decided by nobody, permanently. So the second
mention is not a repetition: `bootstrap.sh` compares what you claimed against what the sandbox
actually got, and stops before it builds anything if they disagree. Forget the `-m` and the two
disagree, which is the point.

If you leave the declaration off, the install refuses and tells you what the sandbox you just made
actually has — so you can approve those numbers by re-running with them, or destroy it and create it
again. It cannot tell you what your *host* has; from inside the sandbox that is not visible. Once
stated, the numbers are recorded and an upgrade does not ask again — but it does re-check, so a
fleet rebuilt at a different size is caught rather than carried forward. `sbx exec skein-fleet skein doctor` reports
whether anybody ever chose them.

**Pick those three numbers for your machine before you paste that.** Memory, CPUs and disk are
**fixed for the life of the sandbox** — sbx has no resize, so changing one means destroying the
sandbox and building a new one, which discards every box's working tree (checkouts live on
VM-local disk, deliberately: see below on mounts). They are the least
revisitable decisions in the install, and the only ones nothing asks you about.

| flag | what it is | if you leave it out |
|---|---|---|
| `-m 26g` | memory **shared by every box**, not one reservation each | sbx takes half your host, capped at 32 GiB |
| `--cpus 7` | cores the fleet may use; leave at least one for the host | sbx takes **every** core, and your machine stutters while the fleet compiles |
| `DOCKER_SANDBOXES_ROOT_SIZE=60g` | one shared disk for every box's checkout and `target/` | sbx gives 20 GB, which eight boxes have exhausted with two `target/` directories |

Too low on memory and a single `cargo build` takes the whole fleet down with it; too high and the
create fails on a host that does not have it. `sysctl -n hw.memsize hw.ncpu` on macOS, `nproc` and
`free -g` on Linux.

**Nothing is built or run on the host.** You download one file and hand it to `sbx`; the sandbox
clones skein, builds it with a toolchain of its own, and starts the cockpit. There is no binary to
install, no service to keep running, and no Rust on your machine — `bootstrap.sh` is the whole
install, it is ordinary shell, and it is worth reading before you run it. It installs the latest
`master`, not a release, and so does every update (`SKEIN_SOURCE_REF` in the
[`bootstrap.sh` table](docs/operating.md#configuration) names another branch, tag or sha, which updates then keep to). The first
build takes minutes, and that cost is the point: what runs is what was published.

**The `-p` is the cockpit's port**, and it is on the `create` because that is the one thing a
sandbox cannot do for itself and `sbx create` takes the flag. It used to be a fourth line run by
hand, which is a step that can be skipped — and skipping it leaves a fleet that looks installed,
serves nothing the browser can reach, and says so nowhere. **Mappings are fixed at create the same
way mounts are**, so a sandbox made without it needs `sbx ports skein-fleet --publish 7878:7878`
once; that is also the repair if the cockpit is ever alive inside the sandbox but unreachable from
the browser. `sbx ports skein-fleet` on its own lists what is already mapped.

**If you already have repos whose stores live outside `~/.skein`, the second line is not enough.**
Every directory a box must see is named on the `create`, and **sbx fixes mounts at creation** — no
verb adds one later (`sbx --help`; `cp` copies into a sandbox, it does not mount). A store pointed
elsewhere (by the old `skein add <git-url> --store …`) lives wherever you keep it, so it has to be on that line
or its boxes come up with no store, which reads as a broken box rather than a missing mount.

The line above is right for a first install, where every repo will live under `~/.skein/repos`. For
any other case, do not assemble it by hand — **`sbx exec skein-fleet skein doctor` prints the exact one** for what you
have registered, under `create line`. It is the same text the cockpit would put in front of you
before running, so the two cannot disagree:

```sh
DOCKER_SANDBOXES_ROOT_SIZE=60g \
  sbx create --name skein-fleet -m 26g --cpus 7 -p 7878:7878 shell \
  "$HOME/.skein" "$HOME/work/some-repo" "$HOME/elsewhere/another"
```

**If the sandbox dies**, re-run the install lines. `sbx create` on a name that exists is refused
rather than destructive, and the bootstrap is idempotent — it fetches instead of cloning and reloads
the cockpit across its own socket rather than restarting it. There is deliberately no `skein` on the
host to repair a fleet with, so these lines are also the repair. `skein` lives inside the sandbox,
on its `PATH`: the install, every update and every sandbox start link it there, so
`sbx exec skein-fleet skein <command>` runs it from the host.

### Your first box

Three things, in this order: open the cockpit, sign an agent in, and add a repo.

**Open the cockpit with its token**, not `127.0.0.1:7878` on its own. The link that the install of
skein's own VM ends with has it. Otherwise, on the host:

```sh
open "http://127.0.0.1:7878/?t=$(cat ~/.skein/private/api-token)"
```

(`xdg-open` on Linux.) Your browser keeps what the link gives it, so this is a one-time step for each address you
open the cockpit at. A page opened without it says so and shows this same line; see [Opening the cockpit](#opening-the-cockpit).

**Sign an agent in, and don't skip it.** It authenticates the agent runtime once inside the shared
sandbox, and every box inherits that session. Without it each box comes up sitting at a login
prompt, does nothing, and the Inbox lists the login as needing you — the single most common way a
first run goes quiet. The first-run walk's sign-in step and that Inbox item both open a login
terminal in the cockpit.

**Then add a repo** (**+ Repo** in the rail, or ⌘K → "Add a repo…"), press **New box** on its page,
and an agent starts working on it. The board's
first-run walk (`src/web/next/firstrun.js`) says what is left, and in an sbx sandbox `sbx exec skein-fleet skein doctor` diagnoses the environment if anything
looks wrong. For skein's own VM, see [When something is
wrong](docs/operating.md#when-something-is-wrong).

**Creating and destroying an sbx sandbox stays yours.** It is the most privileged thing in skein, and
skein inside the fleet cannot do it at all — there is no skein until the fleet exists. So the create
above is a line you ran, and a later resize or recreate is a line the cockpit **shows you to run**,
with what it is for and what declining costs, and skein notices when it is done. `skein-warden` is
an optional helper on the host: it records what skein reports and lists the host's sandboxes, and it
keeps an SSH tunnel to another of your machines open once you approve it in its terminal. It
creates, destroys and publishes nothing. Without a warden nothing is blocked, so the checklist's
warden step is information, not a gate
([`docs/decisions/warden-audits-and-observes.md`](docs/decisions/warden-audits-and-observes.md)).

### Linux without virtualisation: an Incus container

sbx needs a hypervisor, and many cloud machines have none (`sbx diagnose` reads "no hypervisor
present"). There the fleet is an [Incus](https://linuxcontainers.org/incus/) system container
instead of a VM. Boxes inside it are walled from each other exactly as in sbx (bwrap, Landlock,
cgroups), but **the wall between the fleet and the machine is weaker**: the container shares the
host's kernel, so a kernel flaw is enough to let a box out onto the host, where it lands as an
unprivileged user. The install says so when it finishes, and so does `skein doctor`. Put a fleet
like this on a VM or a machine of its own, not on one that holds anything you would mind a box
reaching.

Measured on Ubuntu 24.04 (arm64, kernel 6.17) with Incus 7.8. **Incus must be 7.x**: Ubuntu's own
6.0 package breaks Docker inside the container. On the host, as your own user:

```sh
# Incus 7.x from Zabbly, the Incus maintainers' own packages.
sudo mkdir -p /etc/apt/keyrings
sudo curl -fsSL https://pkgs.zabbly.com/key.asc -o /etc/apt/keyrings/zabbly.asc
printf 'Enabled: yes\nTypes: deb\nURIs: https://pkgs.zabbly.com/incus/stable\nSuites: %s\nComponents: main\nArchitectures: %s\nSigned-By: /etc/apt/keyrings/zabbly.asc\n' \
  "$(. /etc/os-release && echo "$VERSION_CODENAME")" "$(dpkg --print-architecture)" \
  | sudo tee /etc/apt/sources.list.d/zabbly-incus-stable.sources >/dev/null
sudo apt-get update && sudo apt-get install -y incus
sudo incus admin init --minimal
sudo usermod -aG incus-admin "$USER"     # then log in again, or run `newgrp incus-admin`
```

**If the host also runs Docker**, Docker's firewall drops the container's traffic: its `FORWARD`
chain rejects what it does not know, and on images with a default `INPUT` reject (Oracle Cloud's,
for one) the container cannot even get an address. Accept `incusbr0` in both places:

```sh
sudo iptables -I INPUT -i incusbr0 -j ACCEPT
sudo iptables -I DOCKER-USER -i incusbr0 -j ACCEPT
sudo iptables -I DOCKER-USER -o incusbr0 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
```

These last until the next reboot; `sudo netfilter-persistent save` keeps them, on a host that has
`iptables-persistent`.

Create the container. The memory and CPUs play the same part as on the sbx create, and Incus can
change them later (`incus config set`) without losing anything. `raw.idmap` makes your user and
the container's `agent` (uid 1000) the same owner of `~/.skein`, which is mounted at the same path
inside; the proxy device publishes the cockpit's port on the host's loopback.

```sh
mkdir -p ~/.skein
incus launch images:debian/13 skein-fleet -c security.nesting=true \
  -c limits.cpu=7 -c limits.memory=26GiB -c raw.idmap="both $(id -u) 1000"
incus config device add skein-fleet skein disk source="$HOME/.skein" path="$HOME/.skein"
incus config device add skein-fleet cockpit proxy listen=tcp:127.0.0.1:7878 connect=tcp:127.0.0.1:7878
incus exec skein-fleet -- bash
```

That last line is a root shell inside the container. It gives the stock Debian image what the sbx
image ships, and the start-at-boot that sbx's kit does there:

```sh
apt-get update
apt-get install -y sudo git curl ca-certificates bubblewrap tmux jq python3 build-essential \
  nodejs npm docker.io apparmor procps psmisc
useradd -m -u 1000 -s /bin/bash agent
usermod -aG docker agent
echo 'agent ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/agent && chmod 440 /etc/sudoers.d/agent
mkdir -p /usr/local/share/npm-global && chown agent:agent /usr/local/share/npm-global
echo 'prefix=/usr/local/share/npm-global' > /etc/npmrc

# bwrap needs a user namespace, which the host's AppArmor refuses unless a profile allows it.
cat > /etc/apparmor.d/bwrap <<'EOF'
abi <abi/4.0>,
include <tunables/global>

profile bwrap /usr/bin/bwrap flags=(unconfined) {
  userns,
  include if exists <local/bwrap>
}
EOF
apparmor_parser -r /etc/apparmor.d/bwrap

# The cockpit's door at every container start, as sbx's kit does it there.
cat > /etc/systemd/system/skein-door.service <<'EOF'
[Unit]
Description=Put skein's cockpit door back at container start
After=network-online.target docker.service
Wants=network-online.target

[Service]
Type=oneshot
RemainAfterExit=yes
User=agent
ExecStart=/bin/bash -c 'd=/boxes/.skein/start-door.sh; if [ -x "$d" ]; then exec "$d"; fi'

[Install]
WantedBy=multi-user.target
EOF
systemctl enable skein-door.service

# The host by the name skein looks for it under (the warden, an SSH tunnel it keeps).
echo "$(ip route | awk '/^default/ { print $3; exit }') host.docker.internal" >> /etc/hosts
exit
```

Then the same bootstrap as above, run as `agent`. The two numbers are the ones on the `launch`;
it compares them with what the container got, as it does for sbx. Through `su -`, not
`incus exec --user`: that one leaves out `agent`'s groups, and a cockpit started without `docker`
cannot reach Docker until the container restarts:

```sh
curl -fsSL https://raw.githubusercontent.com/prateekreddy/skein/HEAD/bootstrap.sh -o bootstrap.sh
incus exec skein-fleet -- su - agent -c 'env SKEIN_FLEET_MEMORY=26g SKEIN_FLEET_CPUS=7 bash' < bootstrap.sh
```

There is no detached start to do afterwards: the container keeps running, and `skein-door.service`
brings the cockpit back each time it starts. Open the cockpit with `xdg-open` and the line under
[Your first box](#your-first-box), or through `ssh -L 7878:127.0.0.1:7878` from another machine.
`skein` runs inside the container, so `incus exec skein-fleet -- su - agent -c 'skein doctor'` is
the doctor.

## Web cockpit (the primary surface)

```sh
./target/release/skein-server          # → http://127.0.0.1:7878
```

*(The [install above](#getting-started) is already serving this — `start-door.sh` starts it
at every start of the fleet, so the cockpit is up before you type anything. The raw command is the host
route, against a checkout you have [built](#build) yourself.)*


A self-contained dark page (no build step) that live-updates over SSE. The rail lists every box by
repo, with a dot and a short note for what it is doing; the **Inbox** gathers what needs you (a box
waiting on a decision or a question, a package or write access it asked for, a failed check, a dead
login), and **Fleet** shows every box with what it is doing right now — the in-progress TodoWrite
item its agent reports (`box-task.sh`), or its last message. Click a box to open its **Agent** tab,
an embedded terminal (xterm.js ↔ a persistent tmux session in the box). Each box also gets a
**Shell** tab (its own `skein-shell` tmux session) for running commands yourself, a **Transcript**
tab, a **Rules** tab, and **attachments** — paste, drag-and-drop, or the **Attach** button — hand the
agent any file or folder: a screenshot, a PDF, a spreadsheet, a video, a whole sample corpus. The
agent can't see your clipboard or your disk (it runs in the sandbox), so skein streams each one into
the box under `/tmp/skein-drop-<batch>/` (one directory per drop, so a dropped folder keeps its
structure) and pastes the in-box path — the folder's path for a folder — into the prompt for the
agent to open. Streamed, not buffered, so a large video costs the host no memory. Open boxes stay
live as **tabs** above every page. Drag a tab left or right to put the tabs in the order you want;
the order is kept when you reload.
Move between them with `⌥1`–`⌥9` / `⌥[` `⌥]`, and move the open one with
`⌥⇧[` `⌥⇧]` — chords that work while you are typing in the agent, since the browser reserves
`⌘1`–`⌘9` and the agents use `⌥←`/`⌥→` for word movement. Press `?` for the full key list, under
**Settings → Keyboard shortcuts**.

A box's turn state is read from three places, in order (`turn_state`, `src/signals.rs`): the launch
record, which knows whether the agent is running at all; the engine, skein's mod inside Claude Code,
which sees a permission prompt, a question or a usage limit as it happens; and the hooks' edges as
written. A row that rests on a hook edge alone says so. What the box's screen used to add, and what
says it now, is [`docs/architecture.md`](docs/architecture.md) §11.1.

Signals come through Claude's `Notification`, `TodoWrite`, and turn lifecycle hooks, written as status,
task, session and mailbox files that skein reads and ranks.

Each box's **Files** tab browses its workspace and reads files without leaving skein:
markdown renders (README auto-opens at the root, relative links navigate), images display inline,
everything else shows as text. It reads **the box's own tree** (path-resolved and escape-guarded
inside the box), because a clone-mode box works on its own copy: the host-side clone
is a different checkout on a different branch, and for a repo whose host clone never got a working
tree it is empty — which is how the tab could show nothing while the agent had a full tree. When the
box is down it falls back to that host clone and labels the listing `host clone` rather than
substituting one tree for the other silently.

API, the part you would reach for: `GET /api/{boxes,health}`, `GET /api/events` (SSE),
`GET /api/boxes/:name/files?path=` + `GET /api/boxes/:name/file?path=` (the Files tab),
`GET /api/{repos,settings,mailbox}`, `POST /api/boxes/:name/{stop,destroy,upload}`,
`POST /api/{repos,settings}`, `GET /api/boxes/:name/terminal` (WebSocket).
That is a selection and not the set. Every route is declared in one `Router` in
`src/bin/skein-server/main.rs`, so `.route(` in that file is the list, and it is the only version of it
that cannot go stale.
xterm.js and marked.js are vendored into the binary (served from `/vendor/`), so everything works
with no CDN — important in the firewalled sbx network.

> Loopback-only by default (`127.0.0.1:7878`), and the terminal WebSocket rejects unexpected
> `Origin`s (drive-by / DNS-rebinding guard). Reaching it from another device is [Remote
> access](#remote-access-tailscale), below.

### What one box can see of another

Each box gets a mount namespace holding its own directories and the fleet root's scripts, and
nothing else — the directories that hold every box are covered, so a box created later is hidden
too. Process-level isolation was already there: `/proc/<pid>/{root,cwd,environ,maps}` of another
box is denied, because each box is its own user namespace. What leaked was the filesystem, and that
is what this closes.

This guards against accidents, not a box that means harm: the Docker socket is open to every box and
reaches past these covers. [`docs/threat-model.md`](docs/threat-model.md) states the limits.

Existing boxes migrate by restarting. Nothing moves on disk and no ownership changes — a running box
keeps the namespace it was given, and gets the new one at its next start.

**skein's developer box.** One box can opt out, under *box settings → skein developer box*: the box
you develop and debug skein itself in. It sees every box's files, the tokens placed in them included,
and not skein's own `private/`, because debugging skein means looking at the other boxes. Off by default, per box, and it announces itself on its own terminal at every start —
a box that can read every other box's credentials should never be one you have to look up.

### Opening the cockpit

The API needs the fleet's token, which lives at `~/.skein/private/api-token` (0600). Open the cockpit once
with the line from [Your first box](#your-first-box) — the same one a page without the token
shows — and after that plain `http://127.0.0.1:7878` works. The browser keeps two values made from
the token, a `HttpOnly` cookie and a key in that address's own storage, and needs both. So another
address, such as a Tailscale name, needs its own link once: the same `?t=` with that address in
front. The link is needed again if the browser's data is cleared, and on an iPhone that has not
opened the cockpit for a week, because Safari drops the key then. A
script sends `Authorization: Bearer $(cat ~/.skein/private/api-token)`.

**Why it exists.** Loopback is not the boundary it looks like. A box in the fleet reaches the host
at `host.docker.internal:7878` — measured, not assumed — so before this, any agent could approve its
own write-access request, or un-scope its own box, and collect a real GitHub token for a repo it was
never meant to touch. Static assets and the page itself are still served to anyone; everything that
reads or changes state is not. `SKEIN_NO_API_AUTH=1` turns it off if you have another boundary —
outside the fleet. Inside one, it is refused: the cockpit serves nothing but the reason why.

**To change the token**, which ends every browser's access and every script's: update skein first,
then on the host

```sh
rm ~/.skein/private/api-token                                  # the next request makes a new one
sbx exec skein-fleet /boxes/.skein/start-door.sh                # ends connections still open on the old one
until [ -s ~/.skein/private/api-token ]; do sleep 1; done
open "http://127.0.0.1:7878/?t=$(cat ~/.skein/private/api-token)"
```

and open the new link once at each other address and device. Boxes and their agents go on working.
The second line is for an sbx sandbox. In an Incus container it is
`incus exec skein-fleet -- su - agent -c /boxes/.skein/start-door.sh`; for skein's own VM, see [Changing the cockpit's
token](docs/operating.md#changing-the-cockpits-token).

### Remote access (Tailscale)

Keep skein bound to loopback and let Tailscale carry the tailnet → loopback hop. The tailnet is a
second boundary on top of the token: only your WireGuard-authenticated devices can reach it, with no
public surface.

```sh
# on the host running skein-server:
tailscale serve --bg 7878          # serve https://<machine>.<tailnet>.ts.net → 127.0.0.1:7878
```

Open `https://<machine>.<tailnet>.ts.net/?t=<token>` once from any device in the tailnet (incl. the phone via
the Tailscale app). The `.ts.net` address needs no setting; for a
different reverse proxy, list its host in `$SKEIN_ALLOWED_ORIGINS`, with its port when it is not
the usual one (`proxy.host:8443`).

**On a phone:** the page shows one screen at a time, over a bar with Inbox, Boxes and Fleet. Boxes also
leads to each repo, Memory and Settings. An ask fills the screen with its answers at the bottom, and
Back goes to the screen before. Under a box's terminal are keys for Esc, up, down and Enter; `ctrl`
needs a keyboard that has it.

- **Shared/team tailnet:** restrict *which* users/devices can reach the port with a Tailscale
  **ACL** — that's the access control.
- **`tailscale funnel` (public internet):** removes the tailnet boundary, leaving the fleet's token
  as the only thing between the internet and every box's terminal. Don't.

**Alternative — bind off-loopback directly.** If you'd rather skip `tailscale serve`, bind the
server to a broader interface with `$SKEIN_ADDR` and reach it at the box's own tailnet address:

```sh
SKEIN_ADDR=0.0.0.0:7878 ./target/release/skein-server   # all interfaces
# or SKEIN_ADDR=<tailnet-ip>:7878 to bind just the tailnet interface
```

Then open `http://<machine>.<tailnet>.ts.net:7878` or `http://<tailnet-ip>:7878`. skein
expects tailnet addresses with no per-host config, so changes and terminals work over the raw
tailnet address and the tailnet stays the auth boundary; which addresses it takes them at, and how
to add one, is
`SKEIN_ALLOWED_ORIGINS` in the [knob table](docs/operating.md#configuration). `tailscale serve` is
still preferred where you can use it — it keeps the bind on loopback and gives you real HTTPS.

## CLI (terminal client, same core)

The CLI runs inside the fleet, so from the host each command goes through `sbx exec` or `incus
exec`. skein's own VM has no such way in yet: there you use the cockpit. A box's live terminal is its
**Agent** tab in the cockpit.

```sh
sbx exec skein-fleet skein          # = skein ls — the fleet, the boxes that need you first
sbx exec skein-fleet skein version  # or help
```

Example:

```
  BOX           STATE    BRANCH           SEEN     DIR
● my-feature    active   feat/my-feature  12s ago  ~/work/.../gadget-demo
● bugfix-login  waiting  fix/login        8m ago   ~/work/.../gadget-demo
○ thing-export  stale    export           9h ago   ~/work/.../gadget-demo

3 boxes
```

Every column is as wide as its own widest value (`pad`, in `src/bin/skein.rs`), so a longer box name
or branch moves everything to the right of it. The block above is those three rows put through that
rule rather than a table drawn by hand — the one it replaces had been edited by hand until the
`stale` row no longer lined up with the two above it, which is the one thing a sample of aligned
output cannot afford to get wrong.

The state is what the box's agent last reported (`needs-input`, `waiting`, `working` and the rest).
`active` is a box that runs and has reported nothing, and `stale` one that is stopped. Only when skein
cannot tell whether a box runs does it go by when it was last seen.

## Build

**You do not need this to run skein** — the [install above](#getting-started) builds it inside the
fleet. This is the developer route, for working on skein itself:

```sh
cargo build --release --workspace   # → target/release/{skein, skein-server, skein-warden}
```

To test it or contribute, [`CONTRIBUTING.md`](CONTRIBUTING.md) is the one place that says how: the
command that runs the whole suite, the browser tier's one-time setup, and which tests do not run on a Mac.

## Where to go next

Everything above is the front door. Everything after it — managing repos, a backlog the fleet claims
from, the credential each box holds, what the fleet may install, and every knob — is
[`docs/operating.md`](docs/operating.md), whose own headings are its table of contents.

## Contributing, security, and the licence

* [`CONTRIBUTING.md`](CONTRIBUTING.md) — what you can run without a fleet, the gates your change
  has to pass, and the commit-message voice, which is distinctive enough that it is worth reading
  twenty of them before writing one.
* [`SECURITY.md`](SECURITY.md) — how to report a vulnerability privately, and what counts as one in
  a tool that runs many agents side by side. Please read the scope section: the line between a
  vulnerability and the product working as designed is not in the usual place here.
* [`docs/threat-model.md`](docs/threat-model.md) — what a box can and cannot reach, in one table,
  with the test behind each row.
* [`CHANGELOG.md`](CHANGELOG.md) — how skein got here, every entry traced to a commit.

skein is dual-licensed under [MIT](LICENSE-MIT) and [Apache 2.0](LICENSE-APACHE), at your option.

# Heavy jobs on another machine, and each machine's two switches

SKEIN-1625 (plan 7.3 and 7.4). A design for the owner to agree. Nothing here is built. Written
against master `ffaf5008`, 2026-12-11. A claim marked **[U]** is unverified and has to be tested on
the owner's machines before the item that rests on it is built.

## The owner's answers

On 2026-12-11 the owner took all five recommendations, with one refinement to the first: the
other machine is reachable at an IP address, so pairing asks for an address (an IP or a name) and
never relies on name lookup. Then, the same day: a machine reachable only over SSH is supported
too ("SSH as a second way to reach a machine", below). The questions below now read as decided.

1. **The network between the machines.** Can skein assume the Macs reach each other by name, on
   one network or on Tailscale? skein encrypts on its own either way (below), so this is only
   about reachability.
2. **Opening a port to other machines.** Today the cockpit answers on the Mac's own loopback only.
   A machine that takes jobs must answer other machines too. Recommended: the warden asks you
   once, at the Mac's terminal, the way it asks for the cockpit's port today.
3. **Whose jobs go first on a machine that takes jobs.** Recommended: its own. A visiting job gets
   only cores no local job is waiting for, so lending cores never slows the machine's own work.
4. **The switches on another machine's row in Fleet.** Recommended: shown but read-only, and
   changed in that machine's own cockpit. The sketch draws them as working switches on both rows.
5. **What a visiting job may reach.** Recommended: it may fetch crates and packages, as any box
   can, and gets no token, login, `~/shared` or Docker. No Docker is an exception to "Docker stays
   on for every box" (`docs/decisions/repos-are-the-trust-boundary.md`), so it is yours to make.

## The problem, in the owner's words

One machine runs out of cores while another sits idle. Each machine stays its own skein with its
own cockpit (DECISIONS.md, H, 2026-12-09). The agent decides when a job goes elsewhere. The
wait message shows other machines' free cores, and the agent picks with `--on <machine>`. A
per-repo switch says "jobs may leave this machine". Each machine has two switches of its own:
**holds repos and boxes** and **takes jobs from other machines**. There is no hub.

## What the person sees and does

**Fleet, Machines** (screen 3). One row per machine: name, cores and memory, cores free now,
"seen 12 s ago", and the two switches. Below the rows, the line the sketch already has: "Each
machine is its own skein. A repo moves only when you export it. A repo sends jobs out only if its
page allows it."

**Add a machine.** A pairing, done once per pair of machines, with you at both:

1. On mini-01: Fleet, **Add a machine**, then **Let another machine pair with this one**. The
   page shows a pairing code, good for 10 minutes, and asks for the address other Macs reach this
   one at: an IP address, or a name if your network resolves one. The sandbox cannot see the Mac's name
   (`src/fence.rs:266` reads the sandbox's own hostname).
2. On m3-max: Fleet, **Add a machine**, then **Pair with another machine**. Type mini-01's address and
   the code. Both cockpits then show the other's row.

The code is typed in the cockpit only, never in chat or a box: the rule for tokens (DECISIONS.md,
D) applies to it.

**The repo page** gets the switch the sketch draws: "Heavy jobs may run on other machines". It is
off for every repo until you turn it on, takes effect from the next job, and its note says "The
agent chooses per job."

**The agent's wait line.** Today a waiting job says its place, its reason and what runs now
(`src/plugin/bin/skein-job:333`). When the repo's switch is on and a paired machine has the cores,
it adds one clause:

```text
skein-job: 3rd in the fleet's heavy-work queue: waiting for 8 cores (6 free); running now: …;
  mini-01 has 7.6 cores free (seen 12 s ago): skein-job run --on mini-01 -- cargo nextest run
```

The agent decides, and reruns with `--on`. Nothing is moved by itself.

**A remote job, in the box's terminal**, as a local one reads:

```text
skein-job: sending 1,204 files (38 MB, 12 changed) to mini-01
skein-job: on mini-01: 1st in its heavy-work queue: waiting for 4 cores (2 free)
skein-job: on mini-01: granted 4 cores; starting
…the command's own output…
skein-job: on mini-01: asked 4 cores, used 3.1 avg (peak 4.0), 2.2 GB peak, 4m10s
```

It exits with the command's own status. **Heavy jobs** on Fleet lists it on both machines: on
m3-max as "on mini-01", on mini-01 as "from m3-max · synapse/amber-fox". Both rows have **Stop**.

## Mechanism

### The two switches

Two settings in this machine's `config.json`, written as every setting is, under its lock:

- **Holds repos and boxes.** Off: adding a repo, creating a box and importing a repo are refused,
  each with the sentence "mini-01 is set to hold no repos; turn on Holds repos and boxes in its
  Fleet page". It cannot be turned off while the machine holds a repo; the refusal names the repos
  and offers moving or removing them. Visiting boxes (below) are skein's own and do not count.
- **Takes jobs from other machines.** Off: a new visiting job is refused with "mini-01 does not take
  jobs from other machines now". Jobs already running finish.

A fresh install starts, as recommended here, with the first on and the second off. Each machine reports both in its
status, so the others draw them and never offer a machine that would refuse.

### Finding and trusting each other without a hub

Pairing leaves each machine with a record per peer: its fleet id (the identity `src/fence.rs:43`
already gives a fleet), the name you gave it, its address, its certificate's fingerprint, and a
pair secret. The record is declared state on the volume under the mount cover, as `api-token` is
(`src/apiauth.rs:48`), and never in a box. A whole-skein move must not carry it, any more than it
carries the warden's pairing secret (`src/volume.rs:712`): under `private/`, only what
`src/volume.rs:724` names travels (SKEIN-1152). The peer pairs again.

Each machine that takes jobs answers on a second port, the **machine port**, which serves only the
machine routes and never the cockpit's. Its own port, because every box shares the sandbox's
network namespace (`docs/architecture.md` §9.4): connecting is not authenticating, and the
cockpit's port, its token and its page must stay out of reach of other machines.

- **Encryption.** TLS, each machine with a self-signed certificate made at first run. The pairing
  code carries mini-01's fingerprint, and m3-max presents its own certificate in the pairing
  request, which mini-01 accepts only with the code and then pins. Neither side trusts a name or a
  certificate authority, and a machine in between cannot read or alter what crosses. skein has no TLS library today (`Cargo.toml`
  has none); this adds one.

  **As built (SKEIN-1766).** rustls on its ring backend, TLS 1.3 only, with the certificate made by
  rcgen (the owner's choice: no aws-lc-rs, no OpenSSL). Each machine's certificate is made at first
  need, not at first run: when its machine port starts or it first joins (`machine::pair::identity`),
  as `private/machine/cert.der`, with its key at `private/machine/key` through the credential writer.
  One change from the text above: **the code does not carry mini-01's fingerprint; both proofs bind
  both fingerprints instead**, each side using the fingerprints its own handshake showed, so the
  code stays 20 characters. A machine in between has to show each side a certificate of its own,
  the two sides then prove over different fingerprints, and it cannot make a right proof without
  the code (`src/machine/pair.rs`, "What the proofs bind"). Each `Peer` records the other's
  fingerprint. The machine port asks every caller for a certificate; the pairing route serves any
  certificate (and pairs only with the code), and every other route is served only to a certificate
  a peer paired with. A joining machine trusts any certificate while pairing and only the pinned one
  afterwards, so a different certificate at a peer's address is refused before anything is sent.
  The first pinned route is `GET /machine/hello`, a machine saying who it is. rustls 0.23.48
  deprecates the ring backend because ring has no post-quantum key exchange, so the exchange is
  classical X25519.
- **Authentication.** Every request carries the pair secret. A machine with no record for the
  caller, or a wrong secret, answers nothing.
- **Reachability [U].** The cockpit's mapping is published to loopback only: the rows the warden's
  check is written against are `127.0.0.1` and `::1` (`warden/src/doer.rs:1024`), and a publish
  naming an address is refused (`warden/src/doer.rs:400`). The machine port needs a mapping other
  Macs reach. That is a host act, so it is the warden's to do with the person prompted
  (`docs/decisions/warden-or-prompt.md`), or the person's to type (question 2). Two things are
  unverified: whether `sbx ports` can publish beyond loopback, and whether a sandbox's outbound
  traffic reaches another Mac on the network rather than only the internet. A spike on the two
  Macs answers both before anything is built.

**SSH as a second way to reach a machine.** When the other Mac answers SSH but its machine port is
not published, the pairing records "through SSH" with a host, user and port. The warden, on this
Mac, keeps an `ssh -N -L` tunnel open from a loopback port to the peer's machine port on the
peer's own loopback, using this Mac's own SSH keys and known_hosts: the key never enters the
sandbox, and no box reaches the tunnel (it is the warden's, on the host). Everything inside it is
unchanged: TLS with the pinned certificate and the pair secret, so SSH is only the road, never the
trust. The far Mac then needs no port opened beyond loopback, only SSH (Remote Login). This is
machine-to-machine only; skein still speaks only HTTPS to git hosts
(`docs/decisions/https-only.md`). A tunnel that drops is reopened by the warden, and until it is
the peer reads "not heard from since". With no warden, the person is prompted instead (`docs/decisions/warden-or-prompt.md`): the cockpit
shows the exact `ssh -N -L …` command for this Mac's terminal, filled in, with a copy button,
notices the tunnel come up and carries on; a dropped tunnel shows the same command again. The same
holds for publishing the machine port. **[U]**: that the sandbox reaches a loopback port the warden
opens on the host, checked by build item 1.

**As built (SKEIN-1752).** The address field takes `ssh://user@host`, `user@host`, `:port` for an
SSH port other than 22 and `/port` for a machine port other than 7879 (`machine::tunnel::parse`).
The tunnel listens on this Mac at a port from 41000, picked from the destination so the same peer
gets the same port, and skein dials it at the warden's host (`machine::pair::reach_of`). The warden's
`tunnel` doer accepts exactly `-N -L 127.0.0.1:LOCAL:127.0.0.1:REMOTE -p PORT`, three fixed
options, `-- [user@]host`, and runs it with `-o BatchMode=yes` in front, shown in the approval: an
`ssh` that asked for a passphrase or a new host key would be asking at the terminal the person
approves at, so it fails instead, and the refusal says to run the line once by hand. The warden keeps
the tunnel only while it runs; after a restart it is asked, and the person approves, again. The page
learns a tunnel is up by a TLS handshake at its near end, since `ssh -L` accepts there whether or
not a machine port answers at the far end. Not built: forgetting a peer does not close its tunnel.

Each machine asks each peer for its status every 10 s (a chosen figure, not a measured one): fleet
id, protocol version, architecture, cores, cores free, the two switches, and whether it is in
charge of its fleet. A machine that SKEIN-1624 has stepped back answers "stepped back" and takes
no jobs, once that item lands. The answer is what Fleet's row and the wait line show, with its age. A peer that does not
answer is "not heard from since 14:02", never "dead": skein cannot tell a sleeping Mac from a lost
one, and nothing is done about it (no building for lost machines, DECISIONS.md).

**As built (SKEIN-1741, SKEIN-1777, SKEIN-1780).** The status is `POST /machine/hello`, pinned, and
it goes both ways: the caller sends its own status and is answered with the other's, so the machine
that offered the code, which often has no address for the one that joined (`Peer::address`), still
hears from it whenever it asks (`src/machine/look.rs`). It carries the fleet id, `PROTOCOL`, the
architecture, the cores, the cores free from the heavy-work queue's last recent tick, and the two
switches; a status is fresh for 30 s (`FRESH_FOR`), and is kept in the server's memory rather than
on the volume, so a restart reads "not heard from yet" until its first look. Three things differ
from the text above. **The pin replaces the pair secret on each request**: every pinned request is
mutual TLS against the certificate the other side paired with, which proves the key that the
secret would only have repeated, and a machine holding every record and the secret but not the key
is refused (`tests/server/pair.rs`). **"Stepped back" is not in the status**: a stepped-back
server serves only the take-over page and starts no machine port, so its peers read "not heard
from since". **Forget tells the other machine** (`FORGET_PATH`) when this one has its address, and
forgets here first whatever the notice meets; when it has no address, the other machine finds out
at its next look, when its certificate is refused by the machine it pinned, and forgets this one
then. Either way the side that was forgotten says so on its Fleet page until dismissed. The machine
port admits connections through a doorstep of its own (`MACHINE_ROOM`, `src/knock.rs`), and a
connection leaves it by finishing its handshake with a certificate a peer paired with.

### A job, end to end

1. **Ask.** `skein-job run --on mini-01 -- <argv>` files its request in the box's drop-box as
   today (`src/plugin/bin/skein-job:533`), with the machine named. It also lists the checkout's
   files with `git ls-files -co --exclude-standard -z` into a file beside the request. That runs
   in the box because a box controls its own `.git/config`, and skein runs git only where no box
   can write (`docs/architecture.md` §9.1).
2. **Check.** skein-server refuses, and the job runs here in the local queue with the reason said,
   when the repo's switch is off, the machine is not paired, its status is older than 30 s, it does
   not take jobs, or its architecture differs. That is the wrapper's rule today: it never strands
   the caller and runs under the box's lock when the queue cannot (`src/plugin/bin/skein-job:298`).
3. **Send.** The server reads the listed files straight out of the box's checkout, refusing a path
   that leaves the tree (`src/volume/plan.rs:404`) and leaving out what never travels in a bundle
   (`src/volume/plan.rs:122`); the leftovers are named in the job's first line. It sends a list of
   paths, sizes and modification times; mini-01 answers which it lacks; only those cross, as a tar,
   and files gone since the last job are deleted there. Modification times are kept, so cargo's
   freshness checks hold and a second run is incremental. Ignored files, build output among them,
   are never sent.
4. **Unpack.** mini-01 unpacks into the checkout of a **visiting box**, one per sending box, kept
   between jobs so its build output stays warm. The bundle's extractor already trusts nothing it
   reads (`src/volume/bundle.rs:1`): nothing is created through a link (`src/volume/bundle.rs:774`)
   and no set-uid bit is restored (`src/volume/bundle.rs:39`).
5. **Run.** mini-01 starts `skein-job run -- <argv>` in a new window of the visiting box's own
   session, so the wrapper is a child of the box's tmux server and inside the box's cgroup **[U]**:
   nothing in skein opens a window in a box today, so item 5 proves the cgroup by reading it. That is the condition the
   queue rests on today (`src/jobs.rs:22`): a crossing enters a box's namespaces and not its
   cgroup. The wrapper files into mini-01's own queue, which grants cores, gives the job its own
   cgroup and measures it (`src/jobs/cgroup.rs:1`), exactly as for a local box. Nothing in the
   scheduler (`src/jobs.rs:1080`) changes but one rule: visiting jobs rank after the machine's own
   (question 3).
6. **Report.** mini-01 streams the output to m3-max by byte offset, so a dropped link loses nothing.
   m3-max writes it beside the box's job view, which the box reads and cannot write
   (`src/jobs.rs:155`), and the wrapper prints it and exits with the status. A job stopped from
   either cockpit exits 137, as a local stop does (`src/plugin/bin/skein-job:94`).

**The visiting box** is a box with no agent, no store, no tokens and no `~/shared`. Its repo is
"visiting from m3-max: synapse", which gives it its own tools area and keeps it apart from
mini-01's own repos: repos are the trust boundary (`docs/decisions/repos-are-the-trust-boundary.md`),
and code from another machine is another repo's code. The box isolation is reused whole rather
than a second one written for jobs. It shows under Heavy jobs, not in the rail, and is removed with
its pairing.

**Its network is every box's, and no wall is built (SKEIN-1797).** It keeps the sandbox's network
so it can fetch crates and packages (question 5), and so it reaches what every box reaches. What
each of those would hand it, measured from a box on 2026-12-12 with nothing a visiting box is
denied:

- **The cockpit**, on loopback and at `host.docker.internal:7878`: its API answers 401 without the
  fleet's token (`src/apiauth.rs`); the page it serves to anyone holds no secret. **The machine
  port** serves job routes only to a certificate a peer paired with
  (`src/bin/skein-server/pairing.rs`). A visiting box holds neither the token nor the machine's
  key: it gets the whole mount cover, which keeps the volume's `api-token` and `private/machine`
  and `.skein/private/` out of its reach.
  `tests/fleet_launch/visiting.rs` asserts the cover, plants the cockpit's token and the fleet
  agent's, and looks for both from inside the box.
- **The credential proxy** injected nothing. With no key, a garbage key and the placeholder every
  box is handed, Anthropic, OpenAI and Google all refused, and GitHub through the proxy answered
  401. The proxy goes by destination and placeholder, not by which box asks, and the placeholder is
  a fixed public string (`proxy-managed`). So leaving the placeholder keys out of a visiting box
  removes the accidental path, not a deliberate one: a key the host gives the proxy is a key any
  box can spend.
- **The MCP gateway**, reached through the proxy, asks for no credential at all. It answered
  `initialize` and listed its tools, `mcp-add`, `mcp-config-set` and `mcp-exec` among them.
- **The SSH-agent gateway** on TCP 3129 asks for none either; the agent held no identities.

So the exposure is not nil, but none of it is reached by accident: each needs an address or a
placeholder the launcher does not give a visiting box, and only a job that sets out to use it
does. That is the case `docs/decisions/repos-are-the-trust-boundary.md` names and the owner
accepted for every box: a box that means harm can reach everything in the sandbox, credentials
included. A visiting job is the person's own code, sent by their own paired machine, with no agent
in the box to be turned. A wall would be a network namespace of its own (`bwrap --unshare-net`)
with a forwarder outside it that refuses the sandbox's own addresses, because nothing can run as
root inside a box to filter it there and the sandbox has neither pasta nor slirp4netns. That is
structure that stops no accident, and it would break every download not made through an HTTP
proxy. If the owner wants it anyway, that is its narrowest shape. `docs/threat-model.md` carries
the measurements as rows, with the commands that repeat them.

## Which primitives it composes

- **State.** Declared: the two switches, the repo's switch, the peer records. Requested: the box's
  job request and its file list, never authoritative. Artifact: the output and status the box
  reads. Recorded: the visiting box's checkout and its job history.
- **Signal.** A level per peer, its status with its age, at a declared cadence of 10 s. An edge when
  a remote job ends.
- **Source.** `http`, exec and stream, extended from "GitHub and the warden" to "another skein".
  The pool design sent files with rsync over SSH (`~/shared/skein-notes/pool-design/DESIGN.md` §6);
  that is a fifth way of reaching something, with SSH keys to manage. Streaming over `http` fits
  the four Sources there are, so the primitive set does not change.
- **Operation.** "The visiting box exists and runs", launching a box as today. "The machine port is
  published", whose doer is the warden's and prompted.
- **Act.** Sending a job: running tests twice is running them twice. It is retried only before its
  command starts; after that a lost job is reported, and the agent decides.

## Failure cases and what the person is told

| What happens | What the box is told |
|---|---|
| The repo's switch is off | "jobs of synapse may not leave this machine (its page has the switch); running here" |
| mini-01 not heard from for 30 s, before sending | "mini-01 has not answered since 14:02; running here" |
| mini-01 is a different architecture | "mini-01 is x86_64 and this box is aarch64; running here" |
| mini-01 stops answering mid-job | waits 60 s, then exits 75 with the output so far: "lost touch with mini-01; the job may still be running there" |
| m3-max goes away mid-job | mini-01 runs the job to its end and keeps the output for 24 h; after 30 min with nobody reading, it stops the job |
| A disk on mini-01 too full to unpack | refused before the command starts; running here |
| The job reads git history | no `.git` is sent, so git commands in it fail; said in the job's first line |
| The two machines run different skein versions | "mini-01 runs a different skein; it updates itself when idle" (no older protocol is spoken) |

Exit 75 is the wrapper's existing status for a job that ended without running
(`src/plugin/bin/skein-job:573`).

## Out of scope

- A hub, or one cockpit over several machines (DECISIONS.md, H: the hub plan is no longer first).
- skein choosing to send a job elsewhere, or moving waiting jobs between machines.
- Bringing build output back. A job's result is its status and its output.
- Jobs needing credentials or `.env` files.
- A machine that disappears: nothing fails over, and nothing is rescheduled.
- Running across architectures.

## Build items, in order

1. Spike on the two Macs: publish a port beyond loopback, and reach one sandbox from the other.
2. The two switches in `config.json`, with their refusals and the Fleet rows.
3. Machine identity, certificate and pairing, both cockpit screens, and the peer records.
4. The machine port: status, with the 10 s look and the rows' ages.
5. The visiting box: no agent, no store, no tokens, its own tools area.
6. Sending a job: file list, the quick check, the tar, the run in the visiting box.
7. Output, status and stop across machines; the wait line's clause; the repo's switch.
8. Visiting jobs rank after local ones in the scheduler.

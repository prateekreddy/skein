# Heavy jobs on another machine, and each machine's two switches

SKEIN-1625 (plan 7.3 and 7.4). A design the owner agreed. Build items 2 to 8 are built, each "As
built" note says how; item 1, the spike on the two Macs, is not. Written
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

1. On mini-01: Settings, Other machines, turn on **Let my other machines reach this skein**. A line
   appears with a Copy button, good for one pairing within 10 minutes.
2. On m3-max: Settings, Other machines, paste the line. Both cockpits then show the other's row,
   and say which way jobs can go.

What each step does is "As built: the switch and the line", below.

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

A machine is not paired under a name another paired machine has, since a job and a move name the
machine they go to. Two that already were are told apart: the first keeps the name, and the other's
has the start of its fleet's id after it (`told_apart`, `src/machine/pair.rs`). A machine renamed to
a name another paired machine has keeps its old one here.

Pairing leaves each machine with a record per peer: its fleet id (the identity `src/fence.rs`
already gives a fleet), the name you gave it, its address and its certificate's fingerprint. The
record is declared state on the volume under the mount cover, as `api-token` is
(`src/apiauth.rs`), and never in a box. A whole-skein move must not carry it, any more than it
carries the warden's pairing secret (`src/volume.rs`): under `private/`, only what
`src/volume.rs` names travels (SKEIN-1152). The peer pairs again.

Each machine that takes jobs answers on a second port, the **machine port**, which serves only the
machine routes and never the cockpit's. Its own port, because every box shares the sandbox's
network namespace (`docs/architecture.md` §7): connecting is not authenticating, and the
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
- **Authentication.** Every request is made with the certificate its machine paired with, which
  proves the key behind it. A machine with no record for the caller's certificate refuses it.
- **Reachability [U].** (For skein's own VM this is settled, under "As built: the switch and the
  line".) The cockpit's mapping is published by the create line, `-p 7878:7878`
  (`src/fleet/create.rs`). The machine port needs a mapping other Macs reach. That is a host
  act, so it is one command the person runs (`docs/decisions/warden-audits-and-observes.md`;
  question 2). Two things are
  unverified: whether `sbx ports` can publish beyond loopback, and whether a sandbox's outbound
  traffic reaches another Mac on the network rather than only the internet. A spike on the two
  Macs answers both before anything is built.

**As built: the switch and the line (SKEIN-2087).** The owner's words of 2026-12-25: a necessary
feature that must be simpler and more solid.

- **The switch** is a file, `private/machine/let-in`: off on a fresh install, kept by a restart, and
  not carried by a whole-skein move. The server binds the machine port only while it is there and
  looks again at every pass of its paired-machines loop. Turned off, the listener and every
  connection through it end at once, the open line is withdrawn, and the page says what stops.
  `$SKEIN_MACHINE_ADDR` only says where the port is bound, for tests; it opens nothing.
- **The computer around the fleet** has to pass the port in. For skein's own VM the server writes
  `private/machine/open-port` once it holds the port, and the launcher (`krunboot/src/letin.rs`)
  listens on 7879 on every address of the computer while that file is there, passes connections in,
  and answers in `host.json` with whether it is open, why not, and the computer's addresses. Nothing
  restarts. A launcher older than this answers nothing, and the page says to run `skein-fleet
  update`, which restarts the VM once. From inside an sbx sandbox or an Incus container skein cannot do it,
  so the page shows the one command and the one that takes it back. **[U]**: that `sbx ports
  --publish 0.0.0.0:7879:7879` answers beyond loopback, as Docker's documentation says it does.
- **The line** is `skein-pair://ADDRESS/CODE`: the address and code that were typed apart, in one.
  The code is what it was: one use, 10 minutes, five wrong tries, and both proofs bind both
  certificates, so a line seen after it is used, or after its time, pairs nobody. One made later
  replaces it.
- **The addresses offered** are the computer's own IPv4 addresses that face out: its local network
  first, then Tailscale's, then public ones, and never its containers' bridges. With several, the
  person picks. Pasting the line is the check: the other machine dials that address, and says so if
  nothing answers.
- **Both ways.** Each status says whether its machine lets others in and at which addresses. A
  machine with no working address for a peer tries those, each held to the pinned certificate, and
  keeps the one that answers (`pair::find_way`); a peer paired through SSH keeps its route, also when
  it is paired again. The page says which way works from what was last asked and answered in each
  direction, and what to do for the way that does not.

**SSH as a second way to reach a machine.** When the other Mac answers SSH but its machine port is
not published, the pairing records "through SSH" with a host, user and port. The warden, on this
Mac, keeps an `ssh -N -L` tunnel open from a loopback port to the peer's machine port on the
peer's own loopback, using this Mac's own SSH keys and known_hosts: the key never enters the
sandbox, and no box reaches the tunnel (it is the warden's, on the host). Everything inside it is
unchanged: TLS with the pinned certificate, so SSH is only the road, never the
trust. The far Mac then needs no port opened beyond loopback, only SSH (Remote Login). This is
machine-to-machine only; skein still speaks only HTTPS to git hosts
(`docs/decisions/https-only.md`). A tunnel that drops is reopened by the warden, and until it is
the peer reads "not heard from since". With no warden, the person is prompted instead (`docs/decisions/warden-audits-and-observes.md`): the cockpit
shows the exact `ssh -N -L …` command for this Mac's terminal, filled in, with a copy button,
notices the tunnel come up and carries on; a dropped tunnel shows the same command again. **[U]**: that the sandbox reaches a loopback port the warden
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
not a machine port answers at the far end. Forgetting a peer closes its tunnel, after the notice
that travels through it (`machine::tunnel::close`, the warden's `untunnel` doer).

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
from the text above. **The pin is the whole of the authentication** (the design had each request
carry a secret made at the pairing, which was made and never read, and is gone, SKEIN-2096): every
pinned request is mutual TLS against the certificate the other side paired with, which proves the
key, and a machine holding every record but not the key is refused (`tests/server/pair.rs`).
**"Stepped back" is not in the status**: a stepped-back
server serves only the take-over page and starts no machine port, so its peers read "not heard
from since". **Forget tells the other machine** (`FORGET_PATH`) when this one has its address, and
forgets here first whatever the notice meets; when it has no address, the other machine finds out
at its next look, when its certificate is refused by the machine it pinned, and forgets this one
then. Either way the side that was forgotten says so in Settings, Other machines until dismissed.
**A pairing ends in one place on each machine** (`end_pairing`, `src/bin/skein-server/pairing.rs`),
whichever of them ended it, and the other's visiting boxes go with it. When the other machine ended
it, or skein stopped in between, the `visiting-boxes` reconciler removes them. A machine that cannot
read its own pairings answers 503, never 403, so none of the others takes itself for forgotten. A look
waits 5 s for the machines that have not answered, so one that takes the connection and says nothing
does not make the others stale. A machine that has another name says so in its status, and has it on
the others from then on (`now_called`); it is still found there by the one it had. The machine
port admits connections through a doorstep of its own (`MACHINE_ROOM`, `src/knock.rs`), and a
connection leaves it by finishing its handshake with a certificate a peer paired with.

### A job, end to end

1. **Ask.** `skein-job run --on mini-01 -- <argv>` files its request in the box's drop-box as
   today (`src/plugin/bin/skein-job:533`), with the machine named. It also lists the checkout's
   files with `git ls-files -co --exclude-standard -z` into a file beside the request. That runs
   in the box because a box controls its own `.git/config`, and skein runs git only where no box
   can write (`docs/decisions/a-box-is-covered-not-enumerated.md`).
2. **Check.** skein-server refuses, and the job runs here in the local queue with the reason said,
   when the repo's switch is off, the machine is not paired, its status is older than 30 s, it does
   not take jobs, or its architecture differs. So it does when the folder the job was started in is
   not in the checkout there, once the files are (`folder_of`, `src/remotejob.rs`). That is the wrapper's rule today: it never strands
   the caller and runs under the box's lock when the queue cannot (`src/plugin/bin/skein-job:298`).
3. **Send.** The server reads the listed files straight out of the box's checkout, refusing a path
   that leaves the tree (`src/volume/plan.rs`) and leaving out what never travels in a bundle
   (`src/volume/plan.rs`); the leftovers are named in the job's first line. It sends a list of
   paths, sizes, modification times and permission bits; mini-01 answers which it lacks; only those cross, as a tar,
   and files gone since the last job are deleted there. Modification times are kept, so cargo's
   freshness checks hold and a second run is incremental. Ignored files, build output among them,
   are never sent.
4. **Unpack.** mini-01 unpacks into the checkout of a **visiting box**, one per sending box, kept
   between jobs so its build output stays warm. The bundle's extractor already trusts nothing it
   reads (`src/volume/bundle.rs`): nothing is created through a link (`src/volume/bundle.rs`)
   and no set-uid bit is restored (`src/volume/bundle.rs`).
5. **Run.** mini-01 starts `skein-job run -- <argv>` in a new window of the visiting box's own
   session, so the wrapper is a child of the box's tmux server and inside the box's cgroup **[U]**:
   nothing in skein opens a window in a box today, so item 5 proves the cgroup by reading it. That is the condition the
   queue rests on today (`src/jobs.rs`): a job is in the box's cgroup by birth, and a crossing
   only joins it where the write is allowed (SKEIN-1902). The wrapper files into mini-01's own queue, which grants cores, gives the job its own
   cgroup and measures it (`src/jobs/cgroup.rs`), exactly as for a local box. Nothing in the
   scheduler (`src/jobs.rs`) changes but one rule: visiting jobs rank after the machine's own
   (question 3).
6. **Report.** mini-01 streams the output to m3-max by byte offset, so a dropped link loses nothing.
   m3-max writes it beside the box's job view, which the box reads and cannot write
   (`src/jobs.rs`), and the wrapper prints it and exits with the status. A job stopped from
   either cockpit exits 137, as a local stop does (`src/plugin/bin/skein-job:94`).

**The visiting box** is a box with no agent, no store, no tokens and no `~/shared`. Its repo is
"visiting from m3-max: synapse", which gives it its own tools area and keeps it apart from
mini-01's own repos: repos are the trust boundary (`docs/decisions/repos-are-the-trust-boundary.md`),
and code from another machine is another repo's code. The box isolation is reused whole rather
than a second one written for jobs. It shows under Heavy jobs, not in the rail (the page leaves
every `visiting-` box out of its box list, `personsBoxes`, SKEIN-1799), and is removed with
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

**As built (SKEIN-1744, SKEIN-1798, SKEIN-1800).** Steps 5 and 6 and the wait line, in
`src/remotejob.rs`:

- The job in the visiting box keeps the sending job's id (`skein-job run --id <id>
  --keep-output`), so its window is `job-<id>` and its queue entry there is the visiting box's
  `<id>`. Its wrapper writes its own lines and the command's to `<id>.out` in the box's drop-box,
  and `<id>.exit` after the last byte.
- **Output by byte offset.** The sending machine asks `POST /machine/jobs/output` for what lies
  past what it has; the answer is the length of the job's record, the record as JSON (its state, with the
  status once ended, and its output's size) and the bytes. The status is read before the output, so a job read
  as ended has all of it. The sending machine appends to `signals/remote/<id>.out` in the box's
  state, which the box reads and cannot write, then writes `<id>.end`; the wrapper prints the far
  wrapper's own lines on stderr as `skein-job: on mini-01: …` and the command's on stdout, and
  exits with the status.
- **What is kept of the output has a bound**, on both disks, since the second is a copy of the first:
  64 MB as it is printed, and past that only its last 4 MB, once the command ends, with a line at each
  that says so (`Kept`, `src/plugin/bin/skein-job`). The file is only added to, so an offset stays one.
- **A `sent` job is active** on the sending machine: it holds no cores, the owner can stop it, a
  killed wrapper ends it `gone` and has it stopped there, and it ends `done` with the status its wrapper writes. Heavy jobs
  lists it as running "on mini-01", and the far machine lists its job as "from m3-max ·
  synapse/amber-fox", from skein's own record of the visiting box. **Stop** on either row stops it:
  here it is told there (`POST /machine/jobs/stop`, the far machine's own Stop), and so is Ctrl-C on
  the wrapper; there it is that machine's Stop. Either way the far wrapper says it was stopped and
  exits 137, and that comes back.
- The failure table's rows are built as written, with two figures chosen and not measured: the
  sending machine reads every half second, and the far machine sweeps about once a minute.
  "Lost touch" is 60 s without an answer, then exit 75; "nobody reading" is 30 minutes since the
  last read of its output, then the far machine stops it; output is kept 24 h past its end on
  both sides. A disk too full is refused at the offer, before anything crosses, with "mini-01 has
  1.0 MB free where its visiting box keeps files, and this job's files need 2.0 MB; running here"
  (SKEIN-1798): the files it lacks, against the free room of the filesystem its checkout is on,
  and a disk whose room cannot be read refuses too.
- **The wait line.** After each 10 s look, every box whose repo's switch is on is written
  `signals/machines.json`: the machines heard from within 30 s that take jobs, share this
  architecture and protocol, and have cores free, which are the send's own checks. A waiting
  job's line ends with the one with the most free cores, when it has what the job needs (its
  `--min`, else its `--cores`).
- **The repo's switch** is on the repo page under its settings (SKEIN-1800), saved through `POST
  /api/repos/<id>/settings` as `jobs_may_leave`.

**As built (SKEIN-1830).** The two gaps SKEIN-1744 left, both closed in `src/remotejob.rs`:

- **A window whose wrapper never starts.** The far machine records a job before it opens its window
  (`FarJob`, below), and a send that cannot be recorded is refused, so the job runs here. A look at
  one that finds no `<id>.out` and no status `START_WITHIN` (60 s, chosen, not measured) after
  that gives the job up (`give_up`): it makes `<id>.out` itself, which only one of the two can, and
  a wrapper that did not make it runs nothing. So a job read as given up is one whose command never
  runs, however late its wrapper starts. The answer says `given_up`, and the
  sending wrapper exits 75 with "the job did not start on mini-01; it was not run there". A Stop
  from the sending machine of a job not yet started gives it up the same way, and ends 137 with
  "stopped here before it started on mini-01; it was not run there". The wrapper with
  `--keep-output` no longer runs a command whose output it cannot keep. The job does **not** fall
  back to running here: this design does not say it should, and that is the owner's to decide.
- **A Stop asked just before a restart.** The stop is already on disk twice over: the owner's
  stop file until the tick applies it, then the queue's `stopped` (or `cancelled`, for Ctrl-C)
  with the job's `sent` beside it. The resume path (`jobs::remote::to_send`) now hands such a job
  to the follower as well as every `sent` one, and the follower reads the stop from the queue and
  tells the far machine; the dispatcher starts none for a job whose `<id>.end` is written. The
  queue keeps an ended job for an hour, so a sending machine down longer than that does not tell
  the stop, and the far machine stops the job itself after 30 minutes unread.

**As built (SKEIN-2076).** A job runs once, and its caller is told what became of it, in
`src/remotejob.rs`:

- **A job runs at most once.** Its id is what both machines go by. The far machine keeps a
  record of each id it was sent (`FarJob`, below) and answers a repeat with that, so asking and sending again are safe. It
  starts nothing on part of a body. When every byte has gone and no answer comes, the sending
  machine asks again by the id, for 60 s, and runs the job here only when the other one says that
  it gave the job up and never will run it. The box is told meanwhile that mini-01 may have it.
  With no word in 60 s the job ends 75: "lost touch with mini-01 while this job was being sent; it
  may be running there, so it was not run here", or that mini-01 refused to say and why. A note on
  disk, written before the first byte, has a skein that was restarted in the middle ask as well.
- **The wrapper keeps to the same rule.** When skein here stops answering while it is sending the
  job, the wrapper does not run it here: it cancels it and exits 75. A job skein never began to send
  runs here, as before.
- **A job its machine lost ends.** The far wrapper holds a lock on `<id>.out` for as long as it
  runs. An output with no status whose lock is free is of a job whose box or session is gone, and
  the caller hears "mini-01 lost this job before it ended".
- **A Stop while it is being sent** is told to the far machine too, which gives up a job that has
  not arrived.
- **Its files arrive whole, apart from any other job's**, in `private/machine/incoming/<box>/<id>`,
  before its visiting box is started, and one job at a time puts its files in the checkout.
- **It does not wait for this box's own heavy job.** It is filed first, as waiting for the box's
  lock, and the wrapper takes that lock only for a job that comes back to run here.
- **The protocol version is on every job and repo request and its answer** (`x-skein-protocol`),
  checked in one place on each side. The status and the forget cross between versions: the first is
  how the other's version is learnt, and the second must work whatever it is.

**As built (SKEIN-2107): one link.** Everything one machine asks another goes through
`src/machine/call.rs`. A `Route` says a route's path, who may call it (anyone, a paired machine, or
one of the same protocol), and how much and how long it may take; `served` in
`src/bin/skein-server/pairing.rs` is the one list of what the machine port answers, and its callers
are judged in one place, from the `Route`. A `Link` keeps its connection between two asks, so a job
is followed over one; the machine port ends one that carried nothing for a minute.

**As built (SKEIN-2107): one record.** The machine that runs a job keeps one record of it,
`FarJob` in `src/remotejob.rs`, at `private/machine/visiting-jobs/<box>/<id>.json`: its id, the box that sent
it, its state (`receiving`, `starting`, `running`, `ended` with its status, `lost`, `given_up`), its
output's size, its window, and when it was last read. Sending a known id, asking for output, Stop
and the tidying all go through `FarJob::look`, which brings the record up to what the job's wrapper
has left. Those are two files in the visiting box's drop-box, `<id>.out` and `<id>.exit`: the box
cannot write where the record is, so they are how it says what happened, and once a job is over the
record alone is read. The record and both files go 24 h after the end.

**As built (SKEIN-2122): one interface to where a job runs, and a silent machine is said.**

- **A machine a job is sent to is a `Runner`** (`src/remotejob.rs`): start a job there or say why it
  runs here, its output past a byte, and stop. `runner_for` is the one place that says which a job's
  `--on` names, and a paired machine is the one kind there is. Another kind is one more `Runner` and
  one more line there, and in `offerable` for a waiting job to be told of it: the queue, the
  wrapper, Heavy jobs and Stop ask nothing else of it. Whether the repo's jobs may leave is asked
  before any of them.
- **A job that stays is not a `Runner`.** Its own wrapper starts it in its box, so that it is born
  under the box's memory ceiling, and its output goes straight to its caller. A start, an offset
  and a stop for it would be a second way to do what the wrapper does.
- **Each sent job is followed on a thread of its own**, not all by one loop: an ask of a dead
  connection takes up to 10 s and a Stop there some 8 s, and in one loop every other job's output
  would wait for it, and the 60 s would grow with each job.
- **What a restart needs is on disk**: where the job runs, in the queue; how far its output has
  come, which is the length of `<id>.out`; and since when its machine is silent, `<id>.quiet`
  beside it, which the tick copies to the job's `sent.quiet_since`.
- **A machine silent for 5 s**, a twelfth of the limit, is said on the job's row, "running on
  mini-01 · no answer from it for 40s", until it answers. The limit is as it was: 60 s without an
  answer ends the job here with 75. A skein that restarts asks for 60 s again before it gives up,
  and the row still says since when.
- **A machine that answers and refuses is not silent** (SKEIN-2129): the row gives its reason, which
  says what to do, as when only one of the two was updated. After the same 60 s the job ends with
  75 and that reason. It could be followed for longer, since the machine is there, but a refusal
  lasts until a person acts, and until then whoever waits for the job learns nothing. mini-01 stops
  the job once nobody has read its output for 30 minutes, and it is never run here as well.

**As built (SKEIN-2160): a job is of the worktree it was started in.** Agents work in git worktrees,
so that is where most jobs come from.

- **The box says which checkout, and skein looks it up itself.** The request carries the top of the
  checkout or worktree its list of files is of. skein takes that for a name only: it has to be this
  box's `tree`, below it, or in the box's own `/var/tmp`, where `skein_lane` makes worktrees, and
  every folder down to it is opened without following a link (`Checkout`, `src/remotejob.rs`). From
  anywhere else, the box's HOME with its logins included, the job runs here and says why. So it does
  when the folder it was started in is not in that checkout; it is never run at the top instead.
- **It goes to the same place in the visiting box**, so the jobs of two worktrees share no files and
  no build output there. A worktree the box no longer has is removed there with the box's next job.
- **A job's files do not change under it.** While a job runs in a checkout there, one whose files
  differ is refused, before they cross and again once they are there; one with the same files is
  taken. None starts unless every file is then there with the size, time and mode its list says.
- **A killed wrapper has its job stopped there.** It left the job running until nobody had read it for
  30 minutes, but that is for a sending machine that went away. Here the machine is there and knows,
  nobody can read the output any more, and until the job ends a rerun with other files is refused.
- **What is gone is deleted before the new files are put in place**, with the folders that empties, so a
  folder can become a file and a file a folder. Times are compared to the nanosecond.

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
- **Act.** Sending a job: running tests twice is running them twice. A send is repeated by the job's
  id, which the far machine starts once; a lost job is reported, and the agent decides.

## Failure cases and what the person is told

| What happens | What the box is told |
|---|---|
| The repo's switch is off | "jobs of synapse may not leave this machine (its page has the switch); running here" |
| mini-01 not heard from for 30 s, before sending | "mini-01 has not answered since 14:02; running here" |
| mini-01 is a different architecture | "mini-01 is x86_64 and this box is aarch64; running here" |
| The job's window opens on mini-01 but its wrapper never starts | after 60 s, exits 75: "the job did not start on mini-01; it was not run there" |
| mini-01 takes the job's files and does not answer | asks again for 60 s, then exits 75: "lost touch with mini-01 while this job was being sent; it may be running there, so it was not run here" |
| mini-01 says for 5 minutes that it is still taking the job in, as when its visiting box hangs as it starts | exits 75: "mini-01 has been taking this job in for 5 minutes without starting it; it may be running there, so it was not run here" |
| mini-01 is reached through SSH and its tunnel is not open | "mini-01 did not answer: the SSH tunnel to mini-01 is not open. Open it on this machine, in Settings, Other machines; running here" |
| The command prints without end | the first 64 MB as it comes and the last 4 MB once it ends, with a line that says how much is left out |
| The visiting box or its session stops mid-job | exits 75 with the output so far: "mini-01 lost this job before it ended: its box or session there stopped, or it was killed. How far its command got is not known" |
| mini-01 stops answering mid-job | its row says so and for how long; waits 60 s, then exits 75 with the output so far: "lost touch with mini-01; the job may still be running there" |
| mini-01 refuses to say how the job is, as after only one of the two was updated | its row says so, for how long and why; waits 60 s, then exits 75 with the output so far: "mini-01 refused to say how this job is: ", its reason, "The job may still be running there" |
| m3-max goes away mid-job | mini-01 runs the job to its end and keeps the output for 24 h; after 30 min with nobody reading, it stops the job |
| The visiting box does not start | "its visiting box would not start: " and why; running here. The job on m3-max keeps it, and mini-01's record of the job keeps it for a sender that lost the answer (`FarJob::why`); mini-01's board shows no visiting box, so it says nothing there |
| The job was started in a checkout that is not the box's own, nor in its `tree` or `/var/tmp` | "it was started in the checkout at /home/agent/x, and files are sent only from this box's own checkout, from worktrees inside it, and from those in its /var/tmp; running here" |
| An earlier job of the same checkout still runs on mini-01 and this one's files differ | "mini-01 still runs this checkout's job j-1a2b3c4d, and this job's files differ, so they would change under it; running here" |
| Its wrapper is killed | mini-01 is told to stop the job |
| A disk on mini-01 too full to unpack | refused before the command starts; running here |
| The job reads git history | no `.git` is sent, so git commands in it fail; said in the job's first line |
| The two machines run different skein versions | "mini-01 runs a different skein from the machine asking it, so no job or repo goes between them until skein is updated on mini-01 too; running here", or "on the machine asking it", whichever is older (no older protocol is spoken) |
| Stop, when only one of the two was updated since the job was sent | the Stop is refused like every other job request; once that machine has refused for 60 s, before the Stop or after it, the job ends here with 137: "stopped here, but mini-01 did not stop it", the reason above, "it may still be running there, where Stop on mini-01's own Heavy jobs ends it" |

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

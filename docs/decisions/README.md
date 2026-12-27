# Decisions

A record here is a question about this project that has been **settled**, written down where every
contributor, every reviewer and every agent working in a checkout can read it, and where a test or a
file and symbol can prove it wrong. Before building something, read the records it touches; before
reopening one, read why it was closed.

These used to live in agent memory, which only the boxes of one person could read and no review
could check. Memory now keeps a one-line pointer to each record, and the record is the source.

## What a record carries

Every record has the same fields, in this order:

- **Decision** — what was settled, in one or two sentences.
- **Date** — the day it was settled.
- **Decided by** — who settled it. The project owner, unless a record says otherwise.
- **Why** — the incident or the argument that settled it. The incident is the part a reader can
  argue with; a rule without one is just something to route around.
- **Rules out** — what a contributor must not do because of it.
- **Enforced at** — the file and symbol, test or command where the code holds it. Where nothing
  enforces it yet, the record says so rather than leaving the field out.

A record follows the project's first rule, *derive, do not assert*, which
[`CONTRIBUTING.md`](../../CONTRIBUTING.md) states: a claim about the code names the file and the
symbol or gives the command. `tools/docs-check.py` holds that the files, tests and commands named
here exist.

A record is changed when the decision changes, in the same commit as the code that changes it. It is
not deleted: a reversed decision says what replaced it and why.

## The records

| record | what it settles |
|---|---|
| [move-forward-not-compatible.md](move-forward-not-compatible.md) | no backwards compatibility, as long as the current boxes and repos are carried to the new version |
| [versions-roll-out-when-idle.md](versions-roll-out-when-idle.md) | agent CLIs and Rust toolchains are known versions; Claude Code rolls out by itself above a floor, a toolchain by the owner's press, applied to a box when it is idle |
| [warden-audits-and-observes.md](warden-audits-and-observes.md) | the warden audits and observes, and keeps a tunnel open; every other host act is one command the person runs, detected by looking |
| [warden-or-prompt.md](warden-or-prompt.md) | superseded: a privileged host act is done by a warden that can, or the person is prompted |
| [review-engine-removed.md](review-engine-removed.md) | what left with the merge train and AI review engine, and where to find it |
| [one-identity.md](one-identity.md) | what skein does on GitHub it does as you, never as a second actor |
| [https-only.md](https-only.md) | skein speaks only HTTPS to git hosts: SSH refused at add |
| [github-through-one-interface.md](github-through-one-interface.md) | once the GitHub broker is on, a box reaches GitHub only through it, holding placeholders, and the old routes are absent |
| [install-is-one-sandbox-command.md](install-is-one-sandbox-command.md) | the install is one file handed to `sbx`, with nothing built or run on the host; reversed in part for the libkrun fleet by the-host-runs-skein-fleet.md |
| [a-fleet-runs-in-one-of-three-ways.md](a-fleet-runs-in-one-of-three-ways.md) | sbx stays beside skein's own VM and the Incus container, and each is one record in the source |
| [pr-summary-calibration.md](pr-summary-calibration.md) | the depth of a pull request summary, and saying what was not read |
| [propagation-is-not-reporting.md](propagation-is-not-reporting.md) | the shared login moves on presence and is reported on liveness |
| [login-is-judged-by-its-last-refresh.md](login-is-judged-by-its-last-refresh.md) | which copy of a rotating login is the working one |
| [tests-never-reach-a-live-fleet.md](tests-never-reach-a-live-fleet.md) | a test that has not pinned its paths refuses to run |
| [parallel-agents-share-more-than-files.md](parallel-agents-share-more-than-files.md) | what agents working in one checkout share besides their files |
| [commit-before-the-gates.md](commit-before-the-gates.md) | an agent commits its work before the full gate run, not after |
| [master-moves-only-to-a-green-commit.md](master-moves-only-to-a-green-commit.md) | a merge is tested on a `ci/` branch, and `master` is fast-forwarded only to a commit CI has passed |
| [build-output-stays-in-the-worktree.md](build-output-stays-in-the-worktree.md) | an agent's build directory lives inside its own worktree |
| [tracker-state-lags-the-code.md](tracker-state-lags-the-code.md) | the git log, not the tracker's state, says whether work is done |
| [shared-home-outside-claude.md](shared-home-outside-claude.md) | a repo's shared working files live beside its store's `.claude`, not inside it |
| [store-is-not-dot-claude.md](store-is-not-dot-claude.md) | a repo's store is `store/data`, and nothing a box writes is reached through a `.claude` path |
| [project-files-go-in-shared.md](project-files-go-in-shared.md) | a file a project keeps out of git goes in the repo's `~/shared`; `shared-paths.txt` and `shared-rw/` are gone |
| [repos-are-the-trust-boundary.md](repos-are-the-trust-boundary.md) | a box is accident-prone, not hostile: three levels of guard against mistakes, and what the owner accepts by not defending against a hostile box |
| [machine-only-history-is-recoverable.md](machine-only-history-is-recoverable.md) | a box can rewrite or delete a branch in its machine-only repo's master copy; the mirror keeps the old tip and the repo's page says so |
| [skein-is-a-mod.md](skein-is-a-mod.md) | skein's plugin carries a Claude Code hooks module beside its command hooks, and how a feature is added to it |
| [the-vmm-is-jailed.md](the-vmm-is-jailed.md) | the process that runs the fleet's VM starts in a jail skein builds: namespaces, a read-only root, Landlock, seccomp and cgroup limits on Linux, a Seatbelt profile on macOS |
| [the-vmm-is-booted-by-skein-krun.md](the-vmm-is-booted-by-skein-krun.md) | the fleet VM is booted by `skein-krun` with libkrun 2.0's crate, inside the jail: passt, a virtio-fs share with cache timeouts 0, five data volumes, loopback-only ports, a unix control socket |
| [the-host-runs-skein-fleet.md](the-host-runs-skein-fleet.md) | the host runs `skein-fleet`, installed by one readable curl line; every action it takes is a printed command, and uninstall undoes exactly what install did |
| [a-box-has-a-disk-of-its-own.md](a-box-has-a-disk-of-its-own.md) | disk limits are soft: a box is told and asked, never held while the fleet has disk; past the fleet's floor its next command is held; each box's use is read from its own project quota where `/boxes` keeps them, walked where it does not |
| [harness-as-a-plugin.md](harness-as-a-plugin.md) | research, parked and superseded by skein-is-a-mod.md: which part of the box harness could be a Claude Code plugin |
| [less-structure-around-the-agent.md](less-structure-around-the-agent.md) | structure around the agents is kept for accidents, resources, credentials and the person's attention; otherwise the agent has control |
| [five-nouns-replace-the-primitives.md](five-nouns-replace-the-primitives.md) | skein is described with state, request, signal, act and reconciler, and `docs/architecture.md` says only what the code does |
| [a-signal-says-where-it-came-from.md](a-signal-says-where-it-came-from.md) | turn state is what the engine and the hooks report, and says which it rests on; every board signal declares its cost; one event producer |
| [the-approving-side-keeps-the-bytes.md](the-approving-side-keeps-the-bytes.md) | a box's request is input, never state: skein acts on the copy it showed, and writes the answer where no box can |
| [the-volume-is-the-only-thing-that-persists.md](the-volume-is-the-only-thing-that-persists.md) | one versioned volume, declared files under a lock, and a repo is a remote |
| [the-warden-is-a-separate-host-service.md](the-warden-is-a-separate-host-service.md) | superseded in part by warden-audits-and-observes.md, which took its acts away: the warden is a separate host program with its own approval and a narrow listening address |
| [the-cockpit-port-is-never-free.md](the-cockpit-port-is-never-free.md) | the cockpit keeps a TCP port, guarded by its token, a doorway that holds the socket from fleet create, and a doorstep |
| [skein-and-its-boxes-share-one-uid.md](skein-and-its-boxes-share-one-uid.md) | the uid split was designed and declined; a box's anchor is never read from a file it can write |
| [a-box-is-covered-not-enumerated.md](a-box-is-covered-not-enumerated.md) | a box's launcher covers whole directories and binds back what the box is entitled to; no shared writable path holds what another box runs |
| [a-credential-never-wins-on-its-own-word.md](a-credential-never-wins-on-its-own-word.md) | the agent login flows down; git and gh reach GitHub directly with the box's own token; the agent login cannot be scoped |
| [surfaces-are-designed-from-five-jobs.md](surfaces-are-designed-from-five-jobs.md) | the cockpit and CLI are designed from what a person does; the board is a queue; page functions are leaf modules |
| [no-cp-wrapper-in-boxes.md](no-cp-wrapper-in-boxes.md) | boxes run the system `cp`, with no wrapper that pre-reads virtiofs sources; skein's own copies of just-written files read the bytes |

Two more pieces of settled knowledge already live in the design documents, and are not repeated here:

- what skein is built from, the five nouns: `docs/architecture.md`, from its opening paragraph
  through §2;
- how a box's turn state is read: `docs/architecture.md` §2.3 and §11.

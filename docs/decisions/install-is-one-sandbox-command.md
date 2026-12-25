# The install is one file handed to `sbx`

**Decision.** Installing skein is: download one file, hand it to `sbx`, done. No clone on the host,
no Rust on the host, and no skein binary or service on the host. The sandbox builds skein from
source on its first start and keeps its own clone and toolchain, because upgrading is its job. The
warden is optional, not removed: it audits and observes, and keeps a tunnel open; see
[warden-audits-and-observes.md](warden-audits-and-observes.md).

**Reversed in part, 2026-12-21.** For the fleet skein boots itself under libkrun, there is a skein
program on the host, `skein-fleet`, installed by one readable curl line:
[the-host-runs-skein-fleet.md](the-host-runs-skein-fleet.md). The rest of this record holds for the
sbx install, which stays as one of the ways to run a fleet:
[a-fleet-runs-in-one-of-three-ways.md](a-fleet-runs-in-one-of-three-ways.md).

**Date.** 2026-08-25.

**Decided by.** The project owner.

**Why.** "Move skein into the sandbox" was twice read as the smaller question — moving the server
process inside, which was already done — and a whole host-side migration path was built against
that reading and reverted (`CONTRIBUTING.md`, "Before you change anything", rule 1). The owner's
meaning was the whole install. A first build that takes minutes is an accepted cost: what runs is
what was published. Running a warden means trusting skein with an executable on your host, and not
everyone will, so both routes to a privileged act are first-class.

**Rules out.**

- Any host-side build, service or migration step in the install or the repair path.
- A configuration switch between "warden" and "no warden".
- A prompt that omits what happens if the person declines. When skein needs the person to run
  something, it says the command, why, and what declining costs.

**Enforced at.**

- `README.md` — the install as it is published: one file handed to `sbx`, the sandbox
  builds with a toolchain of its own, and `bootstrap.sh` is the whole install.
- `README.md` — re-running the same lines is also the repair, because there is no skein on
  the host to repair with.
- `src/warden_client.rs` — the three-part prompt.

- `tools/install-check.py` — the first command is still written by hand in the README, because
  nothing can prompt for it before skein exists, so the gate holds it to the tree instead: the file
  it fetches and from where, the variables it passes the bootstrap, and every `sbx` flag, each one
  either passed by skein's own code or pinned from sbx's usage in `docs/sbx-flags.toml` (SKEIN-453).
  What it cannot see is sbx itself changing a flag skein never passes: those are a pinned list.

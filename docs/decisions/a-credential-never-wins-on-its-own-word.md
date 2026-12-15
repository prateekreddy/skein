# A credential never wins on its own word

**Decision.** No credential is chosen on freshness it asserts about itself. The fleet's agent login
flows down into boxes, and a box's login reaches the fleet only to heal a fleet login that is
missing or no longer works. A box's GitHub tokens are scoped to its repo and short-lived, and git
and gh in a box reach GitHub directly, past the sandbox's credential-injecting proxy, so GitHub
judges the box's own token. The agent's own login cannot be scoped, and that is stated rather than
covered by a claim that does not hold.

**Date.** August to December 2026. The login direction followed the poisoning finding in August
2026. The direct route to GitHub is SKEIN-548 (September 2026). The fleet-wide git scope was removed
on 2026-12-10 (SKEIN-1643).

**Decided by.** The project owner, and the security review of the in-fleet rewrite's design.

**Why.** The login used to flow both ways, the winner chosen by the `expiresAt` inside the file, so
a box that wrote itself a far-future credential had it copied to every box started afterwards.
Inside a box, a GitHub request with no credential, or a bad one, came back authenticated as the
account, because the sandbox's proxy terminates TLS and supplies its own.

**Rules out.**

- Comparing two logins by a field either file asserts.
- Routing a box's git or gh through the sandbox proxy for GitHub hosts.

**Enforced at.** `fleet::heal_logins` and `src/fleet/login.rs`;
[`login-is-judged-by-its-last-refresh.md`](login-is-judged-by-its-last-refresh.md); the `NO_PROXY`
list in `src/box-session.sh`; `docs/threat-model.md`, whose checks reproduce the proxy's reach.

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is §9.3, requirement 7 of §9.5, and §9.6,
as that document had them at `1de8092f`. Section numbers in it are that document's numbers at that
commit, which `git show 1de8092f:docs/architecture.md` reads in full. Where the text and today's
code disagree, the code, `docs/threat-model.md` and the current `docs/architecture.md` are right.

#### 9.3 Credential poisoning, not only theft

The agent login flows **both ways**: seeded down into each box, and flowed back up on refresh, with
the winner chosen by `expiresAt` **read out of the file itself** (`better_login`, `merge_login`).

So a rogue box writes a credentials file with a far-future expiry and an attacker-chosen token. It
wins the comparison, is copied up to the canonical copy, and **every box started afterwards seeds
from it.** Self-asserted freshness, no signature, fleet-wide propagation. Theft is the obvious risk;
poisoning is the sharper one.

> **A credential never wins on freshness it asserts about itself.**

7. **Credentials are compared on evidence skein controls, never on a field the file asserts** (§9.3).

#### 9.6 The agent credential cannot be scoped

GitHub tokens can be scoped per repo, short-lived and revoked, and every box's are: there was an
opt-out, `SKEIN_GIT_SCOPE=fleet`, restoring the account-wide token *and* re-exposing the forwarded
ssh-agent, and the owner removed it on 2026-12-10 (SKEIN-1643). A box of a repository with no
GitHub identity gets no GitHub credential at all. And the guard is the token, never the shim: *"The shim is the message, not
the boundary."*

**The credit read narrower than it was, and SKEIN-548 is how it was made real.** Measured from
inside a live box on 2026-09-06, 2026-09-07, 2026-09-11 and again 2026-09-15: the sandbox routes HTTP
through a credential-injecting proxy, so a request carrying no Authorization header — or a
deliberately invalid one — comes back authenticated as the account, while the same request sent
direct is refused. **`git` inherits it, and that is not an inference** — checked against the git wire
protocol itself rather than only the REST API: a request to
`/<owner>/<repo>/info/refs?service=git-upload-pack` for a **private** repository that is not this
box's own, carrying no credential at all, comes back `200` with a real ref advertisement, and the
identical request with the proxy bypassed comes back `401`. Left on the proxy, a box with `GH_TOKEN`
unset and its
credential helper answering nothing still reads a private repository it was never granted.

**So the launcher takes every box off the proxy for GitHub (SKEIN-548, closed for the git/gh
path).** `src/box-session.sh` puts the GitHub hosts the proxy MITMs — `api.github.com`, `github.com`,
`raw.githubusercontent.com`, `gist.github.com`, `copilot.github.com`, confirmed by issuer
(`O=Docker Sandboxes` through the proxy, a real CA direct; measured 2026-09-15) — into `NO_PROXY`,
which git (libcurl) and gh (Go) both honour. The request then never meets the proxy: git and gh
present the token this box actually holds, and GitHub enforces it server-side, so the `401` above is
what a box now gets for a private repo it was not granted. The server's own GitHub calls go the same
way — `src/github.rs::call` passes `--noproxy` for the GitHub hosts, so the review queue reads as the
person whose token was resolved rather than as the proxy's account. **What is
still not closed by this** is a process that deliberately re-routes through the proxy (re-exporting
`$HTTPS_PROXY`, clearing `$NO_PROXY`) or wires `$SSH_AUTH_SOCK` to the host agent gateway above — the
same "a variable anything can set again is not a containment" shape as the ssh-agent socket. Turning
that intent away is the substrate's job (deny-by-default egress, SKEIN-926), not the shim's.

**Which transport git picks decides whether it is injected, and that is a trap for anyone checking
this.** The injection rides on HTTP(S) through the proxy. SSH is a different story than an earlier
draft of this section told, and the correction is SKEIN-929: **SSH is not "refused outright."**
`github.com:22` is reachable DIRECT from inside a box — measured 2026-09-15, the TCP connect
succeeds and GitHub sends its `SSH-2.0-…` banner — and SSH does not traverse the proxy, so nothing
injects a credential over it. What actually makes an `insteadOf`-rewritten `git@github.com:`
`ls-remote` fail is narrower: the launcher binds a regular file over the box's `$SSH_AUTH_SOCK`
(the `no-ssh-agent` cover), so the box's own agent socket answers nothing. That cover is **not the
whole of SSH**, which is the part the old wording hid: a box's environment also carries
`SSH_AUTH_SOCK_GATEWAY=gateway.docker.internal:3129` (TCP 3129 is open, measured 2026-09-15), a
route to the HOST's ssh-agent that the file cover does not touch. Any key loaded in the host agent
is therefore usable by **every** box, for **every** repository that key can reach, if a box wires
`$SSH_AUTH_SOCK` to that gateway. skein does not block it (owner decision, SKEIN-929: leave the
gateway reachable and document it, rather than add a mechanism beside the substrate) — so it is
named here as a real, un-scoped reach, not a closed door. Check the HTTPS endpoint explicitly, check
which transport git actually chose, and do not read a dead local agent socket as "SSH is contained."

**How it is in a position to do that**, stated because it is the part that can be checked rather
than inferred from a status code: the proxy **terminates TLS**. Inside a box the certificate for
GitHub's API is issued by the sandbox's own proxy CA and not by GitHub's issuer, which is what lets
it read and replace an `Authorization` header in flight —
`curl -v https://api.github.com/rate_limit 2>&1 | grep issuer` prints the sandbox CA through the
proxy and GitHub's real issuer under `--noproxy '*'`. So this is not a gateway that adds a header to
requests that lack one; it is a man in the middle that has the final say on the credential
regardless of what the box sent.

**The size of the reach, counted rather than sampled** (2026-09-11, no credential sent): 227 private
repositories, 462 in total, and of the private ones 223 answer `permissions.push` true and 211
answer `permissions.admin` true. `docs/parity.md` carries the reproduction.

That reach is exactly what the direct routing above closes for the tools a box uses. It counts, so
it is worth stating precisely: **going direct is only a boundary because direct egress reaches
GitHub's own front end and is refused there** — verified 2026-09-11 and 2026-09-15: with `--noproxy
'*'` the request reaches GitHub (a certificate issued by GitHub's real CA) and comes back with
GitHub's own `401`, rather than being blocked on the way out. So `NO_PROXY` does not merely hide the
proxy address (which, the old wording rightly said, a box could re-export); it moves git and gh onto
a path where GitHub itself is the authority on the credential. What that does **not** do is contain a
process that chooses to route back through the proxy or out to the ssh-agent gateway — the same "a
variable anything can set again is not a containment" caveat — which is why the isolation-grade
boundary is still the substrate's (a deny-by-default egress policy, SKEIN-926), not the shim's.

**What is closed and what is still open**, because they are different halves. Closed (SKEIN-548):
git scoping now bounds what a box's normal tools **reach**, because they present the box's own token
directly and GitHub enforces it — the retraction that this tree once carried is itself retracted, and
`docs/parity.md` reproduces both the proxy hole and the direct boundary. Still open: whether the
injection can be turned off for a sandbox at the substrate, which would make the boundary hold even
for a process that means to escape it.

That second half **cannot be settled from inside a box, and this document should not guess at it.**
What a box can establish is only the shape of the thing: `sbx` is not on a box's `PATH`; no sandbox
configuration is mounted in (nothing in `/proc/self/mountinfo` carries it, and
`/var/log/sbx-kit-startup.log` records only which startup units ran); and the whole of the evidence
a box has is `SBX_CRED_GITHUB_MODE=apikey` in its environment, which names *a* mode without
establishing that another exists. Nothing here says whether the substrate offers a switch, so
nothing here should be read as saying it does — or that it does not.

One more piece of it is visible from a box, and it explains why the interception is silent rather
than merely possible: **the proxy's CA is installed in the box's own trust store**, at
`/usr/local/share/ca-certificates/proxy-ca.crt` (and handed to a box a second time through the
environment the substrate sets). That is what makes an ordinary `curl` or `git` accept the
substituted certificate without a warning, and it is why "a box could notice" is not a defence.
Neither of those is skein's to place or remove — both arrive with the sandbox.

Settling it is a host-side task: on the machine that owns the sandbox, read the sandbox tool's own
help and its per-sandbox credential configuration to find out whether GitHub injection is
configurable at all, and if it is, turn it off and **re-run the reproduction in `docs/parity.md`
from inside a box** — an invalid token that still answers `200` means nothing changed. Until that
is done the honest state of this section is: the exposure is measured, the claim is withdrawn, and
the remedy is unestablished — which is not the same as impossible.

The agent's own OAuth login is different. It must be **inside the box** for the agent to run, and no
provider offers a scoping primitive for it. So it is carved out rather than covered by a claim that
does not hold: **the agent login is fleet-shared and unscopable.**

Two defences exist and neither is built: a proxy that injects it outside the box's reach, and
**per-box logins** — which the launcher already falls back to when `python3` is absent, so the path
is not hypothetical.

One thing that *was* built, because it was worse than unscopable — it was **forgeable**. The login
used to flow both ways, with the winner chosen by the `expiresAt` inside the file, so a box that
wrote itself a credential dated far in the future had it copied up into the fleet's canonical copy
and seeded into every box started afterwards. The comparison could not be repaired by comparing
something else: a box legitimately holds the refresh token, so anything it can produce honestly it
can produce dishonestly, and no field in a file a box writes is evidence about that file. The
direction carries the rule now — the fleet's login flows **down** only, and a box's reaches the
fleet only when the fleet has none, where there is nothing to displace.

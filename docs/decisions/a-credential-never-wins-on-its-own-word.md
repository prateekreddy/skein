# A credential never wins on its own word

**Decision.** No credential is chosen on freshness it asserts about itself. The fleet's agent login
flows down into boxes, and a box's login reaches the fleet only to heal a fleet login that is
missing or no longer works, or when it is the only box and is deleted with a login newer than the fleet's, which
the delete would otherwise lose
([login-is-judged-by-its-last-refresh.md](login-is-judged-by-its-last-refresh.md)). A box's GitHub tokens are scoped to its repo and short-lived, and git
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

- Comparing two logins by a field either file asserts, to replace a fleet login that has not expired,
  except when the only box is deleted.
- Routing a box's git or gh through the sandbox proxy for GitHub hosts.

**Enforced at.** `fleet::heal_logins` and `src/fleet/login.rs`;
[`login-is-judged-by-its-last-refresh.md`](login-is-judged-by-its-last-refresh.md); the `NO_PROXY`
list in `src/fleet/boxgithub.rs`; `docs/threat-model.md`, whose checks reproduce the proxy's reach.

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

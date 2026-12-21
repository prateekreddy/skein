# A box reaches GitHub through one interface

**Decision.** Once the fleet runs the GitHub broker, a box's processes reach GitHub one way: over
HTTPS, through the broker, holding a placeholder. No real GitHub token is anywhere in a box: not in
a file, not in an environment variable, not behind an agent socket. The broker, outside every box,
swaps the placeholder for the box's own token on GitHub's hosts only. The old routes are absent
while it is on. They are not kept beside it.

**Date.** 2026-12-21.

**Decided by.** The project owner: GitHub tokens never enter a box (SKEIN-2002), and, of the routes
listed then, "instead of having six ways, can't you collapse them into 1 interface for getting the
token?"

**Why.** Before the broker, a real token reached a box six ways:

1. the token files `gitgate::refresh_tokens` places;
2. the sandbox's `github` secret as `GH_TOKEN`;
3. the review crossing's owner token;
4. the sandbox proxy injecting the account;
5. a box that can read the fleet's own credential files;
6. the host's ssh-agent through the sandbox's gateway.

Each had a guard of its own, and a guard that was forgotten for one route left that route open.
One interface has one place to guard (`src/ghbroker/`), one log of where each box went (the egress
log), and one answer to "what can this box do on GitHub": what its placeholders stand for.

**Where each route stands with the broker on:**

1. **The token files** hold placeholders only (`gitgate::refresh_tokens`, `ghbroker::book::place`).
2. **The sandbox's `GH_TOKEN`** is not handed to a brokered box's start or to a crossing into it
   (`place::BROKERED_REMOVES`). No process in the box starts with it.
3. **The review crossing** went with the review engine
   ([`review-engine-removed.md`](review-engine-removed.md)). Nothing in skein sets a `GH_TOKEN`
   for a box.
4. **The sandbox proxy's injection** is not skein's. It leaves with `sbx` in v0.3. Nothing is built
   for it.
5. **The fleet's credential files** are a missing wall, not a token route: the workshop box sees
   skein's whole home, as it is meant to. That is outside this record.
6. **The ssh-agent gateway**: every box's git config rewrites a GitHub ssh address onto HTTPS, so
   it goes through the broker ([`https-only.md`](https-only.md)). A brokered box is not told the
   gateway's address. The gateway itself still answers on the sandbox's network. It is `sbx`'s,
   and leaves with it.

**Rules out.**

- Putting a real GitHub token in a brokered box by any new way: a file, a variable, a socket, a
  mount.
- Falling back to real tokens when the broker does not answer. A broker that is down fails a box's
  GitHub requests, and the `github reach` health line says so.
- Keeping an old route working beside the broker "for now".

**Enforced at.**

- `the_rendered_start_hands_the_launcher_only_the_specs_environment` (`src/fleet/spec.rs`): the
  launcher of a brokered box is started without `GH_TOKEN` and without the gateway's address. It
  is the one process in a box that starts with the caller's environment.
- the fleet test `a_box_started_with_the_broker_reaches_github_holding_only_a_placeholder`
  (`tests/fleet_launch/ghbroker.rs`): a real box, started with a made-up gateway address, is not
  told it. Its git rewrites GitHub ssh addresses onto HTTPS. Its token files hold placeholders, and
  `gh api` succeeds through the broker.
- `a_box_is_placed_a_placeholder_while_a_broker_is_started_and_the_token_without_one`
  (`src/gitgate/mint.rs`).
- `a_crossing_with_the_broker_started_carries_no_github_secret` (`src/place/crossing.rs`).
- `tests/gh_broker.rs`: git, gh, curl and node under bwrap, against a made-up GitHub.

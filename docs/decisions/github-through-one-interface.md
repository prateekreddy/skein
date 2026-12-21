# A box reaches GitHub through one interface

**Decision.** For a box whose "GitHub through the broker" setting is on, the box's processes reach
GitHub one way: over HTTPS, through the broker, holding a placeholder. No real GitHub token is
anywhere in that box: not in a file, not in an environment variable, not behind an agent socket.
The broker, outside every box, swaps the placeholder for the box's own token on GitHub's hosts
only. The old routes are absent for that box. They are not kept beside it.

The setting is each box's own (`ghbroker::on_for`, kept in what skein decided about the box), off
unless set, and applies from the box's next start, so the broker can be tried on one box before
the fleet. skein-server always runs the broker; it is idle while no box uses it.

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

**Where each route stands for a box with the broker on:**

1. **The token files** hold placeholders only (`gitgate::refresh_tokens`, `ghbroker::book::place`).
2. **The sandbox's `GH_TOKEN`** is not handed to a brokered box's start or to a crossing into it
   (`place::BROKERED_REMOVES`). No process in the box starts with it.
3. **The review crossing** went with the review engine
   ([`review-engine-removed.md`](review-engine-removed.md)). Nothing in skein sets a `GH_TOKEN`
   for a box.
4. **The sandbox proxy's injection** is not skein's. It leaves with `sbx` in v0.3. Nothing is built
   for it.
5. **The fleet's credential files: closed** (owner, 2026-12-21). No box reads anything under
   `private/`, the workshop box included: the home's `private/` and the fleet's `.skein/private/`
   are covered for every box (`fleet::walls::private_covers`). The two credential files an older
   skein left at the top of the home, `github-pats.json` and `git-credential-pats`, are moved
   under `private/` at server start (`secret::move_stray_credentials`); nothing reads them
   there or anywhere else.
6. **The ssh-agent gateway**: every box's git config rewrites a GitHub ssh address onto HTTPS, so
   it goes through the broker ([`https-only.md`](https-only.md)). A brokered box is not told the
   gateway's address. The gateway itself still answers on the sandbox's network. It is `sbx`'s,
   and leaves with it.

**Rules out.**

- Putting a real GitHub token in a brokered box by any new way: a file, a variable, a socket, a
  mount.
- Falling back to real tokens when the broker does not answer. A broker that is down fails a
  box's GitHub requests, and the `github reach` health line says so.
- A box reading anything under `private/`, the workshop box included.
- Keeping an old route working beside the broker "for now".

**Enforced at.**

- `the_rendered_start_hands_the_launcher_only_the_specs_environment` (`src/fleet/spec.rs`): the
  launcher of a brokered box is started without `GH_TOKEN` and without the gateway's address. It
  is the one process in a box that starts with the caller's environment.
- the fleet test `a_box_started_with_the_broker_reaches_github_holding_only_a_placeholder`
  (`tests/fleet_launch/ghbroker.rs`): a real box, started with a made-up gateway address, is not
  told it. Its git rewrites GitHub ssh addresses onto HTTPS. Its token files hold placeholders, and
  `gh api` succeeds through the broker.
- `a_box_with_the_broker_switch_on_is_placed_a_placeholder_and_one_beside_it_the_token`
  (`src/gitgate/mint.rs`) and `only_the_box_whose_switch_is_on_starts_through_the_broker`
  (`src/fleet/spec.rs`): the switch is per box, and fails closed.
- bwrap test `no_box_reads_under_private_and_the_workshop_box_keeps_the_rest`
  (`tests/isolation_bwrap/private.rs`), and `a_stray_credential_is_moved_under_private_once_and_never_over_another`
  (`src/state/home.rs`): route 5.
- `a_crossing_with_the_broker_started_carries_no_github_secret` (`src/place/crossing.rs`).
- `tests/gh_broker.rs`: git, gh, curl and node under bwrap, against a made-up GitHub.

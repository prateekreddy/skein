# skein speaks only HTTPS to git hosts

**Decision.** Every git operation skein makes or sets up, fleet-side and in a box, reaches a git
host over HTTPS with the repository's token. A repository is registered by its https address; an
SSH address (`git@host:…`, `ssh://…`) is refused at every add, and the ones already registered
are moved to HTTPS once. skein holds no SSH key, pins no host key, and reads no ssh-agent.

**Date.** 2026-12-11.

**Decided by.** The project owner ("drop SSH entirely from skein"), on SKEIN-1671. No backwards
compatibility is kept beyond moving the boxes and repos that exist today.

**Why.**

- **A box pushes over HTTPS, and its own agent socket is covered, since SKEIN-1643.** Every box runs the launcher's GitHub block, which
  binds a regular file over the box's local ssh-agent socket and rewrites a GitHub SSH remote to
  HTTPS, so a box already pushed over HTTPS with its repository's token. (The sandbox's gateway to
  the host agent, `SSH_AUTH_SOCK_GATEWAY`, stays reachable from a box by owner decision, SKEIN-929;
  `docs/threat-model.md` has it, and this decision does not touch it.) The only part of skein that
  read the host's ssh-agent was its own mirror git, outside the boxes: a GitHub repository
  registered by its SSH address was mirrored with the host's key while the token stored for it
  played no part (the trace on SKEIN-1671).
- **One credential path.** With SSH gone, the credential that reaches a repository is the one its
  identity holds ([`one-identity.md`](one-identity.md)), for the mirror and for every box, and what
  `skein doctor`, Settings and a refusal say about it is the same everywhere. An SSH path beside it
  meant a second credential, a second refusal (an ssh key, known_hosts, `BatchMode`), host-key
  pinning in the sandbox and in every box, and advice to run `ssh-add` that a box could never act on
  (SKEIN-1708).

**What the move did.** At every server start, a GitHub SSH address in `repos.json` or on a
mirror's stored `origin` was rewritten to `https://github.com/<owner>/<name>.git`, and one on
another host was left and named by the `repairs` health check, with adding it again by its https
address as the way out. The move went once no repo on the fleet had an SSH address in its record
or on its mirror (SKEIN-1513); `remote_warning` still says what is true of one, should a record
ever hold one. Box checkouts were never re-pointed: their `origin` stays as it was cloned, and the box gitconfig's
  `insteadOf` pair, which fleet-side git now sets as well, carries a GitHub SSH origin over HTTPS.

**Rules out.**

- Accepting an SSH address in any add path, or wording its refusal anywhere but
  `registrable_source` (`src/repos/source.rs`).
- Setting `GIT_SSH_COMMAND`, `core.sshCommand` or ssh options for git that skein runs or ships
  (`bootstrap.sh`, `src/store/sync-install.sh` and fleet-side git refuse the ssh transport instead,
  with `GIT_ALLOW_PROTOCOL=https:http:file`).
- Pinning host keys, forwarding or reading an ssh-agent for skein's own git, or telling the owner to
  load a key.

What this does not change: the launcher still covers the sandbox's forwarded ssh-agent socket in
every box, and the agent's gateway on TCP 3129 is still reachable from a box (SKEIN-929). Both are
about what `sbx` forwards into the sandbox, not something skein uses.

**Enforced at.**

- `repos::source::tests::an_ssh_address_is_refused_with_the_https_one_to_use`, and the add paths'
  own assertions in `repos::add` and `repos::local` tests;
- `repos::source::tests::a_repos_json_holding_ssh_addresses_is_moved_to_https_once`;
- `repos::fleetgit::tests::fleet_side_git_never_speaks_ssh`;
- `health::repair::tests::a_repo_left_on_ssh_is_said_until_it_is_added_again` and
  `repos::add::tests::a_repo_left_on_ssh_is_moved_by_adding_it_again_by_https`;
- the cockpit has no SSH key field and no route for one. A request for a route the server does
  not have fails "everything the page asks for is its own server's, and the server has it" in
  `tests/ui/next.mjs`; no test reads the page for the words "SSH key" (SKEIN-1529).

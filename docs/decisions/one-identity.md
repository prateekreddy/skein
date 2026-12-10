# What skein does on GitHub it does as you

**Decision.** There is no distinction between the person and skein. A review, a verdict, a merge, a
label or a deleted branch that skein performs is performed on the person's own GitHub credential
and appears under their name. skein does not act as a second actor "on behalf of" anyone. If a
separate identity is ever wanted, for a team install, it goes behind a setting that is off by
default.

**Amended 2026-12-09: several identities, every one of them the person's** (decision D of the
product review, SKEIN-1599). The person may have more than one GitHub account — a personal one and
a work one, entirely separate, used in different repositories with different access — and skein
keeps each as an identity (`src/gitgate/identities.rs`): a name, a commit name and email, and its
credentials, each ticked for the repositories skein may use it for. This is not the second actor
ruled out above: every identity is an account of the person's own, assigned by them. What it adds:

- skein acts, for a repository, as the identity the person assigned to it (the repository's
  `identity`, `src/repos/record.rs`), and never as an identity the person did not assign;
- a call about a repository of identity A never carries a credential of identity B;
- a credential is handed out only for the repositories ticked on it, and a token is entered once
  and reused for every repository ticked on it, never pasted again per repository.

The record exists, and existing credentials were moved into it once, keeping every secret file
where it was (`migrate_identities`).

There is no such setting today. The one that existed chose the identity of the AI review engine,
and it left with that engine ([`review-engine-removed.md`](review-engine-removed.md)).

**Which credential a box is given, inside an identity.** Decided 2026-12-09 by the owner (the
product review's build plan decisions), SKEIN-1600. A box's write token for repository X is
chosen by X's identity, and only from that identity's credentials (`mint_token_from`,
`src/gitgate/mint.rs`):

1. If the identity owns the GitHub App (its credential `app`), the App, which mints a token scoped
   to X when it is installed on X.
2. Else, and whenever the App cannot mint — not installed on X, a key that does not sign, GitHub
   not answering — the identity's first token ticked for X. Falling back is not silent: the server
   log says once per repository and reason that X's boxes are using the named token because the App
   could not, and "Test credentials" (`probe_credentials`) reports the token with the App's
   reason beside it.
3. Else nothing, and the refusal names the identity and the missing tick. Another identity's App or
   token is never tried, and a repository whose recorded identity no longer exists is given nothing.

An identity with only a token uses the token, and one with only the App uses the App. This
reverses, inside an identity, the order of 2026-09-27 below, in which a stored token outranked the
App because storing one was a deliberate "reach this repo this way", often by someone who did not
want the App. With identities that choice is made by which credentials an identity holds: an
identity that has both was given both on purpose, and the App's token is the narrower and
shorter-lived of the two. A box of a repository in no identity (registered before identities and
never assigned, or not registered at all) is given nothing since 2026-12-10 (below); the old order,
a token ticked for it and then the App, is left only for skein's own question about such a
repository on the host, "Test credentials".

**Which identity a repository added with none belongs to.** Decided 2026-12-09 by the owner
(decision D: "a repo's identity is picked automatically from which identity can reach it; asked
only when two can"), SKEIN-1638. A repository added with a token belongs to that token's identity.
One added with none is given the identity that can reach it (`choose_identity`,
`src/gitgate/identities.rs`): an identity reaches it when one of its tokens is ticked for it or was
measured to push there, when the GitHub App it holds is installed on it, or when GitHub's push
endpoint lets one of its tokens in. Push, not read: every identity can read a public repository.

- Exactly one identity reaches it, and every other was asked and does not: it is that identity's.
- More than one does: it is given none, and the owner is asked. The question is a row in the Inbox,
  carried by the GitHub scope check (`identity_questions`), and is answered by choosing a token for
  the repository on its card, which records that token's identity and clears the question.
- None does, or GitHub could not be asked about one that might: it is given none, and the
  repository's record says why (`Repo::identity_note`).

**Write access to another repository stays within the box's identity.** Decided 2026-12-09 by the
owner (decision D: "write access to another repo (C3) stays within one identity"; "a box acts as one
identity only"), SKEIN-1638. A box acts as the identity of its own repository, and a grant to
another repository (`decide`, `src/gitgate/decide.rs`) is refused when that identity cannot reach
it (`grant_identity`, `token_blocker`, `src/gitgate/mint.rs`), with a sentence naming the box's
identity and the other:

- the target belongs to another identity: refused, whatever credentials exist for it;
- the target belongs to no identity: only the box's identity's App, or its token ticked for the
  target, may serve it, and a token another identity has ticked for it is never placed in the box;
- the box's own repository belongs to an identity skein no longer has: refused.

The refresher mints a granted repository's token by the same rule, so a grant recorded before it,
or one whose repositories have changed identity since, is not served by another identity's token.
A box whose own repository is in no identity is given no grant at all (below).

**A box reads, runs `gh` and commits as its repository's identity.** Decided 2026-12-09 by the
owner (decision D: "a box acts as one identity only"), SKEIN-1601. What a box holds beyond its write
tokens is chosen by its own repository's identity (`box_reads`, `src/gitgate/identities.rs`): the
GitHub App's read tokens only when that identity holds the App, the read-only token only when it
holds that, and neither when its identity is one skein no longer has; a read file its identity no
longer holds is taken away at the next refresh (`refresh_tokens`, `src/gitgate/mint.rs`). An
identity's write tokens are not placed as read tokens, because a token is handed to a box only for
its own repository or a grant, and only where it is ticked. `gh` in a box takes its token from the
same lookup git does, for the repository the call is about (the `gh` shim in `src/box-session.sh`
asks `git-credential-skein`), so the two never disagree. A box commits as its identity's commit
name and email unless the box was given a committer of its own (`identity_committer`,
`fleet::box_identity`). A box whose repository is in no identity commits as the fleet's committer
and holds no read credential (below).

**A box of a repository with no identity gets no GitHub access at all, and no box is unscoped.**
Decided 2026-12-10 by the owner ("Remove it now"), SKEIN-1643. Until then a box could be started
at the fleet scope — the fleet-wide switch `scope_git_to_repo` off, or `fleet` chosen for that box,
or no way to issue a write token at all — and the launcher then skipped its GitHub block: the box
kept the sandbox's account-wide `GH_TOKEN`, reached GitHub through the proxy, and could connect to
the forwarded ssh-agent, which signs for whatever the host's key reaches. And a box whose
repository was in no identity was given every read credential and the old token order. Both went:

- every box runs the launcher's GitHub block (`src/box-session.sh`): `GH_TOKEN` dropped, GitHub
  reached direct, a file over the forwarded ssh-agent's socket. There is no setting that skips it,
  and skein no longer tells the launcher a scope;
- a box whose own repository has no identity — or no GitHub repository at all — is given no write
  token, no grant and no read credential (`grant_identity`, `box_reads`). It has no GitHub access
  until the owner chooses an identity for the repository;
- the Inbox asks the owner about every GitHub repository with no identity
  (`identity_questions`, the GitHub scope check), not only one that several identities reach;
- a box still running as it was started at the fleet scope keeps that until it restarts, and says
  so: its row carries "restart" (`why_cover_is_stale`'s `scope`) and the refresher places it no
  token meanwhile.

The "Boxes push as this account" setting (`seed_gh_secret`) went with it: it described the
credential an unscoped box held, and no box holds it now.

**Which of your credentials, per repository, on the host.** Decided 2026-09-27 (SKEIN-953). A
GitHub call skein makes on the host about repository X — never the App, whose installation token is
not a person — uses, in order: the token you stored for X (since SKEIN-1600, a token of X's own
identity when X has one), then `$GH_TOKEN`/`$GITHUB_TOKEN`, then the
read token (for reads only, never to post, merge, label or delete), then the host's `gh` login, then
nothing. That covers the review queue, verdicts, merges, thread resolution, the workflow tick, the
review session under `"me"`, the version check and fleet-side git. The one call that names no
repository, "who am I", keeps a repository-less order, in which any stored repository token may
answer. Stored credentials are read again on every call, so a token replaced in Settings is used
from the next call; only the `gh` login is asked once per process.

**Date.** 2026-09-05, while the credentials design was being written. Amended 2026-09-27 with the
per-repository order and the record of the identity setting that has since gone, 2026-12-09 with
several identities of the person's own, 2026-12-10 with the App before the token inside an
identity, 2026-12-10 again with the identity chosen for a repository added with none and write
grants kept within the box's identity, 2026-12-10 a third time with a box's reads, `gh` and
committer taken from its identity, and 2026-12-10 a fourth time with the fleet scope removed and
no GitHub access for a box of a repository with no identity.

**Decided by.** The project owner, who rejected a proposal that review sessions post under a GitHub
App identity with "on behalf of" text, who later settled the per-repository order above, and who
asked for several identities on 2026-12-09 and, the same day, for the App before the token inside
an identity, and who chose on 2026-12-10 to remove the fleet scope at once rather than wait for
every repository to have an identity.

**Why.** skein is the person's hand: a review it posts is their review. An approval that is not the
person's is also worth nothing on a protected branch, so the review path stays on the person's side
of that line, on every call about a pull request (`src/prq/mod.rs:13-16`). What needed fixing in
that design was where a credential is put and how long it lives, not whose it is.

The per-repository order exists because the host used to pick "the first stored token in the file"
for every repository. A fine-grained PAT outside its scope answers 401, so the version check, the
queue, verdicts and merges for every other repository failed while a token that covered them sat
one line further down (SKEIN-953). A token you stored for a repository is a deliberate "reach this
repo this way", which is why it outranks `$GH_TOKEN`.

**Rules out.**

- Designing an automated act as a second actor, or a second, quieter credential for automation
  (`src/prq/credentials.rs:54-56`).
- Answering a credential problem by changing identity instead of placement and lifetime.
- Handing a GitHub call about one repository a token not ticked for it.
- Acting for a repository as an identity the person did not assign to it, or carrying one
  identity's credential on a call about another identity's repository.
- Choosing between two identities that both reach a repository, rather than asking.
- Giving a box write access to a repository its own identity cannot reach.
- Giving a box a read credential of an identity other than its repository's.
- Giving a box of a repository with no identity any GitHub credential, its own or the fleet's.
- Starting a box that skips the launcher's GitHub block, by any setting.
- Using the read token for anything that writes.

This is about acts on pull requests, which run on the host. A box is narrowed differently: by
repository, inside the repository's identity. On the App path a box's git access is an installation token scoped to
its own repository; on the token path it is the token ticked for that repository, which is yours.
A token ticked for several repositories reaches all of them from every box that holds it, and one
GitHub lets reach further reaches further; that is said on its card and was accepted by the owner
(decision D, 2026-12-09: "a token wider than its ticked repos is acceptable"), and what skein
holds is that it is handed out only for its ticks (`src/gitgate/mod.rs`). Before 2026-12-09 a
token covered one repository unless it was shared on purpose (2026-09-29, SKEIN-1231; from a card
since 2026-10-15, SKEIN-1241).

**Enforced at.**

- `src/gitgate/mint.rs:404` — `mint_token_from`, which chooses a box's write token by the
  repository's identity, the App first when the identity owns it; `src/gitgate/credentials.rs:234`
  — `credential_for`, which answers only with a token of the repository's own identity;
  `src/gitgate/mint.rs:123` — `token_blocker`, which refuses a grant the same choice could not
  serve; and `src/gitgate/mint.rs:219` — `grant_identity`, which keeps a grant, and the token the
  refresher places for it, within the box's own identity.
- `src/gitgate/identities.rs:678` — `choose_identity`, which gives a repository added with no token
  the one identity that reaches it, and leaves it to the owner when several do.
- `src/gitgate/identities.rs:550` — `box_reads`, which gives a box only the read credentials its
  own repository's identity holds, and none when it has no identity; `refresh_tokens` places and
  prunes by it. `src/gitgate/mint.rs:219` — `grant_identity`, which refuses every token to a box
  whose own repository has no identity. `src/gitgate/identities.rs:753` — `identity_questions`,
  which puts every GitHub repository with no identity to the owner.
- `src/box-session.sh:3422` — the launcher's GitHub block, a group every box runs.
- `src/gitgate/credentials.rs:1699` — `credential_for_repo`, the one per-repository resolver. The
  read token is reached only for `Need::Read`.
- `src/prq/credentials.rs:57` — `token_for`, which every repository-scoped call asks. Its refusal
  names the repository and what to add, and says when the read token was passed over.
- `src/prq/credentials.rs:94` — `host_token`, for "who am I" only. Its refusal says a GitHub App
  cannot stand in, because an installation token is not a person.
- `src/prq/write.rs:3-4` — every act on a pull request runs on your own credential for that
  repository.
- Tests, each of which fails on the change it names:
  `prq::credentials::tests::each_repositorys_queue_and_merge_carry_that_repositorys_own_token`,
  `the_read_token_never_reaches_a_write_and_the_refusal_says_what_to_add`,
  `a_token_replaced_on_disk_is_used_by_the_next_call_without_a_restart`,
  `gh_token_ranks_below_a_repositorys_own_token`,
  `gitgate::mint::tests::inside_an_identity_the_app_goes_before_its_token_and_the_token_is_the_fallback`,
  `a_repo_is_served_only_by_its_own_identitys_credentials`,
  `a_repo_added_with_no_identity_is_given_the_one_that_reaches_it_and_two_are_asked`,
  `two_identities_reaching_a_repo_ask_the_owner_until_it_is_given_one`,
  `a_write_grant_is_refused_when_the_boxs_identity_cannot_reach_the_repo`,
  `a_box_reads_and_commits_only_as_its_own_identity`,
  `a_github_repo_with_no_identity_is_asked_about_and_a_local_one_is_not`,
  `gitgate::credentials::tests::a_box_whose_repository_has_no_identity_is_given_nothing`,
  `isolation_bwrap::sshagent::no_box_can_reach_the_forwarded_ssh_agent`,
  `git_write_request::every_box_routes_github_direct_whatever_scope_an_old_host_passes`,
  `fleet_launch::environment::gh_chooses_its_token_by_the_git_helpers_lookup_for_the_repo_it_is_about`,
  and
  `repos::add::tests::a_repo_added_without_a_token_is_given_the_identity_that_reaches_it_or_the_owner_is_asked`.

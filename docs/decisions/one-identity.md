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

The record exists, and the credentials kept before it were moved into it once, keeping every
secret file where it was. That move is gone (SKEIN-1513), with its reader of the older file: every
install has the record, and one that does not yet is given the read token and the App in one
identity by its first write.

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
- More than one does: it is given none, and the owner is asked. The question is a row in the Inbox
  (`identity_questions`), answered there, on the repository's page or on GitHub identities.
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
same lookup git does, for the repository the call is about (the `gh` shim, `src/gh-shim.sh`,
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

- every box is started through `src/fleet/boxgithub.rs`: `GH_TOKEN` dropped, GitHub
  reached direct, a file over the forwarded ssh-agent's socket. There is no setting that skips it,
  and skein no longer tells the launcher a scope;
- a box whose own repository has no identity — or no GitHub repository at all — is given no write
  token, no grant and no read credential (`grant_identity`, `box_reads`). It has no GitHub access
  until the owner chooses an identity for the repository;
- the Inbox asks the owner about every GitHub repository with no identity chosen
  (`identity_questions`), not only one that several identities reach;
- a box still running as it was started at the fleet scope keeps that until it restarts, and says
  so: its row carries "restart" (`why_cover_is_stale`'s `scope`) and the refresher places it no
  token meanwhile.

**A repository can be set to No identity, and one not chosen yet is a warning, not an error.**
Decided 2026-12-22 by the owner, SKEIN-2031. A repository on GitHub is in one of three states:

- *not chosen yet*: no identity acts for it and the owner has not said that none should. Its boxes
  start, run and commit, and get no GitHub token. That is a warning on the GitHub scope check
  (`git_scope_health`, `src/health/sandbox.rs`) and a question in the Inbox (`identity_rows`,
  `src/queue.rs`), each saying what does not work until then and offering both answers;
- *none, on purpose* (`Repo::no_identity`, `src/state/repos.rs`): the owner chose "No identity" on
  its page, on GitHub identities or on the Inbox question. There is no warning, no question, no
  token and nothing in the log. Its boxes commit as the fleet's committer, and an ask from one for
  write access is refused as it is read, with where to change it (`judge`,
  `src/gitgate/decide.rs`);
- *chosen*: as above. An identity that no longer exists is a fault, because something the owner
  set up stopped working.

A box of the first two is told which it is when `git` in it finds no token, and where that is changed,
rather than to have a token added or ticked (`no_identity_note`, `src/gitgate/mint.rs`). The log says
once that a repository is not chosen for, and again only after it had an identity
(`unchosen_said_once`). A box of a repository that lives only on this machine with no identity has
its ask for write access refused as it is read too (`no_identity_refusal`), since the owner could
only deny it. One already waiting is closed within thirty seconds, `refused` with the same reason
(`close_unanswerable`, `src/gitgate/decide.rs`). A request that was waiting when a GitHub repository
was set to No identity stays in the Inbox, where choosing an identity lets it be granted.

**Identities that cannot be read are a state of their own, never an empty list.** When
`identities.json` is there and skein cannot read it — it may not open it, or it is half-written or
not what skein writes — nobody knows whose a repository is, so nothing is decided from it:

- the GitHub scope check is a fault naming the file and what to do, and the GitHub identities page
  and a repo's page say the same (`identities_unread`, `src/gitgate/identities.rs`). No identity is
  called gone, and every change to one is refused before the file is touched;
- each repository keeps the identity recorded for it. A box is given no new token and keeps those it
  holds (`RepoIdentity::Unread`): a stored one while its own file is still stored, so forgetting a
  token takes it back in this state too, and one the App made until GitHub expires it, within the
  hour (`still_given`, `src/gitgate/mint.rs`). A box that starts keeps the committer it had;
- it ends by itself when the file reads again.

The standing grants for a pair of repositories are the other way round, because they give access: while
`git-pair-grants.json` cannot be read nobody is let in by one, each ask waits for the owner, and the
GitHub identities page says so where they are listed (`pair_grants_unread`, `src/gitgate/grants.rs`).

Only a choice the owner makes for the repository itself moves it between them (`set_repo_identity`).
Adding it again, with a token or without, a token stored or ticked for it, and moving it to another
machine each leave "No identity" as it is.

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
person's is also worth nothing on a protected branch, so the review path stayed on the person's side
of that line, on every call about a pull request, for as long as skein had a review queue (it went
in SKEIN-1735). What needed fixing in
that design was where a credential is put and how long it lives, not whose it is.

The per-repository order exists because the host used to pick "the first stored token in the file"
for every repository. A fine-grained PAT outside its scope answers 401, so the version check, the
queue, verdicts and merges for every other repository failed while a token that covered them sat
one line further down (SKEIN-953). A token you stored for a repository is a deliberate "reach this
repo this way", which is why it outranks `$GH_TOKEN`.

**Rules out.**

- Designing an automated act as a second actor, or a second, quieter credential for automation.
- Answering a credential problem by changing identity instead of placement and lifetime.
- Handing a GitHub call about one repository a token not ticked for it.
- Acting for a repository as an identity the person did not assign to it, or carrying one
  identity's credential on a call about another identity's repository.
- Choosing between two identities that both reach a repository, rather than asking.
- Giving a box write access to a repository its own identity cannot reach.
- Giving a box a read credential of an identity other than its repository's.
- Giving a box of a repository with no identity any GitHub credential, its own or the fleet's.
- Starting a box that skips what `src/fleet/boxgithub.rs` sets up, by any setting.
- Using the read token for anything that writes.

This is about the calls that run on the host. A box is narrowed differently: by
repository, inside the repository's identity. On the App path a box's git access is an installation token scoped to
its own repository; on the token path it is the token ticked for that repository, which is yours.
A token ticked for several repositories reaches all of them from every box that holds it, and one
GitHub lets reach further reaches further; that is said on its card and was accepted by the owner
(decision D, 2026-12-09: "a token wider than its ticked repos is acceptable"), and what skein
holds is that it is handed out only for its ticks (`src/gitgate/mod.rs`). Before 2026-12-09 a
token covered one repository unless it was shared on purpose (2026-09-29, SKEIN-1231; from a card
since 2026-10-15, SKEIN-1241).

**Amended 2026-12-27 (SKEIN-2153): one repository can be let read and not pushed to.** The owner
approved it as a choice for a single repository. It is one field on the grant and on the ask,
decided in `state::access`, and stays within the box's own identity as every grant does. What it may
be served with is judged by what GitHub answers for the credential: one that can push there, or that
GitHub says nothing about, never serves it. A grant for reading only is stored so that a skein from
before it sees no grant, and never one to push.

**Enforced at.**

- `src/gitgate/mint.rs` — `mint_token_from`, which chooses a box's write token by the
  repository's identity, the App first when the identity owns it; `src/gitgate/credentials.rs`
  — `credential_for`, which answers only with a token of the repository's own identity;
  `src/gitgate/mint.rs` — `token_blocker`, which refuses a grant the same choice could not
  serve; and `src/gitgate/mint.rs` — `grant_identity`, which keeps a grant, and the token the
  refresher places for it, within the box's own identity.
- `src/gitgate/identities.rs` — `choose_identity`, which gives a repository added with no token
  the one identity that reaches it, and leaves it to the owner when several do.
- `src/gitgate/identities.rs` — `box_reads`, which gives a box only the read credentials its
  own repository's identity holds, and none when it has no identity; `refresh_tokens` places and
  prunes by it. `src/gitgate/mint.rs` — `grant_identity`, which refuses every token to a box
  whose own repository has no identity. `src/gitgate/identities.rs` — `identity_questions`,
  which puts every GitHub repository with none chosen to the owner.
- `src/fleet/boxgithub.rs` — how a box reaches GitHub, set up at every box's start with nothing
  that skips it.
- `src/gitgate/credentials.rs` — `credential_for_repo`, the one per-repository resolver. The
  read token is reached only for `Need::Read`.
- `src/gitgate/host.rs` — `host_token_source`, the host's own login, the one credential that
  names no repository. A GitHub App is not in it, because an installation token is not a person.
- Tests, each of which fails on the change it names:
  `gitgate::host::tests::each_repository_is_reached_with_its_own_token`,
  `the_read_token_never_reaches_a_write`,
  `a_token_replaced_on_disk_is_used_by_the_next_call_without_a_restart`,
  `gh_token_ranks_below_a_repositorys_own_token`,
  `gitgate::mint::tests::inside_an_identity_the_app_goes_before_its_token_and_the_token_is_the_fallback`,
  `a_repo_is_served_only_by_its_own_identitys_credentials`,
  `a_repo_added_with_no_identity_is_given_the_one_that_reaches_it_and_two_are_asked`,
  `two_identities_reaching_a_repo_ask_the_owner_until_it_is_given_one`,
  `a_write_grant_is_refused_when_the_boxs_identity_cannot_reach_the_repo`,
  `a_box_reads_and_commits_only_as_its_own_identity`,
  `a_github_repo_with_no_identity_is_asked_about_and_a_local_one_is_not`,
  `gitgate::identities::tests::no_identity_on_purpose_is_quiet_and_only_the_owners_choice_ends_it`,
  `gitgate::credentials::tests::a_box_whose_repository_has_no_identity_is_given_nothing`,
  `fleet_launch::sshagent::no_box_can_reach_the_forwarded_ssh_agent`,
  `fleet_launch::boxshims::a_push_or_a_sudo_inside_a_started_box_files_or_refuses_through_its_own_shims`,
  `fleet_launch::environment::gh_chooses_its_token_by_the_git_helpers_lookup_for_the_repo_it_is_about`,
  and
  `repos::add::tests::a_repo_added_without_a_token_is_given_the_identity_that_reaches_it_or_the_owner_is_asked`.

**A repository renamed on GitHub stays the same one** (SKEIN-2161). skein files what it holds about a
repository under its GitHub name, and records GitHub's number for each name in use
(`src/gitgate/names.rs`). At each token pass, and when an App token is refused because the name has
moved, it asks GitHub what the repository with that number is called and moves everything filed
under the old name at once, adding nothing: a token is ticked for what it was. A name that is
another repository's now is given no credential until the owner adds it again or stores a token for
it. Rules out: following a GitHub redirect with a credential, and following a name rather than a
number.

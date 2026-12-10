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

The record exists now, and existing credentials were moved into it once, keeping every secret file
where it was (`migrate_identities`). Choosing a repository's credential *by* its identity, and the
App-before-token order inside an identity, are the next items (SKEIN-1600 and the plan's 2.3);
until they land, the per-repository order below is still the one every call uses, with "the token
you stored for X" meaning the first token ticked for X.

There is no such setting today. The one that existed chose the identity of the AI review engine,
and it left with that engine ([`review-engine-removed.md`](review-engine-removed.md)).

**Which of your credentials, per repository.** Decided 2026-09-27 (SKEIN-953). A GitHub call about
repository X uses, in order: the token you stored for X, then `$GH_TOKEN`/`$GITHUB_TOKEN`, then the
read token (for reads only, never to post, merge, label or delete), then the host's `gh` login, then
nothing. That covers the review queue, verdicts, merges, thread resolution, the workflow tick, the
review session under `"me"`, the version check and fleet-side git. The one call that names no
repository, "who am I", keeps a repository-less order, in which any stored repository token may
answer. Stored credentials are read again on every call, so a token replaced in Settings is used
from the next call; only the `gh` login is asked once per process.

**Date.** 2026-09-05, while the credentials design was being written. Amended 2026-09-27 with the
per-repository order and the record of the identity setting that has since gone, and 2026-12-09
with several identities of the person's own.

**Decided by.** The project owner, who rejected a proposal that review sessions post under a GitHub
App identity with "on behalf of" text, who later settled the per-repository order above, and who
asked for several identities on 2026-12-09.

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
- Using the read token for anything that writes.

This is about acts on pull requests, which run on the host. A box is narrowed differently: by
repository, not by identity. On the App path a box's git access is an installation token scoped to
its own repository; on the token path it is the token ticked for that repository, which is yours.
A token ticked for several repositories reaches all of them from every box that holds it, and one
GitHub lets reach further reaches further; that is said on its card and was accepted by the owner
(decision D, 2026-12-09: "a token wider than its ticked repos is acceptable"), and what skein
holds is that it is handed out only for its ticks (`src/gitgate/mod.rs`). Before 2026-12-09 a
token covered one repository unless it was shared on purpose (2026-09-29, SKEIN-1231; from a card
since 2026-10-15, SKEIN-1241).

**Enforced at.**

- `src/gitgate/credentials.rs:1381` — `credential_for_repo`, the one per-repository resolver. The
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
  and `gh_token_ranks_below_a_repositorys_own_token`.

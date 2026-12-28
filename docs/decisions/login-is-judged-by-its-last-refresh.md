# Which copy of a rotating login is the working one

**Decision.** When copies of one account's Claude Code credential disagree, the working copy is the
one with the latest access-token expiry, `expiresAt`, among those whose refresh token has not
expired. The refresh token's own expiry, `refreshTokenExpiresAt`, decides only whether a copy is a
candidate at all. The two places that elect a copy must agree.

**Date.** 2026-08-29, measured on a live fleet.

**Decided by.** Settled by measurement.

**Why.** Claude Code mints a new refresh token on every refresh and supersedes the previous one. So a
fleet that shares one credential across agents that each refresh on their own logs every other box
out on each refresh. Nothing in the file says a copy has lost: `refreshTokenExpiresAt` is anchored to
the original login and barely moves, so a superseded copy goes on claiming its full life to the day.
The live fleet held five copies with four distinct refresh tokens, and ranking by the claim elected a
copy two boxes were already logged out of.

`expiresAt` is the one usable signal. An access token can only be obtained by successfully using
the refresh token, so a fresh `expiresAt` reports a refresh that happened, where
`refreshTokenExpiresAt` is a claim about the future (`src/fleet/login.rs`). Evidence about
the past beats a promise, the same distinction as
[propagation-is-not-reporting.md](propagation-is-not-reporting.md).

**An `expiresAt` later than a real token's is no evidence.** An access token lives about 8 hours, so
a copy that expires more than 24 hours from now reports no refresh. It is no candidate, it is
replaced like a copy with no login, and the tick says so. The login is shared by every box of every
repo, since they share one account and one rotating token, except a visiting box, which takes no
part. Which boxes there are comes from skein's records, not from the directories under the fleet root.

**Which account a login is for is not known.** The credentials file does not name it. The box's
`~/.claude.json` does (`oauthAccount`), but skein moves the login without that file, so it can name
the account the box had before.

**A box being deleted gives its login up when it is the last of the newest.** The working copy can be
the one in the box that goes, and nothing is left to heal from once it has. So before a delete takes
anything away, the box's login is saved as the fleet's own if it refreshed later than the fleet's and
every other box's, by the same order. An older one never replaces a newer one, and nothing is saved
while another box holds one as good. One that cannot be saved refuses the delete once, in words, and
the delete asked for again goes on. This is the one exception to a box's login never replacing a
fleet's that has not expired ([a-credential-never-wins-on-its-own-word.md](a-credential-never-wins-on-its-own-word.md)),
agreed by the owner on 2026-12-28 (SKEIN-2182).

**How to check a fleet without moving a token.** Compare an 8-character prefix of the sha256 of
`claudeAiOauth.refreshToken` across the copies. More than one distinct prefix means boxes are
orphaned, whatever the banner says. Hash that one field, never the whole file: the file also holds
an `mcpOAuth` entry per MCP server, which legitimately differs from box to box, and a whole-file
hash reads a healthy fleet as orphaned.

**Rules out.**

- Ranking candidates by `refreshTokenExpiresAt`.
- Changing one election without the other.
- Limiting a refresh to the boxes of one repo.

**Enforced at.**

- `src/fleet/login.rs` — the heal's judgement of each copy, with the two fields' jobs; the
  election made from those judgements is `state::login::reconcile`.
- `src/fleet/boxstart.rs` — `login_life`, the box's election at session start (`skein box-start`).
- `src/fleet/login.rs` — `the_two_elections_agree_on_which_login_is_best`, which asserts that
  they agree rather than what they answer.

- `src/fleet/login.rs` — `keep_login_of`, a deleted box's login, by `state::login::last_of`, and
  the test `deleting_the_last_box_with_the_login_that_works_keeps_it`.
- `src/fleet/login.rs` — `EXPIRY_LIMIT_MS`, `login_boxes`, and the tests
  `an_expiry_no_real_token_has_wins_nothing` and `a_visiting_box_takes_no_part_in_the_fleets_login`.
- `src/fleet/login.rs` — `login_state`, reporting's judgement: a copy whose refresh token has
  not expired but whose `expiresAt` is more than `STALE_AFTER_MS` (12 hours) past is `Stale`, and
  no surface built on it calls a stale copy signed in (SKEIN-490).
- `src/fleet/login.rs` — `STALE_AFTER_MS`, with why 12 hours: an access token lives about 8,
  and the heal carries the freshest copy every 60 seconds.
- `src/fleet/login.rs` — `a_login_is_stale_only_once_its_last_refresh_is_past_twelve_hours`, the
  edges of that threshold.

**Reporting asks the fleet's freshest copy.** Whether the fleet is signed in is the state of the
best copy among the fleet's own kept one and every box's, elected by `login_life`, the same ranking
the heal uses (`fleet::freshest_state`, `fleet::runtime_logins`). The fleet's own copy alone would
read as stale on every working fleet: a box's refresh supersedes it, and the heal never replaces it
with a box's (ISO-5). A box's own copy is reported as stale only when no fresher copy exists that
the heal could hand it (`fleet::box_login`).

**What `Stale` is not.** Evidence that a copy was superseded: an idle fleet's copies age the same
way. It is reported as a doubt, a warning in `skein doctor` and a sign-in offered in the Inbox,
never as a failure, and nothing that seeds or heals reads it
([propagation-is-not-reporting.md](propagation-is-not-reporting.md)).

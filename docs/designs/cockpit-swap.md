# Swapping the cockpit: `/next` becomes `/`

SKEIN-1598 (plan 1.12). A plan for the coordinator and the owner. Written against master
`53e4d198`, 2026-12-11. A claim marked **[U]** is unverified and is checked by the item that rests on
it. Steps 1 to 4 are done: `/` serves the page built from `src/web/next/`, and the old page, `/v2`
and `/next` are gone (SKEIN-1734). Step 5's server cuts remain.

The citations in this document name lines as they stood at `53e4d198`: the inventory below is a
record of the old page, which the swap deleted, and is read in that tree.

## The owner's answers

On 2026-12-11 the owner took all eight recommendations (question q-4371f1d7). Each question below
now reads as decided, as recommended.

1. **Desktop notifications.** Area B keeps them; I3 says "ignored for now, the owner reads the
   Inbox". `/next` has the tab count only. Recommended: drop at the swap, add with Telegram later.
2. **Terminal recovery.** The old page retries a dropped terminal by itself and shows a
   waiting-for-a-slot strip (`src/web/app/board.js:933`, `src/web/app/board.js:1223`); `/next` said the terminal
   dropped and reconnected on a click. Recommended: carry the automatic retry, not the strip. Done
   in SKEIN-1730: the rules are in `cockpit/src/reconnect.mjs`.
3. **Fleet-wide settings the review did not place**: per-box memory ceilings and "apply to running
   boxes" (`src/web/app/shell.html:364`-`src/web/app/shell.html:366`), the default disk share, the old-build and
   tool-version day counts, the browser store budget, and "skein in every agent's session"
   (`src/web/app/shell.html:415`-`src/web/app/shell.html:430`). Recommended: one Settings → Fleet pane on `/next` holding them.
4. **AI enrichment** (`src/web/app/shell.html:426`): Haiku summaries for the board's headline line. `/next`
   shows no headline. Recommended: drop, with the headline.
5. **"Save every box's work to the host"** (`src/web/app/shell.html:380`, SKEIN-680). It reads as a backup,
   and "Save to this Mac" (SKEIN-1658) now does it per box. Recommended: drop.
6. **Cleaning from the cockpit**: a box's caches (`src/web/app/settings.js:1387`), a repo's old
   download cache (`src/web/app/settings.js:560`), unused shared browsers (`src/web/app/panels.js:61`).
   Area E has the agent clean. Recommended: drop the buttons; a box over its share is told and
   decides.
7. **Settings → Diagnostics** (`src/web/app/panels.js:1325`), including its row of containers no box owns.
   B7 makes a check visible only when it fails. Recommended: drop the pane; a stray container
   becomes a failing check if it matters.
8. **`docs/parity.md`.** It is the acceptance gate for the old page and counts `index.html`
   (`tests/parity_numbers.rs:98`). Recommended: this inventory replaces it; delete it and its
   test at the swap.

`/next` and `/v2` stop answering at the swap (no backwards compatibility).

## 1. Inventory

(a) `/next` has it, (b) build before the swap, (c) dropped (citing where), (d) the owner's call
(question above). "B", "A5" and similar are areas of the review's DECISIONS.md; "G0-1" is
guide/phase-0-1.md §1.12. `/next` files are under `src/web/next/`.

### Frame, board and keys

| Old control (where) | Routes | | `/next` or reason |
|---|---|---|---|
| Board, ranking, repo groups, collapse (`src/web/app/board.js:569`, `src/web/app/board.js:194`) | `/api/boxes`, `/api/events` | a | `rail.js` |
| Per-group "new box" (`src/web/app/board.js:208`) | `/api/boxes/:n/create` | a | repo page New box (`src/web/next/repo.js`) |
| Filter box (`src/web/app/shell.html:21`, `src/web/app/board.js:774`) | | a | rail filter, `/` key |
| `foreign:`/`managed:` filter, foreign sandboxes (`src/web/app/board.js:141`) | `/api/machine/sandboxes` | c | B, G0-1 |
| Row badges: VM, scope, disk chip, age (`src/web/app/board.js:404`) | | a | rail dot and Fleet page (`fleet.js`) |
| Row headline and task line (`src/web/app/board.js:532`, `src/web/app/board.js:537`) | | d | Q4 |
| Screen badge, half-signal caveat (`src/web/app/board.js:1361`) | | c | G0-1; SKEIN-1583 |
| Per-box Continue, the proceed chip (`src/web/app/board.js:267`) | `/:n/resume` | c | A6 (SKEIN-1582 cut the batch) |
| Decisions strip (`src/web/app/board.js:711`) | `/api/queue` | a | Inbox (`inbox.js`) |
| Gauges, click for load (`src/web/app/shell.html:41`, `src/web/app/boot.js:1352`) | `/api/fleet/resources` | a | rail gauges (`src/web/next/rail.js:108`) |
| Hover card of a box's resources (`src/web/app/settings.js:1180`) | `/api/fleet/load` | a | Fleet page; B folds it there |
| Live pip, reconnect (`src/web/app/shell.html:38`, `src/web/app/boot.js:572`) | `/api/events` | a | `src/web/next/boot.js:73` |
| Command palette (`src/web/app/panels.js:336`) | | a | `palette.js`; its voice, mailbox, review and diff entries go with those |
| Keys j/k, ↵, `]`, `d`, `l`, ⌘F (`src/web/app/boot.js:1`) | | b | ⌘N new box and a shortcuts list (B9); `d` goes with Diff |
| Key hints footer (`src/web/app/shell.html:44`) | | a | Inbox key line (`shell.html` of `/next`) |
| Resizable sidebar gutter (`src/web/app/boot.js:363`) | | c | not in the agreed layout (B, canvas) |
| Demo mode (`src/web/app/boot.js:1434`) | | c | B9 |
| Phone key bar (`src/web/app/shell.html:60`, `src/web/app/box.js:804`) | | c | B9, I11 |
| Beep (`src/web/app/box.js:851`) | | c | B "Alerts" |
| Tab count in the title (`src/web/app/box.js:827`) | | a | `src/web/next/inbox.js:67` |
| Desktop alerts button (`src/web/app/shell.html:34`) | | d | Q1 |
| Voice button and push-to-talk (`src/web/app/shell.html:35`, `voice.js`) | | c | B8 |
| Away digest (`src/web/app/panels.js:111`) | `/api/away`, `/api/away/seen` | c | B3, H7 |
| Warning rows and their dismiss menu (`src/web/app/boot.js:391`, `src/web/app/boot.js:629`) | `/api/health` | c | B7; checks are Inbox rows (SKEIN-1591) |
| Login-expired row, its login terminal (`src/web/app/boot.js:754`, `src/web/app/boot.js:1249`) | `/api/login/:rt/terminal` | b | A8; the Inbox's login check needs the button |
| Toasts, refusal text (`src/web/app/box.js:111`, `src/web/app/boot.js:1295`) | | a | `notice.js` |
| First-run checklist, launch gate (`src/web/app/settings.js:1082`, `src/web/app/settings.js:1140`) | | b | SKEIN-1597 and the first-run lanes in flight |

### A box

| Old control (where) | Routes | | `/next` or reason |
|---|---|---|---|
| Tabs strip, reorder by drag and keys (`src/web/app/box.js:136`, `src/web/app/box.js:161`) | | a | `tabs.js` has the keys; dragging a tab is not carried and nothing asked for it |
| Agent and Shell terminals (`src/web/app/board.js:959`) | `/:n/terminal` | a | `box.js` |
| Terminal retry, waiting strip, restore (`src/web/app/board.js:933`, `src/web/app/board.js:1135`) | | d | Q2 |
| Session tab (`src/web/app/box.js:258`) | `/:n/session`, `/:n/narrate` | c | B4 |
| Diff tab, inline comments, Send (`src/web/app/box.js:671`, `src/web/app/box.js:738`) | `/:n/diff` | c | B4 |
| Files (`src/web/app/box.js:561`) | `/:n/files`, `/:n/file` | a | `box-files.js`, whole box |
| Transcript (`src/web/app/box.js:304`) | `/:n/transcript` | a | `box-transcript.js` |
| Transcript search (`src/web/app/box.js:368`) | `/:n/transcript/search` | a | `box-transcript.js`, `cockpit/src/txfind.mjs` (SKEIN-1722) |
| Attachments: paste, drop, button (`src/web/app/boot.js:81`, `src/web/app/board.js:1392`) | `/:n/upload` | b | B "attachments stay" |
| Restart, agent-only or whole (`src/web/app/box.js:7`, `src/web/app/board.js:385`) | `/:n/restart`, `/:n/restart-agent` | b | A5; `/next` restarts only from the repo page (`src/web/next/repo.js`) |
| Stop (`src/web/app/box.js:18`) | `/:n/stop` | a | `src/web/next/box-settings.js:214` |
| Destroy (`src/web/app/box.js:45`) | `/:n/unpushed`, `/:n/destroy` | a | typed name (`src/web/next/box-settings.js:187`) |
| Box settings: commit as, disk, tracking, developer box (`src/web/app/settings.js:1285`) | `/:n/settings` and writes | a | `box-settings.js` |
| "Wire up" the tracker (`src/web/app/settings.js:1333`) | `/:n/sync` | b | I1 [U]: whether `/next`'s tracking write also mints |
| Clean a box (`src/web/app/settings.js:1387`) | `/:n/clean` | d | Q6 |
| "Update rules" (`src/web/app/board.js:1397`) | `/:n/sync/refresh` | c | B |
| Disk ask on the row (`src/web/app/board.js:749`) | `/:n/disk-ask` | a | Inbox |

### Panels and asks

| Old control (where) | Routes | | `/next` or reason |
|---|---|---|---|
| Questions (`src/web/app/panels.js:696`) | `/api/fleet/asks` | a | Inbox |
| Package requests (`src/web/app/panels.js:495`) | `/api/fleet/substrate` | a | Inbox |
| Write access panel and grants (`src/web/app/panels.js:842`, `src/web/app/panels.js:890`) | `/api/fleet/git-grants` | a | Inbox; grants on `identities.js` |
| Heavy jobs and Stop (`src/web/app/panels.js:651`) | `/api/fleet/jobs` | a | `fleet.js` |
| Load by box (`src/web/app/panels.js:11`) | `/api/fleet/load` | a | `fleet.js` |
| Shared browsers, clean (`src/web/app/panels.js:61`) | `/api/fleet/browsers` | d | Q6 |
| Mailbox, send, broadcast (`src/web/app/panels.js:398`) | `/api/mailbox` | b | a quiet reader (B); send and broadcast are c (G1) |
| PR review queue, its keys and rows (`review*.js`) | `/api/review*`, `/api/repos/:id/review*`, set-aside | c | settled before the review |

### Settings

| Old pane or field (where) | Routes | | `/next` or reason |
|---|---|---|---|
| Repos: list, base branch, kinds, remove (`src/web/app/settings.js:703`, `src/web/app/settings.js:574`, `src/web/app/settings.js:839`) | `/api/repos*` | a | `repo.js` |
| Repos: tracker connection, Plane project (`src/web/app/settings.js:703`) | `/api/repos/:id/settings` | b | I1; the repo page has no tracker row |
| Repos: review-queue switch | | c | A1 |
| Repos: token row, share warning (`src/web/app/settings.js:479`, `src/web/app/settings.js:809`) | `repo-token`, `repo-share` | a | identities (D) |
| Repos: old download cache (`src/web/app/settings.js:620`) | `/api/repos/:id/cache` | d | Q6 |
| Add repo dialog (`src/web/app/settings.js:1496`) | `/api/repos` | a | `repo-add.js` |
| Add repo: token, tracker, review fields (`src/web/app/shell.html:200`-`src/web/app/shell.html:262`) | | c | A1 "no questions at add time" |
| New box dialog: agent, tracker, commit name (`src/web/app/settings.js:1064`) | `/api/runtimes` | c | A2 drop; A5 names |
| GitHub: tokens, App id, probe (`src/web/app/panels.js:913`-`src/web/app/panels.js:1210`) | `git-credentials`, `git-probe` | a | `identities.js` |
| GitHub: read-only token (`src/web/app/panels.js:1041`) | `git-read-token` | a | `identities.js`, its "Read-only token" section (`idnReadToken`, SKEIN-1728) |
| Fleet: sandbox size, resize lines (`src/web/app/settings.js:1770`, `src/web/app/settings.js:1016`) | `/api/fleet/plan` | b | H2 keeps resize; it is host lines |
| Fleet: ceilings and apply (`src/web/app/settings.js:931`) | `/api/fleet/limits` | d | Q3 |
| Fleet: save every box (`src/web/app/settings.js:958`) | `/api/fleet/save` | d | Q5 |
| Usage (`src/web/app/settings.js:1`) | `/api/usage` | a | `cost.js` |
| Boxes: default agent | `/api/settings` | c | A7 |
| Boxes: git name and email default | `/api/settings` | c | D, each identity carries its own |
| Boxes: module notes and their model | `/api/settings` | c | I7, D5 |
| Boxes: disk, days, browser budget, plugin switch | `/api/settings` | d | Q3 |
| Boxes: AI enrichment | `/api/settings` | d | Q4 |
| Tracking: connections, add, token, remove (`src/web/app/settings.js:224`-`src/web/app/settings.js:337`) | `/api/sync/connections*` | b | I1 |
| Update: check, start, log, restart, cancel (`src/web/app/boot.js:819`-`src/web/app/boot.js:1208`) | `/api/update*` | a | `update.js`, `cockpit/src/update.mjs` (SKEIN-1724) |
| Versions: rollout, clean (`src/web/app/boot.js:1083`) | `/api/fleet/versions*` | a | `update.js` (SKEIN-1724); A9 "one control" |
| Diagnostics (`src/web/app/panels.js:1325`) | `/api/health` | d | Q7 |
| Keys pane (`src/web/app/settings.js:73`) | | b | B9 |

Not on the old page but on `/next` already: the Inbox's permission prompts, rule asks and
"leading up to this", memories, archive, the repo page. `/v2` has nothing `/next` lacks: it calls
`/api/queue`, `/api/repos`, `/api/acts/:id` and `/api/boxes/:n/create`, all of which `/next` calls.

## 2. Swap mechanics

**What serves what today.** `src/cockpit.rs:37`, `src/cockpit.rs:44`, `src/cockpit.rs:51` embed `index.html`, `v2.html` and
`next.html`. `src/bin/skein-server/main.rs:481`-`src/bin/skein-server/main.rs:485` route `/`, `/v2`, `/next`, repeated at
`src/bin/skein-server/fenced.rs:13`-`src/bin/skein-server/fenced.rs:15`; `src/bin/skein-server/door.rs:19` opens all three to
an unauthenticated visitor and `src/bin/skein-server/door.rs:115`-`src/bin/skein-server/door.rs:132` serve them. `cockpit/build.mjs:143` builds three
outputs and `--check` is a gate.

**What the gates will say.** Three tests make the swap more than a route change:

- `every_method_this_router_registers_has_a_caller_or_a_declared_reason`
  (`src/bin/skein-server/main.rs:1777`) reads the pages in `scanned()` (`src/bin/skein-server/main.rs:1657`). Every route
  only the old page calls loses its caller at the swap. The (c) and (d) rows above name them.
- The bundle stays scanned, so a `cockpit/src` module only the old page uses keeps its routes
  looking called. By the exports each page names, these are old-page only: `announce`, `away`,
  `decisions`, `dismiss`, `filter`, `fleetsize`, `held`, `jobs`, `saved`, `sizes`, `waiting`;
  `density` and `tone` are `/v2` only. Each goes with its tests in `cockpit/test/` [U, per
  export]. Four of them were taken up by /next afterwards and are live, so they stay:
  `fleetsize`, `held` and `sizes` in `src/web/next/fleetset.js`, `sizes` and `waiting` in
  `src/web/next/update.js` (SKEIN-1826 counted the callers).
- `tests/queue_field_readers.rs` required every PR-queue field to be read by `index.html` or the
  bundle. It was deleted with the queue's server half (step 18, SKEIN-1735), whose payload it
  censused.

**Other readers of the old page**, each repointed or deleted with its feature: SKEIN-1731
repointed the Rust tests that read the page as text (`src/cockpit.rs`, `src/answer.rs`,
`src/apiauth.rs`, `src/board.rs`, `src/stream.rs`, `src/health/check.rs`, `src/health/report.rs`,
`src/fleet/resources.rs`, `tests/page_scripts.rs`) to read /next for every kept feature, and left
the dropped features' tests on `INDEX` for step 4; SKEIN-1732 does the same for the browser suites
(`tests/ui/lift.mjs`'s `page` and `nextPage`). Run
`grep -rln 'web/index.html\|cockpit::INDEX\|web/v2.html' src tests tools cockpit` for what is left.

**Pointers.** Server text names old Settings panes: `grep -rn "Settings → " src --include=*.rs
--include=*.sh` (Git, Repositories, Boxes, Fleet, Diagnostics, Work, Usage, Developer), and
`cockpit/test/pointers.test.mjs` checks them against the old nav. `/next` itself pointed back at
"the current cockpit" from its shell, its repo and add-repo pages and the identities page; SKEIN-1733,
SKEIN-1712 and SKEIN-1717 made every pointer name a /next place, and the pointer test now reads
/next's pages.

**Documents.** `docs/recovery-survey.md` and `docs/line-cites.toml` cite `src/web/app/` lines
(`grep -c 'web/app/'` on each). Those citations become unfollowable when the folder goes, so the
swap rewrites them as "at `53e4d198`" or drops them [U: how `tools/prose-check.py` treats a
citation to a deleted file].

**Browser and node suites.** `NODE_SUITES` and `BROWSER_SUITES` in `tests/browser_suites.rs` list them, and
`tests/browser_suites.rs:839` requires every suite in `tests/ui/` to be in one list.

| Fate | Suites |
|---|---|
| Delete with the feature | away, voice, review, review/*, review_return, revbadge, rail, conversation, stacksteps, undo, actfail (PR merge acts), screenhalf, foreign, unowned, healthban, dismiss, resources, overlays |
| Repoint at `/` once `/next` has the feature | asks (its `#askq` half goes), attach, txsearch, restart, updatepane, updatestall, loginban, recovery, panecover, closecode, ptystall, termkeys, tabs, stream, feedback, popups, gitqrefused, jobs, usage, addtoken, addlocal, onboarding, smoke, fence (`tests/ui/fence.mjs:87` walks `/next` and `/`) |
| Already on `/next`, URL changes only | next, next-*, diskask, gitgate, substrate |
| Rewrite for the new frame | layout (the narrow window is SKEIN-1597) |
| Harness, page-agnostic | hatches, leakcheck, stalebin (reads `index.html` mtimes [U]) |

Where a repointed suite overlaps a `next-*` suite (usage and next-cost, jobs and next-fleet) the
lane merges them rather than keeping two.

**Order, each step green on its own.**

1. *Build the (b) rows on `/next`*, each with its suite reading `/next` (guide §1.1: "a feature is
   not moved until its test reads `/next`"). Parallel; the old page untouched.
2. *Repoint the Rust text tests of kept features* from `INDEX` to `NEXT`, as each feature lands.
   A test whose feature is (c) is left for step 4.
3. *Pointers*: server text and `/next` name `/next` places; `pointers.test.mjs` reads `/next`'s
   nav. Lands immediately before the swap, since between them a pointer names a page that is not
   `/`.
4. *The swap*, one commit, serial: `/` serves `NEXT`; delete `src/web/app/`, `index.html`,
   `v2.html`, the `/v2` and `/next` routes in both routers and `open_to_all`, `INDEX` and `V2`,
   two of `build.mjs`'s three outputs, `scanned()`'s two entries, the old-only bundle modules,
   the (c) suites and Rust tests, `docs/parity.md` and `tests/parity_numbers.rs` (Q8);
   `lift.mjs` reads `next.html`. Every route that loses its last caller goes into `declared`
   with the line "cut with the old page, SKEIN-<item>"; nothing server-side is deleted here, so
   the commit stays reviewable.
5. *Server cuts*, parallel after the swap: each deletes its routes, handlers, modules and tests,
   and its `declared` lines. The gate's second assertion (`src/bin/skein-server/main.rs:1859`) fails on a `declared`
   line whose route is gone, so a cut cannot leave one behind.

`src/web/next/` keeps its name; renaming it would touch every citation of it for nothing.

## 3. Proposed decomposition of SKEIN-1598

Each item names its files. **P** marks the ones that can run in parallel with each other; they
share only one-line `<!-- include -->` additions to `src/web/next/shell.html`, which the
coordinator merges.

**Before the swap (step 1, all P unless noted)**

1. **A box can be restarted from its own view, and skein still picks agent-only or whole.**
   `src/web/next/box.js`, `cockpit/src/boxview.mjs`, `tests/ui/next-box.mjs`.
2. **Files can be pasted, dropped or attached into a box's agent on `/next`.** A new
   `box-attach.js` page part; `tests/ui/attach.mjs` repointed.
3. **A box's transcript can be searched on `/next`.** `src/web/next/box-transcript.js`;
   `tests/ui/txsearch.mjs`.
4. **Settings → Work tracking on `/next`: connections, the repo's tracker, wiring a running
   box.** A new `tracking.js` page part, a row in `src/web/next/repo.js`, `cockpit/src/repopage.mjs`;
   verify whether `/tracking` mints (row "Wire up"). Not P with any lane editing `repo.js`.
5. **Settings → Update on `/next`: skein's update and the agent versions.** A new
   `update.js` page part and `update.mjs` module; repoint `updatepane.mjs`,
   `updatestall.mjs` and `restart.mjs` ("Restart on new build", SKEIN-1756).
6. **An expired agent login in the Inbox opens its login terminal.** `src/web/next/inbox.js`,
   `cockpit/src/inbox.mjs`, a new `login.js` page part; `tests/ui/loginban.mjs`.
7. **A quiet mailbox reader, off the main path.** A new `mailbox.js` page part (read only, no
   send, no broadcast); a palette entry in `src/web/next/palette.js`.
8. **⌘N starts a box from anywhere, and the keys are listed.** `src/web/next/boot.js`,
   `src/web/next/palette.js`, `cockpit/src/keys.mjs`. Not P with the first-run lanes (`boot.js`).
9. **Settings → Fleet on `/next`** (after Q3): sandbox size and resize lines, and the fleet-wide
   settings the owner keeps. A new `fleetset.js` page part.
10. **The read-only GitHub token is replaced on the identities page.** Resolved: it still exists,
    and is stored, replaced and forgotten in the "Read-only token" section beside the identities
    (SKEIN-1728); what skein says about renewing or adding one names that section (SKEIN-1761).
    `src/web/next/identities.js`, `cockpit/src/identities.mjs`.
11. **Terminal recovery** (after Q2). `src/web/next/box.js`; repoint `recovery.mjs`,
    `panecover.mjs`, `closecode.mjs`. Not P with item 1.
12. **Desktop notifications** (only if Q1 keeps them). `src/web/next/inbox.js`. Not P with 6.

Depends on, outside this item: SKEIN-1597 (narrow, empty, no-repos screens) and the first-run
lanes (`rebuild/firstrun`, `rebuild/firstrun2`), which `onboarding.mjs` needs.

**Steps 2 and 3 (P with each other, after their features)**

13. **The Rust tests that read the page as text read `/next` for every kept feature.** The
    `src/cockpit.rs` tests named in §2, `src/answer.rs`, `src/apiauth.rs`, `src/board.rs`,
    `src/stream.rs`, `src/health/check.rs`, `src/health/report.rs`, `src/fleet/resources.rs`,
    `tests/page_scripts.rs`, `tests/queue_field_readers.rs` (list both pages until the swap).
14. **The kept browser suites drive `/next`**: feedback, popups, gitqrefused, jobs, usage,
    addtoken, addlocal, smoke, fence, termkeys, tabs, stream, ptystall; merged with the `next-*`
    suite they overlap.
15. **Every "Settings → X" skein writes names a place on `/next`.** The strings found by the grep
    in §2, `cockpit/test/pointers.test.mjs`, the four "current cockpit" notes; closes SKEIN-1712
    and SKEIN-1717.

**Step 4 (serial, after 1-15)**

16. **`/` serves the new cockpit; the old page, `/v2` and `/next` are gone.** The files listed in
    §2 step 4. Also this document, `docs/recovery-survey.md`, `docs/line-cites.toml`,
    `docs/parity.md`, `tests/parity_numbers.rs`, `tests/browser_suites.rs`, `tests/ui/lift.mjs`.

**Step 5 (all P, after 16; each also edits the route table and `declared` in
`src/bin/skein-server/main.rs`, a small merge for the coordinator)**

17. **The away digest's server half goes**: `/api/away*`, `tests/away_digest.rs` [U: its module].
18. **The PR review queue's server half goes**: `/api/review*`, `/api/repos/:id/review*`,
    set-aside, `src/prq/`, `tests/review_queue.rs`, the queue's pull-request rows. Done ahead of
    the swap in SKEIN-1735: the old page's review pane asks routes that are gone until step 4
    deletes it, and the route gate listed them as cut ahead of the old page until the swap.
19. **Session and Diff go**: `/:n/session`, `/:n/narrate`, `/:n/diff`; `diff::box_unpushed`
    stays (guide §1.7).
20. **Per-box resume and "Update rules" go**: `/:n/resume`, `/:n/sync/refresh`.
21. **Foreign sandboxes go**: `/api/machine/sandboxes`, `src/machine.rs` [U: other callers].
22. **Mailbox sending and broadcast go** (G1): `POST /api/mailbox`, broadcast and cross-repo
    addresses in `src/mailbox.rs` and `src/store/mailbox.sh`.
23. **The settings the owner dropped go from `/api/settings`**: default agent, git name and email,
    module notes and model, and whatever Q3 to Q7 drop (enrichment, save, clean, browsers,
    diagnostics' own fields), with their settings keys.

Items 17 to 23 do not share files except `main.rs`'s two lists.

Items 17 and 19 to 23 were done in SKEIN-1735, and the token routes the old repo card used
(`/api/fleet/repo-token`, `/api/fleet/repo-share`) in SKEIN-1795. What stayed, because something
else reads it: the stream's keepalive tick (the SSE connection's only traffic on a calm fleet),
`answer`'s `vantage` (§2 of the architecture named it; cut in SKEIN-1804, when nothing in `/next`
was found reading it), `foreign` on a box row (`/next`'s first run reads it), the clean *listing*
(a box's `skein_clean` reads it), `fleet::save_boxes` (the CLI's `skein save`). The model-call
machinery that also stayed, once its last production caller (the doctor's model line) went, was
cut in SKEIN-1802. Item 22's box half was already done: `mailbox.sh`
has refused broadcast and cross-repo addresses since SKEIN-1618.

## 4. Self-review against the code

What I checked after writing, and corrected:

- The first draft put the old page's restart in `/next`'s box view. `src/web/next/box*.js`
  posts no `/restart`; only `src/web/next/repo.js` does. Moved to (b), item 1.
- I had disk asks among the old-only routes. `/:n/disk-ask` is in the bundle
  (`cockpit/src/inbox.mjs`), which stays scanned. Moved to (a).
- I had the `/sync` wiring as called by `/next`, from a hit in the bundle. The hit is a comment
  (`cockpit/src/boxview.mjs:178`); `/next`'s box settings write `/tracking` (`cockpit/src/boxview.mjs:231`). Left as (b)
  with [U].
- `/api/path` appeared in my route diff for `/v2`; it is inside a comment
  (`src/web/v2.html:327`), not a call. Removed.
- Continue: SKEIN-1582 removed the batch; the per-box `/resume` and its chip are still on the
  old page (`src/web/app/board.js:267`). Listed under (c) and item 20 rather than as already gone.

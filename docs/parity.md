# Parity gate

**The rewrite is not done when it works. It is done when it does everything the current
implementation does.** `docs/architecture.md` governs *how*; this governs *what*.

## How this was audited, and how to re-audit it

The first version was written from recollection. It contained capabilities that **do not exist**
(`download`, a `max` subcommand, an "adopted-module surface") and missed roughly fifty-five real
ones. A second pass added two more inventions (`substrate reporting`, a per-box "notes" field) and
printed three counts none of its own commands reproduced. **A list with fabricated entries cannot be
a gate**, because the absence of an item stops carrying information.

These commands reproduce the numbers stated here. They have been run, and — since the numbers went
stale once, which is the failure this whole section is about — **`tests/parity_numbers.rs` now runs
them on every `cargo test` and fails when a count moves.** A number here is a claim about the code,
so it is checked like one. Updating it is one line, and the failure says which.

**Every number in the block below is checked, including the one inside a parenthetical**, and that
clause is there because the parenthetical was the exception. It read "that gives 84" while the
command it names answered 86, and it had no reader: the count was pulled off the line as its first
whitespace-separated word, so `86)` was never a number to anything (SKEIN-986). A stale count
inside a reproduction block is worse than one in prose, because the block is what a reader checks
the prose against.

**A count outside this block is not written as a count** (SKEIN-874). Nothing reproduces a number
in a sentence: §5 said "seven panes" while the page had eight, and no test could have said so. So
the prose below names what it would have counted, or points at the one place that holds the list,
or says which commit the number was true at. A new count that matters goes in this block, with
its check in `tests/parity_numbers.rs`.

```sh
grep -c '\.route('  src/bin/skein-server/main.rs               # 116  (NOT '.route("' — that gives 101, missing every entry whose path is on the line below)
grep -oE 'id="[a-zA-Z0-9_-]+"' src/web/index.html | sort -u | wc -l   # 181 unique, 186 occurrences
grep -c 'function ' src/web/index.html                          # 452
grep -c 'CheckLabel::named(' src/health/report.rs              # 17 checks on the health banner
sed -n '16,184p' src/bin/skein.rs                               # the dispatch: subcommands and flags
```

**Line citations below are grep-able rather than numbered wherever a name exists**, because the
numbered ones all drifted between the first audit and the second and a reader who checks two and
finds both wrong stops checking the third. A citation nobody can follow is how a capability that
quietly disappeared comes to read the same as one that moved.

Keyboard shortcuts have a single declaration — `const KEYMAP` in `src/web/index.html`, whose
comment says it exists "so the keys documented here cannot drift from the keys the app binds". **The
code has drifted from it anyway**, so this is still a gap: `ArrowDown`/`ArrowUp` alias `j`/`k`, `o`
aliases `↵`, `[` and `}` move between sessions (asymmetric because `]` is taken — likely a latent
bug), and **holding right-Alt for 260 ms is push-to-talk**. Read KEYMAP *and* the keydown handlers.

**The rule:** an item leaves this list only by moving to §7 with a reason. Never by being forgotten.

## 1. Triage

- The board, its ranking, and **collapsible per-repo grouping** with counts, persisted collapse
  state, and a per-group new-box action (the per-group pull is in §7).
- Live updates over the event stream; the live/reconnecting pip and a manual reconnect action.
- Attention states with four decision kinds — permission · question · trust · auth-or-quota — and
  the four-way pause classification (needs-input / fork / proceed / statement) with its ranking.
- **Signal provenance display**: the half-filled dot, and `hooks only` / `screen lost` /
  `screen unread`. This is the architecture's own level-versus-edge thesis, already shipped.
- Per-box task line; search and filters; the needs strip.
- **The away digest** — the server's journal of state changes since the last time the board was
  looked at (`/api/away`, marked by `/api/away/seen`), one line per box on where it ended up (needs
  a decision, waiting for you, hit an error, finished, back to work, left the board),
  priority-sorted, each row clicking through. It survives a reload and agrees across tabs.
- Fleet gauges: load, resources, limits. **Per-box load view** (which box is eating CPU, memory,
  disk, ranked) and the per-box resource hover card and disk chip.
- **The heavy-jobs list** (SKEIN-1422) — every box's waiting and running `skein-job` work, with
  the cores asked, granted and used, memory, time, why a job waits, and the pool; a **Stop** on each
  row that takes a waiting job out of the queue or kills a running one, whose agent is told the
  owner stopped it. Deep links `/#jobs` and `/#jobs-<box>` (`jobsForHash` in
  `cockpit/src/jobs.mjs`). An **average over** pick (`JOB_OVER`: now, 1, 5 or 15 minutes, whole
  run; now by default, kept per browser) sets what each job's cores used and the machine's busy
  cores on the pool line are averaged over, from readings the server keeps in memory
  (`cgroup::Rates::averages`, `machine::MachineBusy::averages`); a span not covered yet shows the
  longest that is, and says so.
- **The board's state taxonomy** — `GROUPS`, in `cockpit/src/groups.mjs` since the pure functions
  moved there (`9116043`), with node tests of its own: ranked groups, each naming the states it
  takes, plus `NEEDS_YOU` and `labelOf`. Its comment records a shipped defect: three copies of "owed to you"
  disagreed, so the title said "3 need you" while the mouth stayed shut. **One definition, or the bug
  returns.**
- **The standing-debt announcer** — `announceStandingDebt` / `settledOwed` in `index.html`, with the sentence itself in
  `cockpit/src/announce.mjs` (`owedSentence` is gone — there is one sentence-maker now, SKEIN-112): level-triggered rather than edge ("a box that turned while you were
  looking at the board was marked seen and never spoken"), a grace window, once-per-box dedup, a ≤2
  threshold before collapsing to a count. The channels below are not the feature; this policy is.
- Alerts, toasts, **favicon badge, document title count, audio beep**.
- **The first-run checklist** — `firstRunHtml()` in `index.html`: **five** gated steps — sbx, the
  warden, an agent login, a repository, and how boxes push (`h.sbx`, `h.warden`, `h.logins`,
  `repos.length`, `h.git_credential` in the `steps` array of `firstRunHtml`) — each carrying the
  action that resolves it, driven from `/api/health`. This is the shipped implementation of the
  architecture's laws 1, 6 and 7. This entry said **four**, and there are five — count the objects
  in the `steps` array. A step is a gate, so an undercount is a gate nobody is holding the rewrite to.
- **Keyboard shortcuts** from `KEYMAP`: `j`/`k`, `↵`, `d`, `]`, `l`, `/`, `⌘N`, `?`, `esc`, plus the
  Mac/non-Mac glyph translation.
- Voice: mouth and ear, including *read what needs me*.
- Command palette; mobile on-screen key bar; **resizable sidebar gutter** with persisted width and a
  docked rail mode.
- `?demo` mode — a seeded board. Needed for design work on the component library.

## 2. Converse

- **Two session kinds per box — agent and shell.** Not one terminal.
- **The tabbed session dock**: multiple concurrent live terminals, persisted across reload,
  drag-to-reorder with order remembered, `⌥1`–`⌥9`, `⌥[`/`⌥]`, `⌥⇧[`/`⌥⇧]`, close-all, cycling.
- **Attachments**: paste a file, drag-and-drop onto a board row or the dock, or the button; folders
  keep structure; capped at 200 files and `UPLOAD_CAP` 2 GB per file, enforced as the bytes go past; streamed not buffered; one batch directory per drop; the in-box path
  is pasted into the live terminal.
- **Terminal clipboard** — `⌘C`/`⌘V` inside the keydown gesture; `⌃C` deliberately never intercepted.
- Session lifecycle: start, stop, restart, resume. **Restart is one button
  that chooses** (SKEIN-1326): a box that started under an older launcher than the one installed
  (its row's `cover`) is restarted whole, after asking — `skein restart`'s own path, the route
  `/api/boxes/:name/restart` — and every other box restarts only its agent (`restart-agent`).
- **Session digest** — "what happened here": blocked-on, last message, journal, commits, diff
  summary, assembled from free signals with no model tokens. Distinct from `narrate`, which is the
  paid version.
- **Update rules / refresh docs** — re-apply work-tracking documents that are older than the store's,
  rewriting only documents the box has not edited; shift-click widens it.
- Transcript reader, with search — your words, Claude's or both, in the session or all of a box's sessions, and a result opens the record at that message (SKEIN-1323, `search_transcript`); statusline; runtime selection; `skein attach --agent`.

## 3. Review

- Diff, with **provenance**: the base ref is named, and when the box is down the last-turn patch is
  shown *and labelled stale*.
- **Files tab**: reads the box's own tree (`list_files_in_box`, an `enter`); markdown with
  relative-link navigation; README auto-opens; images inline; symlink escape guarded. **The
  labelling is parity. The fallback's target is not, because it is already empty for some repos.**
  When the box is down `list_box_files` falls back to `list_host_files` — the *host clone* — and
  labels it *"read from the host clone"*; `src/files.rs` says of that path, in its own comment, that
  "for a repo whose host clone never got a working tree it is empty — which is exactly how 'the
  Files tab shows nothing' happened while the agent had a full tree three feet away". That is
  today's behaviour, not a consequence of a future removal, and in-fleet it widens: architecture §6
  says in-fleet skein cannot reach host paths at all. So the requirement is the box read, the
  `Answer::from_host` / `Answer::from_box` labelling, and a fallback whose target exists — **§7
  frames the fallback's target as being removed later; it is already unreliable now.**
- **Inline diff comment composer**, comments interleaved between diff lines, `⌘↵` to save.
- The pull-request queue. **Four actions, not one**: approve, request-changes, comment, **merge**.
  Merge is destructive and must not hide behind a verb. The model-driven ask, draft and reading
  left with the review engine ([`decisions/review-engine-removed.md`](decisions/review-engine-removed.md)).
- Review filter chips: all / author / reviewer / mentioned.
- **An unreadable set-aside file is said, not read as empty** (SKEIN-552). A corrupt `archived.json`
  or `snoozed.json` puts an amber blind-spot line on the queue naming the file, and a `move it aside`
  chip renames it to `<file>.unreadable-<date>` beside itself (`prq::move_set_aside_aside`) —
  never a delete, and only while it still will not read.
- **Stacks, as trees rather than lines** (`revChains`, SKEIN-147/160/288). Detection is
  `base_ref → head_ref` over the queue the pane already holds — no network, no model — severed at the
  repo's own `trunk` by NAME, so a trunk pull request cannot dissolve every stack rooted on it and a
  FORK is not mistaken for a trunk. Steps are laid out depth-first, a branch says which step it left
  from, and a step's number is its DEPTH — carrying `+` ("at least") whenever the stack's lowest
  steps are not in the queue, because a number that claims more than it knows is the defect.
- **Blind-spot reporting** — the queue states what it could not see rather than under-reporting.
- Archive; review counts.
- **The review pane's own interaction rules** (SKEIN-151/154/159/162, SKEIN-288). These were
  argued in a UX review of 23 August 2026 against a fixture of twenty-nine pull requests; the review
  was a dated working note and has left the repository, and what it settled is here, because the
  code cites it. Each rule names where it lives.
  - **The keyboard.** While the review pane has the dock, `REVIEW` in `cockpit/src/keys.mjs` is
    consulted *instead of* `FLEET`, and a miss does not fall through: a fleet key pressed behind the
    pane would move a selection the reader cannot see, which is data-loss-shaped with a composer
    open. `j`/`k` walk rows, `n`/`N` walk rows not yet decided, `→` enters a stack and `←`/`Esc`
    leave it one level at a time, `↵`/`o` open the row (`rev-open`), `e` sets aside, `u` undoes,
    `/` searches, and `g h` is the only route to GitHub. `c`, `r`, `]` and `[` addressed hunks and
    files in the reading view that CKP-7 removed (§7); they stay bound, each answering with a
    sentence that names the chip or key that took the job (SKEIN-568), because being in `REVIEW` is
    what keeps them out of `FLEET`.
  - **Three deliberate absences.** `m` (merge) is unbound: it is the one act this pane cannot undo,
    so it is a chip behind a confirm that names the head sha (`revAct`, SKEIN-365). `a` is bound
    and refuses out loud: *no verdict from a surface that is not showing you the change*, and a
    collapsed row shows none — the verdict chips are drawn in the row's body (`revVerdictHtml`).
    `o` means "open it here", as it does on the board; leaving the product is `g h`.
  - **A verdict's feedback lands where the eye is** (SKEIN-162). A press is held for eight seconds
    by `revPending` and its receipt is painted into the row itself by `revPendingPaint` — not a
    toast in a far corner. The row is marked in place and does not vanish, because a row vanishing
    from a list being walked by keyboard loses the reader's place; `u` inside the window cancels it;
    a verdict GitHub refused stays on screen with its reason rather than disappearing, because a
    verdict that silently did not land is the worst thing this surface can produce. Set-aside
    follows the same shape: grey in place, undoable, gone on the next load.
  - **One open row.** Opening a row closes every other row and any open stack
    (`src/web/app/review-keys.js`). Unbounded expansion grew the pane's scroll height by three
    quarters over five opens and survived every refetch.
  - **A queue's lanes come from readiness, not from what you have done** (`prq::Lane`, derived in
    `build_pr`). *Your move* (`NeedsYou`): somebody is waiting on your review and nothing stops you
    giving it. *Their move* (`Waiting`): you wrote it, your verdict stands and GitHub has not asked
    you again (SKEIN-354), or GitHub's own `reviewDecision` already reads `APPROVED` (SKEIN-142).
    *Not ready* (`NotReady`): a draft or a conflict, drawn as a count with its reasons rather than as
    rows. Failing checks deliberately do not demote a row: where CI runs only after review, red is the
    ordinary state of a pull request awaiting you. The rule replaced one that derived the lane from
    whether you had reviewed the current commit, which a review of 23 August 2026 found putting all
    twenty-nine open pull requests in one lane; that review has left the repository.
  - **The move mark says whose move it is, and nothing else.** Your move is the only lit mark in
    the column; `.mv.blocked` is a stack step whose base you have not reviewed, found by branch name
    and not by position; red CI is said once for the repo rather than on twenty-five rows. The age
    column is shown because it is the sort key — a queue sorted by a field it does not display
    cannot be audited.
  - **A queue that could not be refreshed keeps its remembered copy** (SKEIN-154). `loadReview`'s
    failure path shows the last queue `revSeen` holds, marks it `remembered`, and does not write it
    back there, because a failure is not an answer; `.revwrap.notlive` dims it, and the dimming is how a
    reader tells at a glance that it is not live. One repo of several failing never reaches this
    path: it is a `.revfail` line above the rows the other repos still fill.
  - **"Clear" is a claim, made only about queues that were read** (SKEIN-154/245). `revClearHtml`
    draws the calm screen for the your-move lane only when nothing has narrowed it; `revUnasked`
    decides what the headline may say. A repo whose queue is switched off arrives in
    `MergedQueue::skipped` and reads *skein did not ask about …*, a repo whose queue failed reads
    *skein could not read …*, and an unasked repo shows `—` where a count would be, never `0`.

## 4. Box and fleet management

- Create, destroy with confirmation, stop, per-box disk allowance, identity, git scope,
  tracking, sync provisioning and refresh.
- **Box creation happens over the WebSocket, not a REST route** — `terminal()` takes
  `?launch=<branch>` and creates the box before attaching. Any plan that ports the API before the WS
  loses box creation.
- **Per-box filesystem isolation** (`src/box-session.sh`, the block that begins `--tmpfs`): a `--tmpfs` over the fleet root and
  over the box-state parent with only this box's own directories bound back — covering boxes created
  *after* this one starts, "which an enumeration could not" — an empty file bound over the
  fleet-agent token, and another over `$SSH_AUTH_SOCK`. The measurement that motivated it is in the
  comment: another box's conversation history was simply readable, and "the shortest path out of a
  box was not an exploit at all, it was `cat`."
- **The workshop (privileged) box** — `POST /api/boxes/:name/privileged`, the `bs-priv` control, and
  a per-start terminal banner whose comment says "the whole risk of this switch is forgetting which
  box carries it". It removes the bind hiding the fleet-agent token, i.e. **it grants a box sandbox
  root at any time from the cockpit**. Deliberately non-exclusive.
- **The package-request queue** — a box asks for apt/npm, the owner approves, and the approval is
  **remembered in a manifest replayed into every future launch**. An approval system with an install
  path, not a setting.
- **The git-write-request queue** — the git shim intercepts a push the box is not scoped for and
  files a request; grants are hour-limited, revocable, displayed live or expired; plus the credential
  probe.
- Fleet resource and limit editing, GitHub credentials, read token, health.
  (`/api/fleet/substrate` is **not** a second readout — it *is* the package-request queue above.)
  Transport reporting is **not** on this list — §7 deletes the transport and the readout with it.
- **Fleet create, resize and sizing are parity for the *warden*, not for in-fleet skein.** Create
  and destroy terminate their own reconciler, so `docs/architecture.md` §7.5 puts fleet lifecycle
  outside the fleet *permanently* — requiring in-fleet skein to serve them would require the thing
  the architecture forbids. The gate is that the operations survive the move, at the warden (§8),
  with skein's side being the surface that asks for them.
- **Host capacity is no longer measured, and reporting nothing is the requirement.**
  `fleet::host_capacity()` (`src/fleet/create.rs`, `pub fn host_capacity`) used to read
  `available_parallelism()`, `/proc/meminfo`'s `MemTotal` and `df -Pk /`. Inside the sandbox all
  three answer for the **sandbox**, not the host — `nproc` → 11 and `MemTotal` → 25.8 GiB on this
  box, against a 12-core machine — and `proposed_fleet_size` would then offer 70% of the fleet's own
  share as 70% of the machine, so a fleet resized from that proposal shrinks every time somebody
  accepts it. Skein only runs inside the sandbox now (SKEIN-576), so every reading it could take is
  the wrong one and it takes none: the function returns zeros and an empty disk path, which is the
  vocabulary `HostCapacity` already had for "could not be read". So the parity requirement is **not**
  "reports host capacity". It is that a number which cannot be honestly measured is not supplied to
  the sizing decision at all — the same failure `proposed_fleet_size` refuses to make with
  `configured_field`. Sizing a new fleet therefore needs a person's number or the host's, which is
  §7's entry on the rebuild control.
- **`ensure_probe_all` / `ensure_kit` / fleet healing** — skein installs its probe scripts
  (`src/probe/`), the store kit beside them (`src/store/`) and hook wiring into every registered
  repo's store on every start, and repairs a running fleet to match the
  binary. **Without these there is no turn state at all.**

## 5. Cross-cutting

- **API authentication** — the bearer token, the gate middleware, `?t=` → HttpOnly SameSite=Strict
  cookie → redirect stripping the token from the URL, and the no-token landing page. This exists
  *because a box reached the host cockpit*. In-fleet skein needs it more, not less.
- **WebSocket Origin guard** (DNS rebinding), the Tailscale ULA allowance, `$SKEIN_ALLOWED_ORIGINS`,
  and the off-loopback bind warning.
- The event stream; mailbox including the owner's **broadcast to all boxes**. The cross-project
  relay and the addresses it served are gone (SKEIN-1618): a running box of any repo is reached
  live, and a box's mail goes to one box of its own repo.
- Settings: a pane each for boxes, fleet, GitHub, keys, tracking, update, usage and diagnostics (the
  set-pane elements of the page), save-on-blur, unsaved-changes indicator,
  host-capacity measurement (of whichever machine skein stands on — see above), and refusal to
  save when config is unparseable.
- **Settings → Usage** — what the fleet has cost, read from each box's own transcripts where they
  already live on the host. Fleet and per-box totals, per-model, per-month and per-week (ISO,
  Monday to Sunday, UTC) breakdowns with the period the reading was taken in marked "so far", the
  latest days as rows, the heaviest day and the box that drove it, and how old the reading is. Nothing is read on page load:
  a reading walks every box's transcripts, so the pane asks once when it is first opened, re-reads
  only when a person presses Refresh, and re-reads on its own at most hourly. It shows **no figure
  at all** rather than a zero before it has read, because a zero is the one wrong answer a person
  would believe. A model whose price skein does not know is reported with its token counts rather
  than costed at nothing — the same rule, one level down.
- `.env` loading, with a malformed file reported rather than silently truncated.
- Sync connections and their tokens.
- **Per-repo settings** — `plane_project`, `sync_connection`, `review_queue`, `base_branch` (the
  branch a new box starts from) and `read_prs` (Read ahead), plus `store` and a
  per-repo write PAT from the Add-repository overlay, which GitHub is asked about before it is
  saved and which an existing repo's card can share from another repo. These live in `repos.json` /
  `connections.json`, not `Config`, and save on blur — a different persistence contract. A repo has
  no runtime of its own: a box runs the fleet's **Default agent** or the one picked for it in the
  New box dialog (the owner, 2026-09-27); an old `repos.json` that still names one reads fine.
- **Four vendored asset routes** — xterm, xterm.css, addon-fit and marked served from the binary.
  "The cockpit works with no CDN and no network" is a capability, and these are the only other
  entries in `open_to_all`.
- **The `sudo` shim** and **`git-credential-skein`** — named, because only the git shim was.
- **`realign_transcript`** — the conversation-slug repair for a moved checkout.
- Mailbox message kinds (note / handoff / review-request) and `⌘↵` to send.
- **SSH key handling** — loads a host key into the host ssh-agent, which is forwarded into boxes.
  **The forward survives the move; only the key file does not.** See §7.
- CLI: `ls`/`status` (**the default command**), `add`, `repos`, `remove`/`rm`, `doctor`, `shared`
  (including `shared import <box> [--include] [--apply]`), `start`, `login`, `resize`, `attach`,
  `version`, `help`; flags `--branch --agent --attach --handoff --id --include --apply
  --disk --drop-docker --version/-v --help/-h`.
- **`--drop-docker`**: resize *refuses* rather than warns when Docker holds unpushed images, and
  refuses on "could not ask" too.

---

## 5a. Found in the third audit, and previously missing

- **The voice command grammar** — one verb table (`VOICE_VERBS`), longest-phrase-first matching,
  and `voiceTarget`
  resolution (named box → last spoken → selected → the only one owed an answer). Including
  **`tell it <words>` / `tell <box> <words>`, which posts a free-form prompt to the agent verbatim** —
  a second write path into a box, by voice.
- **The composer stays a plain text field, because that is what makes a prompt dictatable.** There
  are two shapes of voice here and the cockpit ships only one of them itself. Holding right-⌥ is
  fire-and-forget: a closed verb list (`VOICE_VERBS`), and one open path (`tell`) that posts what it
  heard with nothing in between to read first. **Writing a *prompt* by voice is the operating
  system's job** — macOS Dictation into the mailbox composer (`#mbx-body`, "Message to the box(es)…
  (⌘↵ to send)"), which transcribes on the Mac, leaves the words on screen to be read and edited,
  and sends them on ⌘↵. A composer that stops being a field the OS can dictate into therefore loses
  a capability nothing else provides. Nothing in the cockpit says any of this, which is how the
  owner came to ask how to "enable voice for writing prompts".
- **Desktop notifications** — permission, per-box tag and renotify, click focuses and opens the box.
- **How inline review comments are delivered**: assembled per file and line and **bracketed-pasted
  into the agent's live terminal**, then cleared. That is *why* "commenting is an Act against a box"
  is true rather than aspirational.
- **The shared toolchain and build cache** across boxes (see §7).
- **`shared-paths.txt`** — removed by the owner's decision (SKEIN-1619,
  `docs/decisions/project-files-go-in-shared.md`). It put a repo's gitignored files into every
  box's checkout. Such a file goes in `$HOME/shared` now, and the agent copies it into its checkout.
- **`$HOME/shared`** — a project-scoped durable workspace symlinked into every box, failing loudly.
- **The health banner** — always-on, every check the report carries (`CHECK_LABELS`, counted in the
  block at the top of this document) plus dark and stale box counts, showing the first failure's own
  sentence and clicking through to diagnostics. It read "seven checks" until SKEIN-1004 while
  `CHECKED` held twelve: the one claim in this section that stated no command of its own, so
  `tests/parity_numbers.rs` had nothing to run and the number could only go stale quietly.
- **Row hook-health with one-click repair** — `no signals` and `update probes`, the latter for a
  session predating the installed probe contract.
- **The `open` scope tag** — badges a box holding the fleet-wide credential.
- **Terminal scrollback carry-over on reconnect**, with its `── reconnected ──` marker.
- **Fleet settings**: Docker shares the fleet disk (one disk vs two — "the two disks are also two
  firewalls"), confirm-before-destroy as a *setting*. The branch a new box starts from was a fleet
  setting and is now each repo's own, on its card (the owner, 2026-09-27).
- **The inherit/override grammar** in box settings — absent means inherit, empty means explicitly
  nothing, a value overrides — across tracking, identity and disk, each default naming what
  inheriting currently means. And **disk is measured, not enforced**, said in the UI.

## 6. Items listed here that have no UI caller

`store/telemetry/<vmid>.jsonl` — durable per-turn token usage, written by two probes and **read by
nothing** anywhere in the server or the page. It belongs here or it should be deleted deliberately.

## 7. Deliberate removals and forced changes

Each is a decision, with its cost stated in the user's terms.

**The merge train, its workflows and the AI review engine are removed** (the owner, 2026-11,
SKEIN-1509 and SKEIN-1510). Gone from the review pane: the train panel, the workflow editor, the
AI reading and its gist on a row, read-ahead and its daily ceiling, `R`, the composer's ask and draft,
and the "Reviews act as" setting. The cost: nothing merges or reviews a pull request unattended, and
a row no longer carries a model's summary. A person still reads, comments, approves, requests changes
and merges there, and an agent in a box can review with its own tools.
[`decisions/review-engine-removed.md`](decisions/review-engine-removed.md) says what it did and how
to recover it.

**Continue N is removed, with its batch-resume route, its AI hold-back and the `proceed?` chip**
(rebuild plan 0.2, SKEIN-1582). The header's **▸ Continue N** resumed every box the fork-detector
classed a trivial "shall I proceed?" in one gesture, through `POST /api/resume-batch`, and with AI
enrichment on it first asked the model whether each was really a decision and held those back. The
row's `proceed?` chip did the same for one box. The cost: a box that ended on "shall I continue?" is
now answered from its terminal, or by the voice "continue" verb, one box at a time. What stays: the
fork-detector itself, which still ranks the board, labels a real question `asks` and feeds the away
digest, and the per-box `POST /api/boxes/:name/resume`, which the voice verbs use. AI enrichment
now does one thing, the narration of a box with no journal.

**Pull is removed: the repo header's ⟳, its route and `skein pull`** (the owner's product review,
2026-11-24, A1; rebuild plan 2.10, SKEIN-1607). Each refreshed the mirror a repo's boxes clone from,
through `POST /api/repos/:id/pull` or the CLI verb. Starting a box already refreshes that mirror
before it clones (`src/fleet/start.rs`, the `fetch_mirror` call in `start_box_inner`), and an agent
pulls from GitHub itself, so nothing is lost but a way to refresh a mirror no box is about to use.
A mirror that cannot be made now says the next box start tries again, where it named the verb.

**Module notes, CODEOWNERS reading, contract signals and the change view are removed** (the owner's
product review, 2026-11-24, D5 and I7; rebuild plan 2.10, SKEIN-1607). The review pane's notes chip
and panel wrote and listed a standing note per module, through `GET /api/repos/:id/modules` and
`POST /api/repos/:id/modules/write`, each note keyed to the commit its module was at; CODEOWNERS
was read to name a module's owners; a diff scanner flagged changed interfaces; and `/v2`'s change
tab joined the two through `GET /api/repos/:id/review/:number/shape` and
`GET /api/boxes/:name/shape`. The owner did not use them. The cost: no per-module description of a
repo and no module-by-module reading of a change in skein; a pull request's diff is on GitHub, and
a box's agent can describe its own change. `/v2`'s pane is the box's terminal. Notes already
written stay on disk under the repo's review folder, and nothing reads them.

**Repin is removed** (rebuild plan 0.2, SKEIN-1581). `POST /api/boxes/:name/repin` rewrote a
box's launch spec to another branch without relaunching it, so a reconnect would stop putting the
agent back on its creation branch. It had no CLI arm and no UI caller, and the reason for it is gone:
the kit checks the launch branch out only on a box's first start (`src/kit/skein-startup.sh`, the
`skein-branch-checked-out` marker), so an agent that moves to another branch stays there. The cost
is only to someone who called the route by hand.

**A repository no longer picks a runtime, and the Add-repository overlay's agent picker is gone**
(the owner, 2026-09-27, SKEIN-1207). A runtime is one fleet default (Settings → Boxes → Default
agent) plus a pick per box in the New box dialog. What it removes is a third place the same choice could be
made. `skein add --agent` is refused with where the
choice lives now, and an old `repos.json` naming a runtime still loads.

**Adopt-in-place is removed, and nothing replaced it: a repo is a remote.** This entry used to
describe a replacement — "a local filesystem path is a valid git remote, so a repo with no server
still works: skein clones it into the mirror and fetches from your path" — and that replacement was
never built. It is true of git and false of skein. `registrable_source` (`src/repos/source.rs:28`) requires
a scheme, accepting only `https://`, `http://`, `ssh://` and `git@host:`, and `add_repo` refuses
everything else before it clones anything (`src/repos/add.rs:106`), in the words *"is a path, and skein
registers repos by remote"*.

So the cost is larger than the old entry admitted, and it is stated here rather than in the future
tense: **a repo with no server anywhere cannot be registered at all.** Not "its uncommitted work
stops being visible" — it cannot be added. The reason is the one the refusal itself gives: skein runs
inside the fleet sandbox, where no host checkout is reachable, so a path-registered repo would have
nothing to fetch from, and would differ from a URL repo in nothing a box could observe. Anyone whose
repo has no server needs a server — a bare repo reachable over `ssh://` is enough.

One consequence the old entry listed as "must be built, not assumed" was in fact built: `diff`, and
the module notes and CODEOWNERS reading while they existed, read the repo's mirror through
`repos::Tree` (`src/repos/mirror.rs:277`) rather than a working checkout.

**The fleet-wide GitHub secret is no longer seeded, and the control that did it is gone.** Skein
ran `sbx secret set -g github -t "$(gh auth token)"` once per machine, so a box that had not been
scoped could still fetch, push and open PRs. Architecture §13a deletes the machine-global store, and
both halves of the seeding were the host's anyway: `gh auth token` reads the host's login and
`sbx secret set` writes the host's keyring. The **Overwrite token on startup** switch went with it
(`force_gh_secret`, `$SKEIN_FORCE_GH_SECRET`) — it existed only to pass `-f` to a call that no longer
happens.

What is lost, stated in the user's terms: **a fleet that has never been seeded can no longer give an
unscoped box any GitHub credential at all.** Scoping is the path — a GitHub App or a per-repo PAT,
both skein's own and both configured in Settings → GitHub & keys. A fleet seeded before this kept
its secret in `sbx`'s store, and for a while its unscoped boxes still held it; since the fleet scope
was removed (SKEIN-1643, the owner's decision of 2026-12-10) there is no unscoped box, so no box
holds the account token, seeded or not, and the switch that said boxes push as the account went too.

**Moving the volume is reported, never performed** (SKEIN-574). `skein volume move` used to do the
work: measure, copy the tree whole with its symlinks, re-mint the secrets, repoint the paths, and
leave a marker on the old copy so it could not be quietly reused. It still refuses when the fleet
sandbox is up — and now it always is, because skein runs *inside* that sandbox and
`config::load_config` gives an empty fleet name the default (SKEIN-484), so `fleet::fleet_exists`
answers `Some(true)` for the one name that matters. The volume is bind-mounted at sandbox create;
moving it is architecture §7.5's shape one level down, an act that ends the process performing it.

So it is an **Operation** (§2.4) with `class: destructive`, which means nothing in skein may drive
it however the check reads. What a person gets instead of a button is the recipe, printed where the
refusal is: the `sbx rm -f` line, the `mv`, the `export SKEIN_HOME=`, and the `sbx create` line with
the new path — the two `sbx` lines rendered by `warden_client::Act::command`, the same renderer the
warden's approval prompt and `skein doctor` use, so what somebody is told to type cannot drift from
what the warden would run. The operation's id is derived, not minted, so asking twice about one move
names one operation.

What is lost is the one-command move. What is not lost is any of the machinery: the copy, the
re-minting and the "do not quietly reuse the old one" marker are all still there and still tested —
they are what a person's `mv` is checked against, and what a host-side doer would call the day one
exists.

**`skein doctor` no longer has an `sbx` row, and a missing `sbx` is never a fault.** It used to be
one: on a host, no `sbx` meant no box could be created, started or entered, and the report said so
with `PATH` in the fix. Skein runs inside the fleet sandbox and `sbx` is host-only, so its absence
here is the expected state — a red banner for it would hand somebody a fault they cannot clear and
hide, behind a false alarm, the one thing they wanted to know.

What is lost, in the user's terms: **nothing on skein's own report will tell you `sbx` is broken or
missing on your host.** If it is, `sbx` says so when you run it, and the surfaces that need it —
the fleet-lifecycle recipe below, and `bootstrap.sh` — print the exact line to run. What is not
lost is the check itself as an answer: `health` still reports `sbx` as *satisfied with a reason*,
saying that skein enters a box by its namespace rather than through `sbx`, so a reader who wonders
where it went is told.

**The deployment panel is gone, and with it the sentences saying where your skein runs.**
`skein doctor` printed a `deployment` line — `host-driven` or `in-fleet`, and one sentence on what
that meant for the file picker, the keyring and the ssh-agent — and `/api/health` carried the same
three fields (`label`, `implies`, `in_fleet`) so the cockpit could hide the fleet-rebuild button
where pressing it would destroy the fleet. There is one deployment, so there is nothing to report
and nothing to branch on.

**The rebuild button went with it, and it is not coming back on a flag.** Settings → Fleet used to
offer *Rebuild the fleet at these limits*, shown only when the server said skein was on a host. It
is now absent unconditionally, and the reason is not that a flag says in-fleet: `docs/architecture.md`
§7.5 puts fleet lifecycle **outside the fleet permanently**, because create and destroy both kill
skein — create because the sandbox does not exist yet, destroy because it will not afterwards — and
a resize is a destroy followed by a create.

What a person gets instead, in the same place on the same pane: a row saying applying those numbers
is a job for the host, and the `sbx` lines to run, rendered by `warden_client::Act::command` — the
same renderer the warden's approval prompt and `skein doctor` use, so what somebody is told to type
cannot drift from what the warden would run. `POST /api/fleet/resize` still exists and still
refuses with those lines, because a post can still arrive from a tab left open on an older build.

What is genuinely lost: **memory, CPUs and fleet disk can no longer be changed from the cockpit at
all.** They are fixed when the sandbox is created. The numbers are still saved and still describe
what the *next* sandbox gets; making that sandbox is a person's act on the host.

**Foreign sandbox display.** The board's rows for sandboxes skein did not create, and the `foreign:`
filter. That feature mitigated skein listing every sandbox on the host; the rewrite does not list
sandboxes, so the confusion cannot arise.

**Satisfied, and one thing survives it that is not the same thing.** The rows are gone from the
board's tick, and the server no longer returns sandboxes shaped as boxes — a `BoxView` with an empty
branch and no signals is what made them read as a fleet full of broken ones. What survives is a
different question, asked by a person: *what fleets are on this machine*, because somebody running
more than one needs to see them. `machine::sandboxes` answers it — a name, a run state, and whether
each is a skein fleet — and says of the run state that "stopped" and "I could not tell" are different,
as it does of "nothing else is here" and "sbx could not be asked". The old board keeps a `foreign:`
filter over it until the old board goes; the new one does not carry it.

**And the message that named one is gone too** (SKEIN-576). Opening a terminal on a name skein has
no placement for used to have three answers, not two: placed, absent, and *foreign* — a sandbox
`sbx ls` knew about that skein did not create. The foreign one said whose sandbox it was and how to
reach it anyway (`sbx exec -it <name> bash -l`), and how to let skein own it (`skein add`). That
question is about the HOST's machine and nothing inside the sandbox can answer it, so the arm is
gone rather than guessed at. In the user's terms: **a sandbox you made yourself now reads as "box
&lt;name&gt; does not exist"**, and the way to reach it is `sbx exec -it <name> bash -l` from the host,
typed rather than offered.

**`/api/pick-path` and every Browse button — removed, not replaced. Already done, not pending.**
The route is gone from `src/bin/skein-server/` (`grep -rc pick-path` → 0 in every file) and `src/cockpit.rs`
asserts its *absence* from the served page, so §5 no longer lists it as a capability to preserve —
this section is where it lives now. The native host picker needs a host process with display access,
which in-fleet skein cannot have. Browse existed mainly to pick a
local repository path, and repositories are remotes now, so its main job is gone with it. The
remaining fields, the shared-data folder and the SSH key path, first became text inputs with a
check that reported whether the path resolved. **Both fields are gone now, and so is the check.**
The shared-data folder went with SKEIN-535. The SSH key path went with SKEIN-947, because it named
a file on the host, and the check (`GET /api/path`) answered for the sandbox's filesystem, so
every answer was about the wrong machine. A warden-served picker was considered and rejected:
another warden endpoint for an affordance used twice in a fleet's life.

**The host ssh-agent path — the key file, not the agent.** An earlier revision of this section said
in-fleet skein has *no host ssh-agent*, and prescribed moving SSH remotes to the warden or to HTTPS
on that basis. That is work the move does not require. `sbx create` forwards the host's agent into
the sandbox, so `$SSH_AUTH_SOCK` inside the fleet **is** the host's agent and `ssh-add -l` lists the
host's keys — the forward is in the same place whether skein stands beside the sandbox or inside it
(`docs/delivery.md`, SKEIN-108). What does not travel is the key **file**: `~/.ssh/id_ed25519` is a
host path and the sandbox has its own `~`. So skein no longer takes a key path at all (SKEIN-947).
The Settings field, the `ssh_key` setting and `$SKEIN_SSH_KEY` are gone, because nothing in the
fleet could load what they named. Settings says instead: *skein uses your host's SSH agent — run
`ssh-add` on the host. Scoped boxes push over HTTPS instead.* **The parity requirement is that sentence
and the forwarded agent, not a replacement transport.**

**Transport reporting.** The first draft listed this as parity *and* deleted the transport. The
transport goes; the readout goes with it. This is recorded here because §12.2 of the first draft
claimed no user-visible feature hid in the deletion list, and this was the counter-example.

**Done, and here is what actually went** (SKEIN-573). `src/fleet-agent.py` is deleted, with its
client in `place`, its install and supervision in `fleet`, its `fleet_agent` and `fleet_agent_port`
settings, its `/api/fleet/transport` route, and the cockpit's `link` gauge — together with the
browser check that read that gauge (`tests/ui/smoke.mjs`), which asserted the row exists and names
`sbx exec`, and so could only have been repaired by putting the row back. `Place::bytes`, `attempt`
and `write` each had two implementations — the agent, then the spawn — and now have one;
`exec_sbx`, which existed only to bypass the agent, is gone with the thing it bypassed.

What a person loses: **the readout**, which said which way skein was calling the fleet and warned
when an agent was configured but not answering. There is nothing left for it to report. What they do
*not* lose, because both moved to `src/dockerd.rs` under `skein-server` rather than going with the
agent: the **Docker watchdog** (a container that kills `dockerd` would otherwise cost a rebuild of
the whole fleet) and **`Signal::MachinePressure`**, whose cgroup and `vmstat` counters are now read
directly rather than fetched over HTTP — which makes the signal cheaper, not poorer, since the reads
were always what produced it.

One capability is genuinely narrower and it is worth naming: a write into a box used to be able to
report an agent-side timeout as *"the command did not finish in time"* distinctly from a transport
failure, because the agent could tell "the script ran and is still running" from "I could not reach
you". With one path there is no such distinction to draw — a spawn that does not come back within
its deadline is reported as exactly that. Nothing is silently retried, which was the property the
distinction protected.

**The installer, the port, and the verb** (SKEIN-576). `skein fleet-serve` is deleted, with
`install_server` (a 1 MiB binary carried in over stdin), `server_binary` (the ELF chooser that
refused a Mach-O naming `unknown-linux-musl`), and `ensure_fleet_server` (the whole move: volume
checked, binary installed, doorway reloaded, port published). `bootstrap.sh` does all of that inside
the sandbox and its own header says so — *"the host holds one downloaded file"* (SKEIN-312). The
publishing goes too: `ensure_server_port`, `publish_forward` and `free_host_port`, which between
them tried the sandbox's own number, then one OS-assigned port, and prompted only once both had
failed.

**`ensure_fleet_door` stays**, and is not part of this. It is §9.4's squat guard, reopened from
`ensure_fleet` on every box start, and `bootstrap.sh` installs the doorway itself.

What a person loses, in order of how much they will notice it:

- **`skein fleet-serve`**, the verb. Nothing replaces it: a fleet is created through the warden and
  then runs `bootstrap.sh` inside itself.
- **`skein fleet-serve --stop`** is now **`skein cockpit-stop`**. The stopping was never the
  installer — it kills the server and leaves the doorway holding the port — so it needed a name of
  its own rather than a flag on a verb that has gone. Not a bare `stop`, which already means "stop a
  box".
- **Skein publishing the port at all.** It prints the line instead: `publish_cockpit_port` is an
  Operation (§2.4) whose `check` is three-valued and whose `recipe` is the `sbx ports … --publish`
  command, quoted exactly as it must be typed. In the fleet the check is always `unknown`, because
  `sbx` is host-only and *"cannot ask"* is not *"nothing forwards it"*. The operation names no
  doer, so nothing drives it and the recipe is what skein prints. The warden has had a `publish`
  doer since SKEIN-1130. Publishing opens a host port into the network namespace every box shares,
  which is why it stays a prompted act (§9.4): the warden performs it only after the person types
  the operation id at its terminal, so the person stays in the decision. The owner decided that a
  publish is a repair (SKEIN-1140): the create already publishes the port with `-p`, so the
  post-create line is gone, and the warden reads `sbx ports` before it asks. Nothing in skein
  observes a missing mapping, so the owner chose the trigger: every `skein-server` start asks the
  warden once, on its own thread (`ask_warden_to_publish_cockpit_port_at_start`), and the usual
  answer is `already`. The Operation itself is still not driven. This is `docs/delivery.md`'s
  rule at a second site: an unreachable doer does not fall back to running `sbx`, "because that
  fallback would be taken on exactly the day something was wrong".
- **The two-candidate retry.** A publish that does not settle is a person's to notice now. What it
  bought was a second chance at a mapping skein could not withdraw; what it cost was a second
  permanent mapping on every failure.

**§9.4's guard did not go with the publisher — it went with the advice, and that is the part worth
reading twice.** `ensure_fleet_server` refused to publish onto a port the doorway did not hold,
judged by the doorway's own stamp and never by a TCP connect, because a squatter accepts exactly as
a doorway does and a mapping handed to one has given away the browser's token before anyone could
take it back. Deleting the publisher deleted that refusal, and the person who now types the command
is acting on what skein told them — so a guard that is fooled no longer publishes to a squatter
itself, it *advises somebody else to*. `cockpit_port_advice` is where it lives now, and
`ensure_fleet` reports through it: on a fresh fleet it prints either the recipe or the §9.4 refusal,
and never the recipe when the stamp says the doorway is not there.

Of the fourteen tests `tests/fleet_move.rs` held before `7b39014`, **two go and twelve stay**. The
two are the stdin
carrier's own: a binary replaced while the old one is still executing (`ETXTBSY`, which is a
property of writing onto a live ELF from outside), and the cross-build refusal. A third was two
tests welded into one body — the install-then-start-then-publish ordering, which only existed
because one host-side function did all three, and the fd-3 handover, which was never about the
installer and survives as `the_server_behind_the_door_inherits_the_doorways_socket`. The rest keep
their properties and change their drivers: an upgrade reloads the doorway rather than restarting it
(now driven by `reload_server`, as `bootstrap.sh` drives it), and the squatter is not mistaken for
the door (now `cockpit_port_advice`).

**Creating a fleet stops being a side effect and becomes an act** (SKEIN-576). `ensure_fleet` no
longer creates: it ran on every box start, and creating a fleet as a consequence of launching a box
was never something a person asked for. In-fleet the branch was unreachable anyway — `ensure_fleet`
asks about the fleet this process is *inside*, which answers itself — so the code that appeared to
handle "the fleet is missing" had not run in that deployment at all.

What a person gains: **the cockpit's create works from inside the fleet**. It used to refuse with
the host lines, on the reading that §7.5 forbids lifecycle in the fleet; §7.5 is about where the
*doer* runs, and the warden is on the host with the capability. So the request goes to the warden
over `http` (§2.3 already lists it as a Source), the warden approves and performs on the host, and
`fleet::request_fleet_create` carries the attempt lease that stops two presses becoming two fleets.

What a person loses: **a box start no longer creates a missing fleet for them.** It now refuses,
naming the pane that does it. That is the intended trade — the alternative is a privileged, minutes-
long, machine-shaped act happening because somebody typed `skein start`.

What does NOT change: with no warden reachable this refuses and prints the `sbx create` line. It is
the same `Operation` shape as the cockpit's port, and the only difference is that this one has a
doer (`Doer::Warden`) — which is what makes the difference between them data rather than two
spellings of one decision.

**You can no longer size a fleet from the cockpit** (SKEIN-627). There was a dialog for it — memory,
CPUs and disk, each with what the machine had beside it, on the way to your first box — and it is
deleted, on the same argument as the rebuild button one entry above. `bootstrap.sh` runs inside the
sandbox, so the sandbox is made before skein is, and skein cannot report its own fleet as missing:
`fleet::fleet_exists` answers `Some(true)` for the fleet it is standing in and `None` for any other
name, so the `exists === false` the dialog opened on was a state nothing could produce. Nobody ever
met this screen.

What that costs is real even so, and it is this: **the three numbers are now chosen for you, once,
by whoever ran the create — and sbx fixes all three permanently.** Changing them afterwards means
destroying the sandbox and making it again, which is the entry above, on the host. The place to get
them right is the `sbx create` line, which `skein doctor` prints for this installation.

What is not lost: `POST /api/fleet/create` and `fleet::request_fleet_create` both stay, warden and
attempt lease intact. Creating a *differently-named* second fleet was never the impossible one, and
this removes the sizing surface rather than the route.

**Every rule the copy keeps now has a test.** The carrying machinery had thorough ones — ignored
files, the size-not-names filter, the three symlink rules, the bundle's own branch — and the two
rules *around* it had none, though both are in the list of things learned the hard way. A resize that
loses a login, or a Docker volume it could not ask about, looks exactly like one that worked.
`tests/resize_rules.rs` asserts both: the refusal on "could not ask" leaves the sandbox undestroyed,
and the login is read out of the sandbox **before** the destroy rather than after, when there is
nothing left to read.

**Resize is a root byte copy, and the earlier entry here described an abandoned mechanism.** It
`tar`s the whole box tree out and back, which is why it demands 1.2× the box size free first. The
bundle-and-patches reconstruction this page previously demanded is *not* what runs — it has no
production caller, and the comment beside it says the reconstruction "is slower, less faithful, and
it is where the fragility lives". Nothing here is removed; the requirement is that resize keeps
carrying every box's work, by whatever mechanism, with the symlink and ignored-file rules in
`docs/delivery.md` §5 intact.

**The shared toolchain stops being shared.** `share_paths` bound `~/.cargo`, `~/.rustup` and
`~/.npm` read-write from the sandbox into every box, so one box's `cargo install` reached all of
them and the download cache warmed them all. SKEIN-1350 removed it: a box keeps its own, and the
boxes of one repo share a download cache of that repo's (`docs/decisions/repos-are-the-trust-boundary.md`),
so the warming survives within a repo and stops at its edge. **The speed across repos is the
cost**, and the `sudo` shim's own text currently tells users to rely on it.

`~/.local` is already the per-box overlay half of that answer (SKEIN-963): shared lower layer,
tmpfs upper, so a box's `pip install --user` no longer reaches any other box and no longer survives
its own restart. Whatever the rewrite does here must keep both halves of what that bought — a box
still seeing every tool installed outside it, and no box deciding what another box executes.

**Everything that travels with the diff pane.** Not just a pane: the `d` shortcut, one of the six
voice verbs ("show me the diff"), the palette's per-box `Diff:` entries, the refresh and "Send N"
controls, and the diff tab as an attachment drop target.

**The change view needs machinery that does not exist.** The module notes mapped changed files to
modules and contract signals are *file*-scoped — but per-module line counts, the NEW/CHANGED/SHRANK
classification and "12 call sites" are three new things. "No new machinery" was too strong.

**The diff pane and its inline comment composer — replaced, not ported.** Stated by the owner:
diffs do not matter today, because agentic coding is good enough at writing code that line-by-line
reading is rarely where the value is. What matters is **the shape of a change — which modules, how
the design decomposes, drill-down to code when warranted** — and mostly the code is not read at all.
If the text is wanted, GitHub has it.

So skein does not compete on diff rendering. Architecture §11.1 replaces this surface with a change
view built on two things that already exist: standing module notes and contract signals, both
reframed as signals whose subject is a module. **Commenting back to an agent is not lost** — it is an
Act against a box, which the terminal already is.

**The review pane's reading view, and the line notes drafted on it — gone, on the same argument
one paragraph up (CKP-7).** The review pane had its own diff surface: `↵` opened a pull
request's change in skein, `j`/`k` walked it by hunk, `]`/`[` by file, and `c` drafted a comment on
the focused line, posted WITH the verdict under GitHub's review semantics. It is deleted. The row is
the surface now — `↵` opens the row, the verdicts are chips in its body, and the change itself is
read on GitHub.

What is lost is **drafting a line note inside skein**. That is the whole of it, and it is the cost
worth stating plainly: a reader who wants to say "this line, here" now says it on GitHub. What is
NOT lost, and is easy to conflate with it: the server still accepts line comments on
`/review/:n/act` and `prq::submit_review_with_comments` still posts them, so the capability exists,
without a cockpit surface that drafts
against a diff. The keys the surface owned (`c`, `r`, `]`, `[`) stay in the REVIEW table because
being there is what stops them reaching the fleet map behind the pane; what they should answer was
settled by SKEIN-568 (`12824652`): each refuses with a toast naming where the thing it addressed
went — `c` and `r` name the chip that now does what they used to (`comment…`, `request changes…`,
the exact labels `revVerdictHtml` writes), and `]`/`[` name the key that reaches the diff now that
nothing in the pane is file-shaped (`g h` opens the change on GitHub). `tests/ui/review.mjs`
asserts all four toasts.

**The transcript tab — not ported until asked for.** Never opened, and a reader with no loop attached
to it. Kept on this page so its removal stays a decision.

**The CLI stays standalone — settled, and no longer a removal.** Architecture §14.1 keeps it driving
the library directly, because as a client it was inverted against the code (the server spawns it) and
circular against first run needing a terminal before any server exists. The problem the client idea
was solving is handled by a lock on declared state instead.

**The `~/.skein` mount split.** `apiauth.rs`'s module note records that the API token is safe *because*
`~/.skein/repos` and `~/.skein/boxes` are bind-mounted into boxes while `~/.skein` itself is not —
"checked, not assumed". A durable volume mounted whole into the fleet puts `credentials/`,
`api-token`, `github-pats/` and `tokens/` inside every box's reach on the shared uid. The volume's
privileged subtrees must stay outside every box's mount view — as an **inversion derived per box**
(tmpfs the state root, bind back what this box needs), not a list of things to hide
(architecture §9.5.2). And the mount nothing currently covers is `~/.skein/repos`, which carries
every repo's store and the host's own checkouts.

**Foreign-sandbox *display* goes; the *state* does not.** The `foreign:` filter is removed above, but
the architecture keeps `declared = deleted` as a first-class cell — a half-completed destroy is still
a thing skein must recognise and clean up. Only the board rows go.

**Pointing a repo at a store you already have is CLI-only; the cockpit field is gone** (SKEIN-535).
Both boards offered one — `/`'s "Advanced — shared data folder" disclosure and `/v2`'s bare
"Shared-data folder" input — and both sent it as `store` on `POST /api/repos`. `add_repo` takes that
string as a host path and uses it as one: `kit::ensure_store` scaffolds a whole `.claude` tree
(`README.md`, `mailbox/`, `skein/bin/`, `telemetry/`, a dozen more) wherever it points, and its only
guard is that the path is absolute. So the field wrote that tree anywhere on the host — reproduced
against a running server, not reasoned. It is authenticated, but the fleet API token is printed into
every cockpit URL, which makes it a privilege question rather than an open door.

The route refuses `store` outright rather than bounding it, and `$SKEIN_HOME` is the wrong bound:
`fleet::volume_exposure` already declines to *mount* a store under `$SKEIN_HOME` unless it is
under `repos/` or `boxes/`, so a bounded route would have registered repos whose boxes silently come
up with no store (SKEIN-943). `add_repo` asks that same predicate of the store it makes, before it
writes anything (`src/repos/add.rs`, `store_refusal`). Refused rather than ignored, too — serde drops an unknown field, so
deleting it from `AddRepoReq` would have let a request naming a store succeed while quietly getting
skein's own.

What is lost, in the user's terms: **adopting an existing store is no longer something you can do
from a browser.** For a while the CLI kept it, as `skein add <git-url> --store <path>`, and both
dialogs printed that command where the field used to be. The owner's product review then dropped
`--store` too (2026-11-24, A1; rebuild plan 2.10, SKEIN-1607): `skein add --store` is refused with
the reason, both dialogs say only that skein scaffolds the store, and **a repo's store is always
skein's own**. A repo registered with a store elsewhere before that keeps it: everything that
mounts a store reads `Repo::store`, so only the way to make a new one went.

**Two smaller things go with it, listed so neither is read as an oversight.** `/v2` no longer probes
a typed path at all: `GET /api/path` answered the shared-data folder field and only that one there —
the source field is a remote and was deliberately never wired (SKEIN-806) — so `resolves` and
`checkLater` went with the field that was their only caller. `/` kept probing, on the SSH key path,
until SKEIN-947 found that skein cannot read that path from the fleet, and removed the field and
the route. And the two element ids the field owned, `ar-store` and `ar-store-note`, are why the id
count at the top of this document moved from 158 to 156. SKEIN-947 then took `set-sshkey` and
`set-sshkey-note` and added `set-sshagent`, which is 157 to 156.

**The "no review — read again" control is gone, and a stack can no longer name a step that was
read without one** (SKEIN-660, and it was SKEIN-371's). The row control, its "skein read this commit
and no review came back" tooltip, and the stack's "N read but with no review" shortfall all rested on
one page function, `revNoReviewCameBack`, whose only evidence was a summary field named
`critique_because`. No server has sent that field since the drafted review moved to GitHub — `Known`
is a `Summary` and a `stale` flag, and neither names it (`src/review/summary.rs`) — so the branch
answered false on every real payload and the three surfaces were unreachable. What is lost is stated
rather than hidden: **read is now read**, and nothing on the wire separates a step whose review came
back from one whose review was bought and failed, or from one nobody ever asked to review. SKEIN-371
was a real complaint — ten steps of a twenty-step stack counted as read with no review, no retry
offered on any of them — and that failure mode still exists; the page simply cannot report it. It
comes back only if the server says it again first, as a field on `Summary`.

### 7.1 The walk against `/v2`

`/v2` ships beside `/` (`src/web/v2.html`, routed in `src/bin/skein-server/main.rs`), and this is the
record of walking every entry above against it. **It is a record, not a verdict**: the cutover
happens when every row reads *holds*, and today it does not.

Three verdicts, and the middle one is the load-bearing one:

- **holds** — the removal is true at `/v2`, by construction rather than by intention.
- **not yet asked** — the surface the entry is about does not exist at `/v2` yet. This is not a pass.
  Each of these is a reason the cutover is not due, and listing them is what stops "90% ported and
  cut over", which `docs/delivery.md` names as worse than 60% ported and not.
- **not a surface question** — the entry is about the fleet or the host, and `/` and `/v2` are
  equally affected by it. Recorded so nobody reads its absence as an oversight.

| §7 entry | at `/v2` | how it is known |
|---|---|---|
| Adopt-in-place is removed, and nothing replaced it | **holds** | it was a surface question after all, and this row said it was not: both boards invited a path and both have stopped. `/v2`'s setup hint asserted "a local path is a valid git remote, so it works" and its source field was wired to the path resolver, which answered a typed directory with a green `found: folder` while the server refused that same source on submit. The hint now reads "The repo's git URL"; the probe is gone from the source field (SKEIN-588, SKEIN-806) — and gone from `/v2` altogether, since the store field it was kept for went with SKEIN-535 |
| Pointing a repo at a store you already have is gone | **holds** | the field is gone from both boards and neither sends `store`; `src/cockpit.rs`'s setup test asserts `/v2` does not, and `tests/ui/onboarding.mjs` asserts `/` has no `#ar-store` and no `skein add --store`. The route refuses the field, and the CLI refuses the flag (`tests/server/requests.rs`, `a_store_is_refused_over_http_and_from_the_cli_and_nothing_is_written`) |
| Foreign sandbox display | **holds** | `/v2` reads `/api/queue`, whose rows are boxes, pull requests and setup faults (`queue::Source`). There is no sandbox row and no `foreign:` term in the page |
| `/api/pick-path` and Browse | **holds, and gone from `/` too** | no path is picked, and none is probed any more. `GET /api/path` is deleted (SKEIN-947): it answered for the sandbox's filesystem, and the last field it served, the SSH key path, named a file on the host. `/v2` lost its path field with SKEIN-535 and `/` lost its own with SKEIN-947, and one test asserts that neither board asks. `pick-path` is not referenced by either page, and one test asserts that of both. SKEIN-106 moved `/`'s three Browse buttons to the same typed path and deleted the route, the handler and `health::pick_path` — it popped the *host's* native dialog, which needs a display the in-fleet skein does not have, and it was already unusable over Tailscale where the advice was "keep typing" |
| The host ssh-agent path | not a surface question | a credential path, not a screen |
| Transport reporting | **holds** | nothing in `/v2` reads a transport field; there is no readout to port |
| Every copy rule has a test | not a surface question | `tests/resize_rules.rs`, unchanged by either board |
| Resize is a root byte copy | not yet asked | `/v2` has no fleet-resize surface yet |
| The shared toolchain stops being shared | not a surface question | a mount policy |
| Everything that travels with the diff pane | **holds** | `/v2` has no diff pane, no `d` shortcut, no `Diff:` palette entry, and no attachment target. It was not ported and will not be |
| The change view needs machinery that does not exist | **withdrawn** | the machinery was built and `/v2` rendered it, and the owner's product review removed it with the module notes (§7, SKEIN-1607): `/v2`'s pane is the box's terminal only |
| The diff pane and its comment composer | **holds** | commenting back to an agent is an Act against a box, and the box's terminal at `/v2` is one |
| The transcript tab | **holds** | not ported, deliberately; kept in §7 so its removal stays a decision |
| The CLI stays standalone | not a surface question | settled in architecture §14.1 |
| The `~/.skein` mount split | not a surface question | a mount inversion, per box |
| Foreign-sandbox *display* goes, the *state* does not | **holds** | `declared = deleted` is fleet state; `/v2` renders no sandbox rows either way |

**What `/v2` is today**: the queue, the three states said in words (`cockpit/src/tone.mjs`), a
box's terminal, and setting up — add a repository,
make a box (§11's fifth job, *one action, no configuration exercise*). **What it is not**: the fleet
controls, and a settings screen — deliberately, since rendering every field of `Config` is one
of the things this board is a reaction to. What is left reads *not yet asked* above,
and each is one item's worth of work rather than a question anybody still has to answer.

**The box is made as an Act**, which is what that machinery was for: the answer is an id, the work
outlives the page, and closing the tab loses nothing. A surface that treated the create as a POST
returning a result would report a box that was never started.

**The cutover is a separate change**, and reversible: `/` is untouched, the route is one line, and
switching them is editing which constant `index` serves. Nothing in this section is done by that
edit, which is the point of writing it down before making it.

---

## 8. Known gaps in this audit

Stated so the next reader knows what has not been checked, rather than inferring completeness.
**Last re-audited 22 August 2026**, on `in-fleet`, independently of the documents — from the code —
and the results are recorded where they belong rather than here: the four counts above now reproduce
and are checked by `tests/parity_numbers.rs`; §7.1's `/v2` table was walked row by row and every row
still holds; and the cockpit's browser suites, which had gone unrun for 160 commits, pass and
are run by `cargo test` (SKEIN-113). What that pass found is in SKEIN-110 through SKEIN-117.


- The 265 JavaScript functions were sampled, not enumerated one by one. This is the largest
  remaining hole and the only honest way to close it is to walk them.
- Settings controls were counted from the UI. That there are more controls than `Config` has fields is
  explained, not outstanding: repo and connection settings are not `Config` at all.
- **Two rounds of this document invented capabilities.** Treat any entry with no file reference
  beside it as unverified until someone greps for it.
- **The git-scope boundary was a property of the token, not of the box — and SKEIN-548 makes it a
  property of the box for the git/gh path.** It IS on the list the rewrite must preserve now, because
  it is now true: a scoped box reaches GitHub direct, presents the token skein placed, and GitHub
  enforces it. Measured from inside a live box on 2026-09-06/07/11 and again 2026-09-15: the sandbox
  routes HTTP through a credential-injecting proxy, so a request LEFT ON THE PROXY carrying no
  Authorization header, or a deliberately invalid one, is answered as the account, while the same
  request sent DIRECT is refused. So a box left on the proxy does not need its own credential to
  reach GitHub — which is exactly why `src/box-session.sh` puts the GitHub hosts in `NO_PROXY` for
  every box, and `src/github.rs::call` passes `--noproxy` for the host's own calls. With that, the
  per-repo tokens, `git-credential-skein` and the ssh-agent bind govern a
  credential the box's normal tools DO use to reach GitHub. The reproduction is unchanged and is the
  reason the routing exists:

  Re-derive it rather than trusting this paragraph. **The invalid token is the load-bearing half**,
  because a `200` from a credential that cannot possibly be valid is what proves the answer came
  from the proxy and not from you — a request with no header at all is consistent with a client
  quietly finding a credential of its own:

  ```sh
  curl -s -o /dev/null -w '%{http_code}\n' https://api.github.com/user                # 200
  curl -s -o /dev/null -w '%{http_code}\n' \
    -H 'Authorization: Bearer skein-test-not-a-real-token' https://api.github.com/user            # 200
  curl -s --noproxy '*' -o /dev/null -w '%{http_code}\n' https://api.github.com/user  # 401
  ```

  **Those are three findings, not one, and the difference matters.** The first says the proxy
  *supplies* a credential where the request had none. The second says it *overrides* the one the
  request did carry — a strictly stronger statement, and the reason no amount of care about what a
  box sends can help. The third says **direct egress is real and is not credential-injected**: a
  request that leaves a box with the proxy bypassed arrives at GitHub as an anonymous client and is
  refused there. So the proxy is not a chokepoint either, and "enforce the boundary at the proxy" is
  not available as a fix — a process in a box can simply decline to use it.

  **And the reach is a count, not a sample.** On 2026-09-11, from inside a box, sending no
  credential whatsoever: 227 private repositories listed by `/user/repos?visibility=private`, 462
  repositories in total, and of the 227 private ones **223 answer `permissions.push` true and 211
  answer `permissions.admin` true**. An earlier note recorded `admin false` beside this finding,
  which was one sampled repository and is the minority case — read, write and administrative reach
  over most of an account is the honest statement.

  The README's claim that the boundary "is real" is now true for the git/gh path, because skein
  stopped depending on the proxy for it: a scoped box takes the direct route the third command
  exercises (`--noproxy`), so its tools present the box's own token and GitHub is the authority. The
  boundary reproduces from inside a box: a scoped box's `git ls-remote` (or the `curl --noproxy '*'`
  above) against a private repo it holds no token for comes back `401`, where the same request on the
  proxy returns refs. **What is still substrate behaviour, not skein's to close**, is a process that
  deliberately routes back through the proxy or out to the host ssh-agent gateway (`github.com:22`
  and `SSH_AUTH_SOCK_GATEWAY=gateway.docker.internal:3129` are both reachable direct — SKEIN-929); a firewall-grade boundary is
  the sandbox's egress policy (SKEIN-926), which `src/health/reach.rs` reports as a reachability line and
  the git shim as a `sbx policy allow network` hint when GitHub is blocked outright. SKEIN-548,
  closed for the git/gh path. `tests/github_reach_live.rs` reproduces the boundary against a real
  fleet; it is `#[ignore]` because the sbx proxy is not reproducible under bwrap.

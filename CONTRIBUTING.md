# Contributing to skein

Most of what is unusual about this repository is written down already, and this page is mostly a
map to it rather than a second copy. The two things worth reading before anything else are
["Before you change anything"](#before-you-change-anything) below, which is the working discipline,
and [`ARCHITECTURE.md`](ARCHITECTURE.md), which is a signpost to the four design documents.
[`CLAUDE.md`](CLAUDE.md) is the same guidance addressed to an agent, and it points back here.

One rule governs everything below, and it is the one to internalise:

> **Derive, do not assert.** Where a claim is about the code, cite the file and line or give the
> command — never paraphrase from memory. Prose that *summarises* code drifts; a claim that
> *counts* something reproduces.

That applies to a pull request description, a code comment and a commit message alike. It is not a
style preference: `tools/prose-check.py` is a build gate that fails when the prose names a symbol
the code does not have, and it exists because one review cut left nine live references to deleted
machinery, two of them in the acceptance gate of the day (a parity document, since retired with the
old page) for as long as nobody looked.

**Name a struct field as `Type::field`, `Repo::work`, never as `repo.work`.** The gate reads a name
through `::` and stops at a `.`, so `repo.work` is never looked up at all, and that is the form
both of the stale field claims it once missed took (SKEIN-816). Written with `::`, the field's
name is checked like any other symbol: a field gone from the whole tree is a finding. Know the
limit: the module rule skips a qualifier that is a type rather than a module, so a field that
merely moved to another type still passes, and a one-word field such as `work` is not shaped like
a symbol to the gate at all. The convention makes the name findable and checkable where it can be;
it does not make a sentence about a field true.

## Be honest with yourself about what you can run

skein drives a **fleet of sandboxes**: `sbx` (Docker Sandboxes) makes one microVM, and skein runs a
`bwrap` namespace per box inside it. Setting that up is the README's "Getting started", it fixes
memory, CPUs and disk for the life of the sandbox, and most people who want to fix a bug here will
not have one and should not need one.

**You do not need a fleet to contribute.** The whole test suite runs on an ordinary Linux or macOS
checkout with a Rust toolchain and node, against fixtures and recording fakes. When this page was
written it was 1,221 tests across 37 binaries, all green, on a machine with **no `sbx` on `PATH`
at all** — so the claim is not that the fleet paths are skipped politely, it is that they are
covered without one. What you *cannot* do without a fleet is watch a real box come up, and the
suite is candid about which checks that costs you rather than pretending otherwise:

* **On anything that is not Linux, the tests in `GATED` do not run.** They drive the shell scripts skein
  installs *into* a box — `readlink -f`, `sort -z`, `/proc/<pid>/stat` — and each of those
  spellings is the correct one where the script actually runs. The set is declared in
  `tests/platform_gates.rs` as `GATED`, with a reason per entry, and
  `every_platform_gated_test_is_declared_with_its_reason` fails the build if a test gets gated
  without being written down. Count them yourself rather than trusting this sentence:

  ```sh
  python3 - <<'EOF'
  import re
  s = open('tests/platform_gates.rs').read()
  body = re.search(r'const GATED: &\[\(&str, &str\)\] = &\[(.*?)\n\];', s, re.S).group(1)
  print(len(re.findall(r'\(\s*\n\s*"([a-z0-9_]+)"', body)))
  EOF
  ```

* **Without `bwrap`, the isolation cover is proved by nothing.** `tests/isolation_bwrap/` runs a
  real namespace and reads the paths back; where it cannot make one it skips with a message. That
  skip is right on a laptop and wrong in CI, which is why the workflow builds a pinned bubblewrap, turns
  `kernel.apparmor_restrict_unprivileged_userns` off, and then *proves* it with
  `bwrap --dev-bind / / -- /bin/true` as its own step. Installing it was not enough on its own and
  believing it was cost 27 days of red master. The pin is 0.10 or newer because the launcher's
  `~/.local` overlay needs it, and a step proves that too (SKEIN-1217).

* **Without Playwright's chromium, the browser tier does not open a page.** See below.

## Setting up

```sh
cargo build --release --workspace
```

`--workspace` and not a bare `cargo build`: the workspace's second crate is `warden/`, which
produces `skein-warden`, and the fleet cannot be created or resized without it. The warden is a
separate crate deliberately — architecture §10 gives it an empty depends-on column, because it
exists to authorise the privileged operations skein is not trusted to authorise for itself, and a
shared library would be a shared blast radius.

Then the submodule, if you did not clone with `--recursive`:

```sh
git submodule update --init      # upstream/sync — a few MB, and `submodule-check` requires it
```

`upstream/sync` is the gateway repo, and two library tests hold the vendored copies in
`src/store/sync/` against upstream's originals — which is the entire reason vendoring is safe to do
here. Without the checkout both tests return early, and **a skipped test passes**: in this fleet the
submodule was never initialised, so `cargo test --lib` read 1051 passed / 0 failed while those two
guards compared nothing at all, on every run, for as long as anyone had been running them
(SKEIN-826). The `submodule-check` gate is why that cannot recur quietly — it fails with this
command in its message.

**Contrast it with the download below, which is the honest version of the same trade.** The browser
tier's skip is right: 150 MB is not a reasonable build dependency, so the suites announce themselves
as skipped and CI installs the browser instead. A few MB of markdown is not that, so there is no
version of this one worth skipping — which is what makes it a gate rather than a notice.

The browser tier needs a one-time download:

```sh
cd tests/ui && npm run setup     # npm install, then playwright's chromium (~150 MB, cached)
```

Skip it and `cargo test` still passes — it reports that the browser suites were skipped and names
the command that installs them. That is deliberate: a 150 MB download is not a reasonable build
dependency for somebody fixing a typo. **CI is not somebody fixing a typo**, and the workflow now
installs it, so the tier that opens a page runs there whether or not you ran it here. It did not
until SKEIN-567, and every green run before that had skipped all six.

### Check which history your clone is on, before you push anything

```sh
git merge-base HEAD origin/master     # prints a sha, or exits 1 with nothing
```

**Empty means your clone is not a clone of this repository, whatever its remote says.** Going
public re-rooted the history to strip a prior client's identifiers, so a clone taken before that
shares no commit with `origin/master` at all — not an old one, none. `git status` still calls that
"diverged", `git log` still looks like skein, and the remote is still configured, so nothing in the
normal workflow tells you. A `git push --force origin master` from such a clone puts every stripped
identifier back on a public repository, and a push cannot be unseen.

It cost a real scare (SKEIN-620): a `git pull --ff-only` reported "797 and 887 different commits",
which reads as a bad merge and is in fact two unrelated histories. If the command above prints
nothing, do not push, do not merge, and do not try to reconcile the two — take a fresh clone and
move your work across by patch.

## Running the tests

**Run this, not `cargo test`:**

```sh
cargo test --all --no-fail-fast
```

`--no-fail-fast` is load-bearing, because **`cargo test` stops at the first test *binary* that
fails**, and every `tests/*.rs` is a binary of its own. `tests/browser_suites.rs` sorts near the
front of them — fifth of 36 at `139bc75` (`ls tests/*.rs | sort | grep -n browser_suites`, and
`ls tests/*.rs | wc -l`) — so a single red browser suite means the report says nothing whatever
about the thirty-one after it. That is not hypothetical: master was pushed red at `d5d0e95` on a local run that stopped inside
`browser_suites`, hiding a second broken gate that CI — fail-fast too, at the time — then found
while still not reaching a third. One run that reports everything beats two that each report the
first thing, which is the argument for the flag in both places: CI passes it now as well.

This line used to begin `env -u SKEIN_IN_FLEET`, and the prefix is gone rather than optional
(SKEIN-643). That variable is set inside every skein box and once chose between two deployments,
but SKEIN-521 deleted the one it chose against and nothing has read it since — so unsetting it
changed nothing, while teaching everybody who ran this command that the tests branch on where they
are running.

There is a second hazard worth knowing before you write a test that starts a server: **pin
`$SKEIN_FLEET_ROOT` as well as `$SKEIN_HOME`.** `util::fleet_root` falls back to `/boxes` when
the first is unset, and on a machine that is running skein that is a *real* fleet. Suites that
pinned only `$SKEIN_HOME` read placement records and gitgate requests out of whoever's fleet
happened to be running — see the note in `tests/ui/README.md`.

**The `$SKEIN_HOME` half of that is now enforced, and it is not only about servers.**
`config::skein_home` panics rather than answering a test that has not pinned it. The marker is an
environment variable — `.cargo/config.toml` puts `SKEIN_TEST=1` in the `[env]` table, so every
`cargo test` run from this tree carries it — and deliberately not `cfg!(test)`, which is false
inside the library when it is linked into a `tests/*.rs` binary and would therefore be absent from
the suites that drive the most machinery (`util::TEST_MARKER` says this at more length;
`tests/harness.rs` asserts the marker actually arrives). It exists because a unit test with no
server anywhere in it wrote `boxes/box-route/resume.log` into the owner's live `~/.skein`, beside
the state of sixteen real boxes, and no search could have found it: that test pinned *neither*
variable, so it matched no grep for either (SKEIN-626). Forty tests across thirteen modules and
three integration binaries were resting on the fallback when the guard went in.

**`$SKEIN_FLEET_ROOT` is now guarded the same way, and this paragraph used to say the opposite.**
It read that a guard here would fail ~29 readers who interpolate the root into a string they never
act on, for a hazard none of them has, and that "nothing will stop you". Something stops you now.
The premise did not survive being measured: the readers that never act on the string cost one line
each to pin — `src/fleet/` already pinned the variable in dozens of places — while the ones that DO act
on it were found by damage, six times, one at a time. Five tests installed uncommitted code onto
the owner's live fleet (SKEIN-530); `tests/server.rs` spawned a real `skein-server` whose
`heal_fleet` rewrote `/boxes/.skein/box-session.sh`, the launcher every real box starts through,
on every `cargo test --all` (SKEIN-685); and one unit test that only READ passed or failed on how
full the machine's disk was, with a message that sent the reader to `health.rs` to find a bug that
was not there (SKEIN-690). A pin that is only recommended is a pin that is sometimes missing, and a
missing pin matches no grep — the defect is the absence. `util::fleet_root` refuses an unpinned test
process now, exactly as `config::skein_home` does, and it names both variables when it does.

The predicate the two guards share — `util::in_test` and `util::TEST_MARKER` — lives in `util`
rather than in `config`, where it was written: `fleet_root` is in `util`, `config` depends on `util`
and not the reverse, and the alternative was a second copy of `cfg!(test) || env::var_os(..)`
(SKEIN-690).

### The cockpit's own suites

The cockpit's suites live in `tests/ui/`, in two tiers, and `tests/browser_suites.rs` is what
invokes them from `cargo test`:

| tier | the list | needs | what it is for |
|---|---|---|---|
| node | `NODE_SUITES` | node only | the suites' own harness, and server behaviour no page can drive |
| browser | `BROWSER_SUITES` | chromium | a real page, asserting what is **visible** |

Neither tier's size is written here, and that is deliberate. The lists are the fact;
`every_suite_in_the_directory_is_in_one_of_the_lists` keeps them level with what is on disk. A
tally copied into prose is checked by nothing, so it goes stale in silence — three of them did,
here and in `tests/browser_suites.rs`, while every build stayed green (SKEIN-613, SKEIN-656).

Both lists are constants at the top of `tests/browser_suites.rs`, and
`every_suite_in_the_directory_is_in_one_of_the_lists` fails if a suite is in neither — an unlisted
suite is one nothing runs. Run one on its own to read all of its output:

```sh
node tests/ui/smoke.mjs
```

The browser tier exists because the other tiers are structurally blind to a class of defect: the
Files tab once shipped with every folder rendered and then hidden by an unrelated CSS rule. The API
returned them perfectly and you could not click them. Unit tests, `tests/server.rs` and clippy were
all green. So a check added there asserts what a person can **see**, never what merely exists in
the DOM — that is what `mustSee()` is for. `tests/ui/README.md` is worth reading in full before you
add one.

## The gates

**There is one gate list and it is `tools/gates.sh`.** It takes a worktree path, so a box carrying
several of them can run the gates for one without standing in it:

```sh
tools/gates.sh                  # every gate, against the repository this script is in
tools/gates.sh /path/to/tree    # every gate, against that worktree
tools/gates.sh --list           # the list, and the command each gate runs
tools/gates.sh run prose-check  # one gate, exiting its status — what CI calls
```

It stamps its verdict with the HEAD it read **before** the first gate, and if HEAD moved or the
working tree changed while it ran it prints both values and refuses to give a verdict at all
(SKEIN-784). That is neither a pass nor a failure and it exits `3` to say so: results that describe
a tree you are no longer on must not be quoted as evidence for a commit, which is what the footer
gets used for.

`.github/workflows/ci.yml` invokes those same gates, one step per gate, as `tools/gates.sh run
<name>` — so that a red X in the UI still names the gate that failed while the command it runs is
written down only once. The gates are spread over five jobs that run side by side — `check` (every
gate that reads the tree rather than running it), `test` (`submodule-check` and the suite),
`alone` (`alone-check`, every lib test in a process of its own),
`citation` (`citation-check`) and `coverage`, whose `noskip-check` step judges the log of that job's
own run of the suite rather than running it again (SKEIN-1273) — because one job running them in turn
took thirty minutes a push (SKEIN-1228); each gate is still one step in one job, so a red X still
names it. Eleven of the workflow's `- run:` steps are not gates. None is in the `test` job, in `alone` or in
`coverage`: all three set up their machine with one composite action, `.github/actions/suite-machine`,
so that a skip means the same in each — it installs tmux and node and Playwright's chromium, builds
the bubblewrap release pinned there by its checksum (the runner's own is too old to overlay
`~/.local`, SKEIN-1217), proves bwrap actually works, and proves it is that release and that it
overlays; `try.yml` uses it too (SKEIN-1904). Two are in `check`: one runs gitleaks — a release
pinned by its checksum, with `.gitleaks.toml` as its allow-list, and not a gate only because a
contributor's machine has no gitleaks — and one refuses a `.ci-try.toml`, below under "Trying one
test on CI". One in `citation` deepens the clone for the step after
it. Four are the `plugin` job: one reads the Claude Code release from `src/claude-code.version`,
the one pin the fleet's rollout reads too (SKEIN-1380), one reads the TypeScript release from
`src/typescript.version`, the one the fleet checks every claude version with (SKEIN-1396), one
installs both, and one runs `tools/plugin-check.sh`, which checks skein's box plugin and its hooks module
with that build — not a gate for the reason gitleaks is not (docs/decisions/skein-is-a-mod.md). Two
are the `msrv` job, which reads `rust-version` out of `Cargo.toml` and builds every
target at it, and two more are the `coverage` job's measurements, which hold line coverage at a
floor — both under
"Releases, and what CI covers" below. The step that reports
what the run skipped used to be an eighth — advisory, and therefore never acted on, which is what
made `noskip-check` a gate instead (SKEIN-558, SKEIN-881). **The rest are gates that can fail your
change**, and they are every gate `tools/gates.sh` holds. Both numbers below are checked by
`gate-list-check`, so neither can go stale the way the pair here did before SKEIN-741:

```sh
grep -c '^      - run:' .github/workflows/ci.yml     # → 49
tools/gates.sh --list | wc -l                        # → 38
```

| gate | what it enforces | where the exceptions are declared |
|---|---|---|
| `fmt` | formatting | — |
| `clippy` | lints, both crates | — |
| `submodule-check` | every declared submodule is checked out, so the tests that read one run rather than skip | — |
| `test` | the suite, every binary | — |
| `alone-check` | every lib test still passes in a process of its own, below | — |
| `module-check` | the module graph of architecture §10 | `docs/modules.toml` |
| `source-check` | the Source law of §2.3, and every GitHub write spelled only in `src/github.rs` (SKEIN-1524) | `docs/sources.toml` |
| `env-lock-check` | no `set_var` outside `env_lock()` | `docs/env-lock.toml` |
| `shell-path-check` | a test that writes the process's `PATH` — `set_var`, `EnvPins::set` or anything that passes through to them — leaves a shell on it: it prepends to the existing `PATH` or names `/bin` or `/usr/bin`, and a value it cannot read is refused rather than passed (SKEIN-437) | `WRITERS` in `tools/shell-path-check.py`, for the helpers that write a name they were handed |
| `fleet-pin-check` | a test that pins `$SKEIN_HOME` or `$SKEIN_FLEET_ROOT` says something about the other | `docs/fleet-pins.toml` |
| `box-script-check` | a test runs a script from `src/store/` or `src/probe/` only through `box_shell`, which keeps it off the live store, the owner's inbox and their seen-file | a `box-script-check: not a box script` comment, with its reason |
| `prose-check` | every symbol the prose names exists, whether in backticks or written bare as a lower-case `a::b`; every `mod::name` whose module this tree has names something that module has (the module rule, SKEIN-695); no doc block is glued onto the one above it, and no doc comment resumes after an attribute (the two doc-block rules); every `file:line` citation can be followed; and no prose writes a count of the suites `tests/browser_suites.rs` lists, nor names a `tests/ui/` suite that is gone (rule five) | `docs/prose-symbols.toml`, `docs/prose-debt.toml` |
| `link-check` | every markdown link, and every backticked repo path, names a file git tracks; every record in `docs/decisions/` is in its README's index | `docs/links.toml` |
| `install-check` | every install command in the docs fetches the file `src/fleet/install.rs` compiles in, from the repository it clones, saves it under that name, passes it only variables it reads, and passes sbx only flags skein's own code passes or sbx's usage was read for | `docs/sbx-flags.toml` |
| `line-cite-check` | every `file:line` cited in `docs/` still says what it said when it was cited | `docs/line-cites.toml`, and `historical = "<why>"` in it |
| `continuation-check` | no `\`-continuation collapsed into a run of spaces | a `// continuation-ok:` marker, with its reason |
| `residue-check` | no identifier from before this repository | `docs/residue.toml`, `docs/residue-banned.txt` |
| `verb-check` | every backticked `skein <verb>` under `src/` names a verb the CLI's dispatch has | — |
| `pointer-check` | every "Settings → X" a person can read in `src/`, `cockpit/src` or `bootstrap.sh` names a page /next's Settings has, and a capitalised place after it is one that page draws; no string names a place only the old cockpit had | `ELSEWHERE` in `tools/pointer-check.py`, for pointers into other products' settings |
| `door-check` | `bootstrap.sh` carries one copy of `src/door.sh`, byte for byte; nothing outside it runs the doorway with `python3`, carries the supervisor loop's back-off or sends `kill -USR1`; and no line runs `pkill` or `pgrep` | `PATTERN_KILL_ALLOWED` in `tools/door-check.py`, for the line that ends an `ssh` the person started |
| `sudo-check` | every `sudo` `src/box-session.sh` runs passes `-n` | — |
| `state-paths-check` | every name `src/state/` owns under the skein home (the box, placement, start and declared directories, the settings, repos and identities files, the grants, `private/`, `rules/`, each repo's directory, the single-owner files and `locks/`) is joined only there, and `skein_home()` is called outside `src/state/` and `src/config.rs` only as a `state::` function's home or by a file `HOME_USERS` lists with its exact count and why; a join that is not the home's says so with a `state-paths:` comment; it runs its own sabotage in memory first (SKEIN-1974, SKEIN-1975) | — |
| `body-check` | `place::seam` consults nothing a box can set (no environment variable, file or config key) and a release build's seam holds nothing; `util::write_atomic` flushes its bytes before the rename | `RULES` in `tools/body-check.py`, the items and what each may contain |
| `poll-check` | no `setInterval` in `src/web/next/*.js` asks an `/api/` route, directly or through a function it names, four calls deep: the page is told on the event stream instead (SKEIN-1523) | a `poll-check:` line in the comment above the timer or its function, with why no event can carry it — and a marker on a timer that asks no route is refused |
| `route-check` | every `/api/` request the page and `src/web/vendor/` bundle make names a path `src/bin/skein-server`'s router registers, with a method that path registers; every registered handler no page asks for is declared with why | `DECLARED` in `tools/route-check.py`, for handlers reached by an EventSource, a WebSocket, the host or nobody |
| `spawn-check` | the `skein-server` binary's path is named on one code line under `tests/`, in `tests/common/mod.rs`, whose helpers pin `$SKEIN_WARDEN`; and `tests/ui/harness/server.mjs` pins the server it starts to the same `NO_WARDEN` | — |
| `plugin-script-check` | no code line of a script skein's read-only plugin installs (`probes::plugin_probe_scripts`, `probes::start_helpers`) or of the kit names the store's `skein/bin` or runs `bash "$store…`; every `$here/<name>.sh` one runs is installed beside it; the kit names its helpers' directory once, as its own directory's turn-state plugin `probe/`, and every one of them as `$skein_probe/<name>` | — |
| `package-install-check` | `bootstrap.sh` and `src/kit/skein-startup.sh` carry one copy of `src/package-install.sh`, byte for byte; no other line under `src/`, or in `bootstrap.sh`, runs `apt-get install -y` or `npm install -g` behind `sudo` or `timeout` | — |
| `provision-budget-check` | every bound `src/kit/skein-startup.sh` allows itself (`timeout <n>`, `_skein_bounded <n>`, `-k <n>`, the apt wait's `-lt <n>`), summed, is under `PROVISION_BUDGET`, and that under the setup wait (`PROVISION_BUDGET + SETUP_WAIT_MARGIN`), each read from `src/fleet/start.rs`; a bound it cannot read refuses | — |
| `page-check` | in `src/web/next.html`: no handler attribute builds a JavaScript string by quoting an interpolation (`'${`), every zero-argument statement call names a function the page or `src/web/vendor/cockpit.js` declares, and every `window.open` opens a literal or a name declared from `safeHref(` | — |
| `secret-check` | the four secrets rules: one writer for a 0600 credential, no credential on argv, every credential header built from a `Secret`, credential files under `private/`, and every test credential starting `skein-test-` | `WRITERS`, `EXPOSED`, `NOT_CREDENTIALS` and `PLACEMENT` in `tools/secret-check.py` |
| `claude-md-check` | `CLAUDE.md` and every tracked Markdown file under `.claude/skills/` name no tracker id, project id, registered name or path under the fleet root, and it refuses when git lists no skill; `AGENTS.md` is a symlink to `CLAUDE.md`, and `sync`'s installer leaves it byte-identical | — |
| `cockpit-tests` | the cockpit's pure functions | — |
| `cockpit-bundle` | the committed bundle is not stale | — |
| `fixture-root-check` | every browser suite that drives a real server builds its fixture under the fixture root, not `os.tmpdir()` | — |
| `noskip-check` | the suite again under `$SKEIN_TESTS_NO_SKIP` (in CI, the `coverage` job's run of it, handed over as `$SKEIN_NOSKIP_FROM`), failing on a skip inside a test binary whose every declared requirement this machine has — and reporting, only, about the rest, except in a full `tools/gates.sh` run, where a skip in any tier fails unless `$SKEIN_GATES_ALLOW_SKIP='<tier>:<reason>'` named it, and the receipt says so (SKEIN-1555) — and on any test in that run that failed and was not a skip | `common::REQUIREMENTS` in `tests/common/mod.rs`: a tool, or a capability with its probe (SKEIN-898) |
| `gate-list-check` | this table, `ci.yml` and `tools/` itself still name the set `tools/gates.sh` defines | the `ci` column, and `not_a_gate`, in `tools/gates.sh` |
| `citation-check` | every commit sha cited in `docs/` is still reachable | `docs/citations.toml` |

This table and the count above it were both wrong until SKEIN-741 — fifteen steps and ten gates,
when the workflow had seventeen and eleven, with `citation-check.py` in neither. That is the drift
the rest of this page is about, in the paragraph describing the machinery that exists to stop it.
It went wrong again immediately afterwards and in both directions at once, which is why the table
is now keyed on gate names rather than on commands and why `gate-list-check` is in it. Measured on
`94d6776`, the day before this section was rewritten: the workflow ran **13** gates and the runner
every agent was told to use ran **13**, and they were not the same thirteen — the workflow had
`line-cite-check` and no `alone-check`, the runner the reverse. Union **14**, intersection **12**,
and each list was missing one the other had (SKEIN-786). Neither drift was visible from inside
either copy. A list written down three times drifts whatever the intentions are, so the commands
live in `tools/gates.sh` and these two places hold only a membership claim that a gate checks.

Those four numbers describe a state that no longer exists, which is the only kind of count that is
safe to write in prose here — it cannot go stale, because nothing will change it.

### `line-cite-check` goes red at a merge, and that is not a lane's regression

**Two branches that are each green alone can merge to a red `line-cite-check`, and neither branch
is at fault** (SKEIN-937). A citation is an address, so it is the one kind of claim that line
shifts break without anybody editing it. Lane A repairs its citations against its own line
numbers; lane B repairs its own against *its* line numbers; the merge carries both sets of shifts,
and now neither repair names the merged tree. The gate can only be red on a tree that exists after
the merge — **and the integrator is the only person who ever builds that tree.**

Measured twice in one afternoon on the same integration branch: **14 of 523 citations** at the
first merge point, and **81 of 523** at the next — 73 `moved`, 4 `unrecorded`, 3 `misanchored`,
1 `ambiguous`.

So:

* **Do not send it back to a lane.** The lane's tree really is green, and it will re-run its gates,
  find nothing, and say so. That round trip has been paid for once already.
* **The repair belongs on the integration branch, as its own commit** — separate from the merges,
  so a reader can see that the addresses moved and nothing else did.
* **Repair ONCE, on the complete tree, after the LAST merge.** Repairing after each merge is work
  the next merge invalidates: those 14 were repaired, and then 81 needed repairing anyway.
* **Measure on the tree you are about to repair, never on the previous one.** The second wasted
  trip was a repair briefed with the tally from the earlier merge point, which sent an agent
  hunting two findings that did not exist on the tree in front of it. The run is one command and
  it prints the verdicts; a count taken anywhere else is a guess about a tree that no longer
  exists.

Most of it is mechanical — `python3 tools/line-cite-check.py --relocate --write` moves the line
numbers the ledger can still resolve, and `--record` anchors citations the merge brought in new.
`misanchored` is the one that is not: it means no relocation names the row's words, so a person
reads the row (see the verdict guide the tool prints).

**A green `line-cite-check` says a citation still names the line it was anchored to — not that it
was the right line to begin with** (SKEIN-949). The anchor records whatever the line held on the
day the citation was written, so an address that was wrong that day is anchored wrong and relocated
wrong for ever. `docs/recovery-survey.md` said "`try_acquire` is deliberate" and cited an origin
check 42 lines above the `try_acquire` call, through every relocation, until an ambiguity made a
person read it. Where a sentence names a symbol beside a citation, the gate now looks for it: a
backticked identifier in the clause right before a citation has to be within ten lines of the cited
line, or the citation is `distant` (SKEIN-1131). On 2026-12-14 that was 15 of 92 such citations in
`docs/`. Six were wrong addresses and were re-cited. Nine were right (a call cited inside its
caller, a doc comment above its item, an arm inside a long function), and each is declared in
`docs/line-cites.toml` as `distant = "<why>"`, a reason that names the identifier, so it excuses
only that row. The anchor was not widened to do this, since stability across churn is the job it
does well.

Where a gate is python, it is python because Rust cannot express what it checks. "This module may not depend on that
one" has no compiler behind it, so `module-check.py` **is** the compiler; the same argument makes
`source-check.py` the compiler for "nothing reaches anything except through a declared Source". A
law nothing checks is a paragraph.

**`residue-check.py` is the one to run before you push, not after:**

```sh
python3 tools/residue-check.py
```

Nothing that identifies a person, a client or an account gets back into this tree. CI runs it now
— it did not for most of this repository's life, which made the only check standing between a
prior client's names and a public git history the one that depended on somebody remembering. Run it
locally anyway, because this is the gate whose failure a red build cannot undo: by then the push has
happened, and a push cannot be unseen. Four of its five
rules are about *shape* — a host, a home directory, an email address, a credential prefix — each
with an allow-list in `docs/residue.toml` carrying a reason per entry, so a new host is a line in a
diff that somebody decided on. **It reads `git ls-files`**, so a file you have written but not
staged is invisible to it: `git add -N` it first (rule 5 below says why not a plain `git add`), or it
will be green about a tree that does not include your change.

The fifth rule is a literal denylist, and it is the one whose list is **not in this repository**.
Publishing the strings that were removed from every commit, each with a sentence saying whose it
was, is a search-term list pointed at anything that was never rewritten — so the register moved to
the project's shared store and the tree carries `docs/residue-banned.txt`, sha256 of each needle
(SKEIN-630). The gate enforces from those hashes, which is why it works in CI, where no shared
store exists. If you can reach the register, a finding is named and its reason quoted and
`--update` regenerates the hash file from it; if you cannot, every one of those says so rather
than behaving as though the list were empty. A red line you cannot read names the file and the
line — open it.

An entry in one of those allow-lists that nothing uses fails the build too. That is the same
bargain everywhere in this repository: an allow-list nobody prunes is a permission nobody granted.

Four of the gates read Rust source and need the same two cuts — comments are not code, and
`#[cfg(test)]` is not shipped. They share one reader, `tools/rustcut.py`, whose self-check runs on
every invocation of every gate (`grep -l '^import rustcut' tools/*.py` names all four). Do not
write a fifth cutter; the third copy counted braces without skipping strings and reported nothing
at all for `src/fleet.rs`, whose test module opens with a shell fixture full of braces — and the
gate saw none of them:

```sh
grep -rc 'set_var\|remove_var' src/fleet/*.rs | awk -F: '{s+=$2} END{print s}'     # → 244
```

### Every test alone

```sh
python3 tools/alone-check.py
```

`cargo test` runs a crate's unit tests **multi-threaded in one process**, so what one test leaves in
that process is the next test's world. `env-lock-check.py` stops two tests *colliding*; nothing
stops one test **depending** on what another left behind, and a green suite cannot show you that,
because the thing it rests on is right there in the process. This runs every lib test in a process
of its own and fails on any that passes in the suite and fails alone.

It found fifteen (SKEIN-646), the day after `config::skein_home()` was made to refuse an unpinned
test and forty tests were fixed and the suite went green. Every one of the fifteen resolved a path
under the owner's live `~/.skein` and passed only because a neighbour had left `$SKEIN_HOME` set.
Two of them were containment tests computing their paths inside the live directory; one ran the real
login-share script against the real `/boxes`, and reached the arm it asserts only because a
*different* test removes `$HOME` from the process.

**In CI it is the `alone` job** (SKEIN-2033), beside the others rather than a step of `test`, so a
push waits no longer for it. Measured there on 2026-12-22 over 1592 lib tests: 70s to build the test
binary from `test`'s cache and 81s for the sweep at the runner's default `--jobs 4`, about three and
a half minutes with the machine set up; a run that finds something takes about three minutes more,
to say whether the test passes in the suite. Run it yourself when you add or move a test, and when a
test starts passing for a reason you cannot name.

`gate-list-check` asks `tools/` itself as well, which is the part that would have caught this rather
than reporting it after somebody looked. Three lists that agree with each other can agree perfectly
about a gate nobody ever wired up, so every `tools/*.py` has to be in the list or be declared in
`not_a_gate` with its reason. `rustcut.py` is the only declared one: four gates import it as their
shared Rust reader and its self-check runs inside each of them, so it has no verdict of its own.

It carries a self-check that runs on every invocation, in `rustcut.py`'s spirit: three fabricated
tests, one planted to fail alone and one that fails unless the runner set `$SKEIN_TEST` and stripped
`$SKEIN_HOME` and `$SKEIN_FLEET_ROOT` from the child. `--self-check` runs only
that, and says what it proved. A gate you can silence by exporting a variable is exactly the shape
this repository keeps getting bitten by.

## Before you change anything

Every rule below was bought with a real failure in this repository, and they share one shape: not a
bad edit, but **a wrong premise, confidently implemented.** They are worth more than the diff you
came to write. Each one names the incident that bought it, because the incident is the part you can
argue with — a prohibition on its own is just something to route around.

1. **Find out what was already decided.** A whole fleet-migration path was built here — a config
   field, mount dispatch, and a rebuild descriptor threaded through `resize_fleet_inner` — against a
   design that had been settled two days earlier, and it was reverted in full. The settled design
   was: download one file, run one sandbox command, build and run nothing on the host. There is no
   host-side migration anywhere in that flow, so the feature had nowhere to live. Two working notes
   already said so, and one of them said in as many words that the smaller question had been
   answered first once before and had to be corrected.

   Read the design documents and the settled records in `docs/decisions/`, and search the tracker,
   before you build, not after — and before you file something, too. Two items in this tracker are duplicates of a decision that was already
   written down, filed by someone who searched afterwards.

2. **Trace the whole path before you call anything dead.** Never conclude "nothing calls this" from
   a truncated search. Count the result set first, then read all of it:

   ```sh
   grep -rn "the_symbol" src/ tests/ | wc -l
   ```

   `prq::submit_review_with_comments` was reported as dead code twice over: once from a
   `grep … | head -20` whose output was cut before the production caller, and once from a scan
   restricted to a single module when the caller was in another. It is live — it posts a reader's
   line notes together with their verdict — and cutting it would have broken line notes. Both
   reports were confident and both were produced in under a minute.

   When the question is "is this reachable", the answer needs the whole result set, and the
   production/test split made explicit. A `#[cfg(test)]` boundary is not a call graph.

3. **A test you cannot make fail is worse than no test.** Before writing the assertion, name the
   concrete change that would make it fail. Write that sentence down; if you cannot name one, the
   assertion is decoration, so delete it or rewrite it. Then prove it: break the behaviour, watch
   *that named assertion* fail, restore, and say in the commit message that you did. Restore from a
   copy you made yourself rather than from git — `git restore` takes the whole file and silently
   drops unrelated work — and verify the restore with `md5sum`.

   Two tests here could not fail, found on the same day.
   `a_supervisor_whose_fleet_is_gone_stops_rather_than_restarting_for_ever` asked `tmux has-session`
   about a session whose socket lives *inside* the directory the test deletes. The missing socket
   answered "No such file or directory", a missing socket read as a dead session, and the test went
   green in 0.26s with 105 leaked processes still spinning. It was fixed by counting processes, and
   by asserting they were there **before** the deletion — an absence that was never a presence
   proves nothing. `nothing_the_sandbox_builds_skein_with_is_writable_by_a_box` asked whether a path
   was under a `share_paths` entry; those entries are `$HOME`-relative and the fleet root is not
   under `$HOME`, so the two can never overlap however wrong the placement gets. It passed just as
   happily with a deliberately wrong path added.

   Prefer asserting a **property of the real mechanism** over a property of a string. The placement
   test above is worth little beside `tests/isolation_bwrap/`, which runs actual bwrap and reads
   the resulting paths back.

   **The sabotage itself goes quiet in three ways**, each met in this repository, and an `md5sum`
   passes all three:

   * **A snapshot older than your own edits restores too little.** `git restore` takes too much;
     a copy taken before you went on editing takes too little, and restoring from it reverts your
     own later work without a word. An agent snapshotted `src/fleet.rs`, reworded prose in it to
     satisfy `prose-check`, then sabotaged and restored — and 13 lines of the rewording were gone
     (SKEIN-810). The file compiled and the tests passed, because what was lost was words. `git
     status` caught it: the file read modified when it should have read clean. So **take the
     snapshot again after every intentional edit**, and after restoring check the file against
     what you expect, `git diff` or an md5 of the version you meant, not merely against the snapshot.
   * **A snapshot in `/tmp` can vanish, and then the restore empties the file.** A lane's snapshot
     directory under `/tmp` was gone minutes after it was written and md5-checked; nothing of the
     lane's had removed it, and `/tmp` on a fleet box is shared by every lane and the fleet itself.
     The restore is `cat snapshot > file`, so a missing or recreated snapshot truncates the working
     file (SKEIN-948). Snapshot into your own session scratchpad, with `cat src > dst` rather than
     `cp`, which has produced all-NUL copies of the right size on this fleet's shared mounts. That
     has not been reproduced since 2026-12-14 (SKEIN-1528, SKEIN-1875). The likely mechanism was a
     just-written file on the virtiofs share reporting `st_blocks=0` and no data at `SEEK_DATA`, so
     cp 9.x copied it as one hole. `~/shared/skein-notes/probes/virtiofs-cp.sh` checks for it in one
     pass, and [`no-cp-wrapper-in-boxes.md`](docs/decisions/no-cp-wrapper-in-boxes.md) says why
     boxes still run the plain `cp`.
   * **A changed md5 proves the file changed, not that the change you named applied.** A two-part
     plant computed its first span with `s.index(…)`, which matched an earlier handler, so the span
     came back empty and the replacement was a no-op; the second part applied, the md5 moved, the
     test passed, and the reading was "the lane's claim does not reproduce" — false, about correct
     work (SKEIN-948). Assert on the artefact, once per part: `grep -c` the text that must now be
     absent and the text that must now be present, and refuse to run the test if a count is wrong.

4. **Never send a field you did not mean to change.** Read-modify-write, or omit the field —
   placeholder values in a write call are how records get erased. An attempt to clear one work
   item's parent sent `{"parent": null, "name": "…", "description_html": "unchanged"}`, because the
   schema listed those as required. Had it not failed on the parent field, it would have replaced
   that item's entire body — the settled design from rule 1, some 1,800 words — with the word
   "unchanged". The schema's `required` was the *create* schema; a partial update was accepted fine.

5. **Commit by explicit path, and do not stage early.** `git add -A` from the repo root once swept a
   whole scaffolded store into an unrelated commit — `settings.json` and 28 files under `skein/`,
   none of them the author's — and `.gitignore:18-25` is the block written because of it. It
   happened again to work in progress rather than to generated files: an `add -A` swept seven of
   another author's half-written test files into a commit about something else entirely.

   Explicit paths are not enough on their own, because `git add` writes to the repository's one
   shared index, and from the moment one author stages, another's commit can carry that content if
   the paths overlap. Two authors keeping to deliberately disjoint file sets still collided: one
   staged its six files early — `residue-check.py` reads `git ls-files`, so a new file is invisible
   to it until staged — and before it committed, the other committed one of the two overlapping
   files by explicit path, correctly by its own brief, and carried two staged lines away with it.
   The code was right at `HEAD` afterwards and only the authorship was wrong, which is luck rather
   than design. **Stage and commit in one breath**, or use `git add -N`, which lets the gate see a
   new file without its content entering the index.

   **A path on the command line means the working tree, not what you staged** — on a plain commit
   and on `--amend` alike (SKEIN-671). `git commit -- <path>` and `git commit --amend --only --
   <path>` both re-read that path from disk, and whatever another author has written into the file
   goes with it. It happened twice in one repair: a two-line doc fix committed its file whole and
   carried 65 lines of another agent's unfinished work, and the correction — the right blob put
   into the index with `git hash-object -w` and `git update-index --cacheinfo`, then `git commit
   --amend --no-edit --only -- <paths>` — re-read the same four files from disk and produced a
   commit identical to the one it was fixing, reporting success. Measured in a throwaway repository
   on git 2.53: with `-- <path>`, with or without `--only`, the amend commits the working-tree file;
   a bare `git commit --amend --no-edit` commits the index as it stands. So to correct one file in a
   commit **without touching the working file**, which matters when another agent may be writing it
   that second: `hash-object -w`, `update-index --cacheinfo`, and a bare `--amend`. And after any
   commit that names a file somebody else may hold, read `git show --stat` and compare its line
   count with the lines you changed: `74 ++++` for a three-line edit is how this was caught.

   **And never rewrite a commit a record has cited** (SKEIN-667). A sha is evidence, and evidence
   is a promise not to rewrite. Twelve commits were rebased here to move one out of the middle of the
   chain; every sha changed, and several agents had already filed tracker completions citing the old
   ones, which then named commits that were not on `master`. On the same day an agent told to amend
   its own commit to add a trailer found two other agents' commits already on top of it, landed in
   the previous two minutes and not yet cited, and stopped rather than rewrite them — waiting for
   them to finish would only have moved the damage later, because their shas change whether the
   rewrite comes before or after they cite them. The commit went without the trailer. So: amend
   only a commit nothing sits on and nothing has cited; do not rebase unpushed history while
   other agents are committing to the same branch; and a commit that cannot be pushed stays at the
   tip from the start rather than being found in the way later. No gate enforces this — the
   citations it protects are in the tracker, which no gate reads; `citation-check` catches the
   same breakage only where a sha is cited in `docs/`.

6. **Structural cuts: snapshot, match at the symbol's own indent, check the delta.** Before deleting
   a function or a block: copy the file somewhere of your own first (not git — you will want the
   unrelated work back); brace-count from the signature and stop at the **signature's own
   indentation**, never at column 0; print the first, last and following lines of the span and read
   them before applying; then check the line-count delta is the one you predicted. A brace-matcher
   that walked to the first `}` at column 0, applied to an *indented* function, deleted 558
   unrelated lines of the server binary — an entire module of review routes. The file had not been
   copied first, so recovery cost the rest of that session's work on it.

   **The same snapshot before any gate tool's `--update`.** Several gate files are documents
   rather than data — the argument written beside each entry is the point of the file — and a
   flag that regenerates one from the code deletes the argument without a word. `module-check
   --update` did exactly that: 320 lines of `docs/modules.toml`, the reasoning above every edge,
   gone in one run (SKEIN-614); `residue-check --update` would have deleted eleven denylist
   entries that sat above the first table header (SKEIN-596). So before running one, copy the file
   it names to your scratchpad, and afterwards read the diff line by line before committing
   anything it wrote. What each one does to what a person wrote, measured by running it:

   | command | rewrites | what a person wrote |
   |---|---|---|
   | `module-check.py --update` | `docs/modules.toml` | kept: merges in place, and subtracts only with `--prune`, which prints what it removed |
   | `source-check.py --update` | `docs/sources.toml` | kept, the same way |
   | `prose-check.py --update` | `docs/prose-symbols.toml` | each `name = reason` line kept; the section headings and every other comment dropped |
   | `prose-check.py --update-citations`, `--update-attachment` | one marked section of `docs/prose-debt.toml` each | a row's owning item kept; any comment inside that section dropped |
   | `residue-check.py --update` | `docs/residue.toml`, and `docs/residue-banned.txt` from the register | reasons kept; every `#` line re-emitted from the tool, so a comment typed into the file is dropped — and the plain check fails on one first (SKEIN-1126) |
   | `fleet-pin-check.py --update` | `docs/fleet-pins.toml` | reasons kept; header re-emitted, any other comment dropped |
   | `env-lock-check.py --update` | `docs/env-lock.toml` | kept: merges in place (a new row gets a blank reason and a TODO), never sets `covers`, and subtracts only with `--prune`, which prints what it removed (SKEIN-1125) |
   | `env-lock-check.py --update-restore`, `--update-trailing` | `docs/env-restore.toml`, `docs/env-trailing.toml` | prunes rows and never adds; the header is re-emitted and what is left re-sorted |
   | `line-cite-check.py --relocate --write`, `citation-check.py --relocate --write` | the citing documents and their ledger | rewrites the line number or sha inside a sentence, and nothing else in it |

7. **A heredoc eats the `\` that holds a Rust sentence together.** rustfmt will not break a string
   literal, so every long sentence in this tree is written across two source lines with a trailing
   backslash, and rustc drops the backslash, the newline and the next line's indentation:

   ```rust
   "the largest boxes are {named} — `skein stop <box>` keeps its checkout, branch and \
    conversation, or clear its build output in place"
   ```

   Write that same edit through an **unquoted** heredoc — `cat > src/health/disk.rs <<EOF`, the way an
   agent patches this repository all day — and the shell takes the backslash as *its own* line
   continuation and joins the two lines before the file is ever written. The `\` never arrives. What
   lands is one long line with the continuation line's indentation still inside the literal, and
   `skein doctor` prints "branch and&nbsp;&nbsp;…(18 spaces)…&nbsp;conversation" to the fleet's
   owner. Fifteen of these were in the tree when they were counted, in nine files, and two more were
   nearly added the same way while fixing something else (SKEIN-741, SKEIN-735).

   It survives review because a diff shows nothing: one line replaced by one line, the words
   unchanged, the gap indistinguishable from indentation in most viewers. So:

   * quote the delimiter — `<<'EOF'` — which stops the shell touching backslashes at all, or write
     `\\`, or use a tool that does not go through a shell;
   * `python3 tools/continuation-check.py` after any heredoc patch to a `.rs` file. It refuses to
     run rather than pass when it derives no files or reads no string literals, and it tells prose
     from the deliberate column alignment in `src/bin/skein.rs` and `src/signals.rs` by measuring
     how much of a sentence stands in front of the gap — `--show` prints the margin.

## Landmines

What the code knows that is expensive to learn twice. Each shows up as an intermittent mystery rather
than a clean failure.

- **Pipes and children.** Write a child's stdin on its own thread: a pipe holds about 64 KB, past
  which `write_all` blocks before the timeout has started. Null a stdout nobody reads, or a chatty
  command looks like a hang. Follow a kill with a wait, or every timed-out write leaves a zombie. A
  terminal (`-t`) corrupts binary bytes. An empty piece in the middle of a chunked upload ends the
  stream and silently truncates the file; an empty body is legal.
- **Carrying a tree.** A symlink is carried as a symlink only while it points inside the tree, as its
  content when it points outside, and is reported, not carried, when it dangles. Ignored files are
  work too, and are filtered by size, not by name. `--ignore-failed-read` restores a box short of its
  contents with nobody told.
- **Credentials.** `chmod` before the rename, because an ordinary write takes the umask and leaves a
  window at 0644, and remember that `chmod` follows symlinks. An expiry that does not parse counts as
  expired; the other way fails open. A GitHub App token's `iat` is backdated a minute, because GitHub
  refuses one from the future and laptops drift.
- **Memory and cgroups.** `memory.high` belongs on a box, never on the `docker` cgroup: init, socat and
  dockerd share it, and throttling it wedged a whole fleet with 16 GB free. Read both halves of a
  ceiling before writing either, because a `high` with no `max` above it throttles for ever. Ceilings
  scale down to the memory observed, never up. Remove a box's cgroup only after its tmux server is
  gone, or the next box of that name inherits its limits.
- **An old launcher meets a new skein.** A launcher skips a ceiling value it does not recognise. Under
  `set -u`, arithmetic on a word ends the shell, and that once killed every box.
- **The event tick.** `load_views` takes 1 to 2 s and runs off the async thread; inline, it made typing
  lag only while the box was idle.

## Comments and tests

Two rules from the owner's checkpoint decision 13 (SKEIN-1490), applied area by area as each is
touched (SKEIN-1529):

1. **A comment says what is true now.** How the code came to be this way, what it replaced and the
   incident that bought it go in the commit message or a file under `docs/decisions/`, and the
   comment may point there. A comment that narrates history is read as a description of the code
   and goes stale with the next change.
2. **A test runs the code; it does not read its source.** A test that opens a `.rs`, `.mjs`, `.js`
   or `.html` file and asserts that a string is or is not in it passes while the behaviour is broken
   and fails when it is only reworded. Write a behaviour test in its place: call the module, run the
   bundle in node, or drive the page in a browser suite. The gates in `tools/` that guard the
   repository's own invariants (`prose-check`, `line-cite-check` and the rest) are tools, not tests
   of behaviour, and stay.

## Commit messages

Conventional commits, `type(scope): …`, and 875 of the 878 in this history match that shape
(`git log --format='%s' 02ad7cfb | grep -cE '^[a-z]+(\(.+\))?!?: '`). The types in use, most to
least common, are `fix`, `feat`, `docs`, `refactor`, `test`, `perf`, `chore`, `build`, `ci`,
`style`, and one each of `wip` and `tools`, which are the right shape and not conventional types.
The three that are not the shape at all are two merges and one subject whose type has a space in
it (`git log --format='%s' 02ad7cfb | grep -vE '^[a-z]+(\(.+\))?!?: '`).

Every count in this section names `02ad7cfb`, because a count of a growing history is wrong by the
next push otherwise. Naming the commit makes them reproduce for good; the version that did not is
how the ones above them came to be off by twenty-three.

The **subject** is the part a contributor cannot guess, so read twenty of them before you write
one:

```sh
git log -20 --format='%s'
```

The shape is: **a sentence in the present tense saying what is now true for a user, not what moved
in the code.** Lower case after the colon, no full stop at the end (none of the 878 has one), often
two clauses joined by "and", and long — the median is 75 characters and the longest is 196, because
naming the behaviour precisely matters more than fitting 50 columns.

```
feat(gitgate): a stored token covers exactly one repo, enforced where it is used
fix(isolation): a path and a request id stay inside their own quotes
test(isolation): the cover is proved by running bwrap, not by reading its arguments
```

Not `feat(gitgate): add per-repo token scoping`. The difference is that the first says what is true
afterwards and the second says what the author did.

The **body** is where the argument goes, and it is expected to be long. What belongs in it: the
wrong premise the change corrects, cited to a file and line; what you *proved* rather than assumed,
and how; what you deliberately did not do. Bodies here routinely run twenty lines and occasionally
a hundred, and that is the house style rather than an excess. If a test changed behaviour, say
which sabotage you ran and what message it produced.

A subject may end with a tracker reference in parentheses — `(SKEIN-576)` — where one exists. Only
20 of 878 carry one, so its absence is normal.

## Opening a pull request

Run everything before you open it:

```sh
tools/gates.sh
```

That is every gate, `alone-check` included, which matters most when you added or moved a test. This used to be a block of nine commands
copied out of the workflow, and keeping a copy of a list in the document that tells people to run
the list is how the two stopped agreeing.

Read the last line before you quote it. `ALL GATES GREEN at <sha>` names the commit the gates
actually ran against; a `RESULTS REFUSED` means somebody wrote to the worktree while the run was in
flight and there is no verdict to quote.

**If you redirected the run to a file, check the file before you quote its footer:**

```sh
tools/gates.sh > /var/tmp/my-gates.log 2>&1
tools/gates.sh --verify /var/tmp/my-gates.log
```

Reading the last line tells you what that line says. `--verify` answers the question the line
cannot: **are the lines above this verdict the same run's?** Every line of a run carries that run's
id and the footer states how many stamped gate lines precede it, so `--verify` can see a file two
runs wrote into (NUL bytes, a second verdict, a foreign stamp, a gate line missing) — and then it
leaves the stream entirely and matches the receipt in that run's own log directory, which is
namespaced per sha and per worktree. Two worktrees sharing one log file is not hypothetical; it is
what SKEIN-903 was, and the verdict a reader quoted named a run they had not made. Quote a footer
only after `--verify` says the file is one whole run.

If you touched the page, run the browser suite for what you touched as well. The page's sources are
`src/web/next/`, and `node cockpit/build.mjs` assembles them into `src/web/next.html`; both it and
the cockpit bundle are embedded in the binary and `cargo build` does not run node, so a stale one is
a cockpit quietly serving last week's code.

After every browser run, check that it left nothing running:

```sh
node tests/ui/harness/leaks.mjs      # exit 0: nothing this worktree started is still running
```

What it looks for, and why it derives that rather than carrying a list, is in
[`tests/ui/README.md`](tests/ui/README.md#harnessleaksmjs--did-this-run-leave-anything-behind).

For anything larger than a bug fix, **open an issue first**. The design here is argued in four
documents that are meant to be read together, and the second standing rule of the project — a
feature that cannot be written with the five nouns (state, request, signal, act and reconciler)
means the set is wrong — is stated at the top of [`docs/architecture.md`](docs/architecture.md),
above the nouns it is about. Beside it stands the principle that structure around the agents is
kept only for accidents, resources, credentials and the person's attention
([`docs/decisions/less-structure-around-the-agent.md`](docs/decisions/less-structure-around-the-agent.md)).
That is a conversation worth having before the code, not after.

Found a security issue? Do not open a pull request for it. [`SECURITY.md`](SECURITY.md) says where
to send it.

## Releases, and what CI covers

**Linux only, on purpose.** skein runs inside an sbx sandbox, and a sandbox is a Linux machine
whatever the host is — so Linux is what executes it, and Linux is what CI builds and tests. There is
no macOS job in `ci.yml` and no macOS build of `skein`, and nothing is published to crates.io; what
does build for a Mac is the fleet's host side, under "Cutting a release" below. The suite does run
on a Mac with the exceptions in `GATED` (see "Be honest with yourself about what you can run"
above), but no CI run stands behind that.

**What CI runs.** `.github/workflows/ci.yml`, on every branch push but `try/**` and on every pull request, on
`ubuntu-24.04` — named rather than `ubuntu-latest`, because the workflow argues from that image's
bubblewrap and AppArmor defaults (SKEIN-1275):

- the `check`, `test`, `alone`, `citation` and `coverage` jobs, side by side: every gate
  `tools/gates.sh` marks for CI, one step each, each in exactly one of them. That is all of them
  today, and `gate-list-check` fails if one stops being run there without its reason in the list.
- the `msrv` job: `cargo build --locked --all --all-targets` on the toolchain `rust-version` in
  `Cargo.toml` names. That version was measured, not picked, and the comment beside it says how;
  the job reads it from `Cargo.toml`, so the number exists once. It is a build, not a second run of
  the gates — though `clippy` in the `check` job also reads it, and fails on an API newer than it.
- the `coverage` job: line coverage, which fails a change that lowers it below the floor, measured
  over a run of the suite under `$SKEIN_TESTS_NO_SKIP` whose log `noskip-check` then judges — so
  the suite runs twice a push, in `test` and here, and both runs go red on a failing test.

**The coverage floor.** `tools/coverage-check.py` measures two numbers and compares each with its
floor in `docs/coverage-floor.toml`: `rust`, the line coverage of `src/` and `warden/src/` over the
whole `cargo test --all --no-fail-fast` run under `cargo llvm-cov` (library, binaries and every
integration binary, including the servers they spawn; `tests/` itself and doctests are not
counted), and `cockpit`, the line coverage of `cockpit/src` from the `cockpit-tests` run under
node's `--experimental-test-coverage`. Each floor is the number measured when it was set, rounded
**down** to a whole percent — not a target anybody chose — and it only ever goes up. When a run
measures a point or more above it, the job says so and names the value; raising it is a one-line
change to that file in your own commit, never something CI writes. Run it yourself with
`python3 tools/coverage-check.py cockpit` (seconds) or `python3 tools/coverage-check.py rust`
(`rustup component add llvm-tools-preview` and `cargo install cargo-llvm-cov --locked` first; it is
a second full build and test run). It is a job rather than a gate in `tools/gates.sh` for that last
reason: every local run of the gates would pay for it.

**Cutting a release** is pushing a `v*` tag whose version matches `version` in `Cargo.toml`.
`.github/workflows/release.yml` then runs the whole of `ci.yml` on the tagged commit — the tag push
does not also run it separately — and only if that is green does it build `skein` and
`skein-server` for `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`, run each one's
`--version`, and attach one archive per target, with its SHA-256, to a GitHub release. It refuses a
tag that disagrees with `Cargo.toml`, and a binary that reports a dirty tree. The binaries link
glibc from `ubuntu-24.04`, so they need 2.39 or newer. `skein-warden` is not in the archive: it runs
on the host, not in a box, and building it stays `cargo build --release --workspace`.

The same release carries **the fleet's**, which `skein-fleet install` fetches from
`releases/latest/download` (docs/decisions/the-host-runs-skein-fleet.md): `install.sh`,
`skein-fleet`, one `skein-fleet-<os>-<arch>.tar.gz` each for Linux x86_64, Linux aarch64 and Apple
silicon (skein-krun, the jail and the image, and gvproxy on the Mac), and `SHA256SUMS` over the five.
`.github/workflows/fleet-release.yml` builds them from two halves, `fleet-linux.yml` and
`fleet-macos.yml`, and a tag publishes nothing unless both pass. `install.yml` calls the same two
halves on every push and installs from the Linux one, so a tag publishes a fleet release built by the
jobs the install test proved. Its install jobs do not wait for the Mac half, though the run fails if
that half does.

**When GitHub has no Mac to give**, a `macos-15` job ends "The job was not acquired by Runner of type
hosted" and its run fails, with the Linux jobs' answers standing. Run the macOS part again alone rather
than the whole run, while the branch is still at that commit:

```sh
gh workflow run install.yml --ref BRANCH -f macos_for=RUN    # RUN: the run whose Linux half it takes
gh workflow run krunboot.yml --ref BRANCH -f macos_only=true
gh workflow run vmmjail.yml --ref BRANCH -f macos_only=true
```

### Trying one test on CI

A sabotage proof, or a flake you want looped, runs on GitHub's runner — the machine the suite is
judged on — rather than on yours: `.github/workflows/try.yml` runs ONE test, N times, on any push to
a `try/**` branch, and reports "N of M passed" with each failing run's output in the job summary
(SKEIN-1904). Commit a `.ci-try.toml` at the root of a throwaway branch:

```toml
binary  = "lib"                    # or a tests/ binary by name, e.g. "cli_add_local"
filter  = "cockpit::tests::the_cockpit_bundle_is_not_stale" # given after `--`
exact   = true                     # optional: the filter is one test's full name
repeats = 50                       # 1 to 200
expect  = "pass"                   # or "fail"
```

```sh
git push -f origin HEAD:refs/heads/try/<name>
gh run list --workflow try.yml --branch try/<name> --limit 1
git push origin --delete try/<name>          # when you have the answer
```

It builds once, then runs `cargo test` that many times under `$SKEIN_TESTS_NO_SKIP`, judging each
run by its exit status. The job is green only when every run did what `expect` says: for `pass`,
every run passed; for `fail` — a sabotage — every run failed on the test, and a build error, a
skip, or a filter that names no test (or only `#[ignore]`d ones) is red rather than the failure you
were waiting for. The runner's kernel and Landlock ABI are printed first, so a skip there comes with
its explanation. `ci.yml` does not run on `try/**`, and its `check` job refuses a `.ci-try.toml`
everywhere it does run, so the file cannot reach master. The same five fields are the workflow's
inputs when it is started by hand on any branch, with no file (`gh workflow run try.yml --ref
<branch> -f binary=lib -f filter=… -f repeats=3 -f expect=pass`).

One of the cockpit's node unit tests — the `cockpit-tests` gate, which runs in `check` and not as a
`cargo test` binary — is tried the same way, from a file only, with `node` in place of `binary`
(SKEIN-1930):

```toml
node    = "cockpit/test/ago.test.mjs" # one file of cockpit/test/*.test.mjs
filter  = "the same words"         # optional: node --test --test-name-pattern, a regex
exact   = true                     # optional: the filter is one test's whole name, not a regex
repeats = 3
expect  = "fail"
```

It runs `node --test` on that file on the `check` job's node, builds no Rust, and judges each run
from its TAP with the same verdicts: a pattern that matches no test is refused, a skipped or todo
test is a skip, and a file that fails to load — node's build error — is `broken`, which satisfies
neither `expect`.

One file of skein's plugin tests — `claude plugin test`, which the `plugin` job runs through
`tools/plugin-check.sh` — is tried the same way, with `plugin` in place of `binary`:

```toml
plugin  = "src/plugin/tests/wake.test.ts" # one file of src/plugin/tests/*.test.ts(x)
filter  = "wakes an idle"          # optional: a regex over the test names a run prints
exact   = true                     # optional: the filter is one test's whole name, not a regex
repeats = 3
expect  = "fail"
```

`claude plugin test` takes a folder, so the plugin is copied with every other test file left out,
and run with the pinned Claude Code on the `plugin` job's node. Each run is judged from the
`(pass)` and `(fail)` line it prints for each test: a filter or file that names no test is
refused, a `(skip)` or `(todo)` is a skip, and a run that failed with none of the named tests
failing, such as a module that would not load, is `broken`.

## Licence

skein is dual-licensed under [MIT](LICENSE-MIT) and [Apache 2.0](LICENSE-APACHE), at your option.
Unless you state otherwise, any contribution you intentionally submit for inclusion in this
repository, as defined in the Apache-2.0 licence, is licensed on those same terms, with no
additional conditions.

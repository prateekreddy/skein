# A test that has not pinned its paths refuses to run

**Decision.** In a test process, skein's two root paths have no default. `$SKEIN_HOME` and
`$SKEIN_FLEET_ROOT` must be set to the test's own directories; a test that resolves either without
setting it panics instead of falling back to the real one. Every test must also pass alone, in a
process with no neighbours.

**Date.** 2026-09-05 to 2026-09-07, over three incidents.

**Decided by.** Settled by the incidents below.

**Why.** On a machine that runs skein, the fallback paths are the live fleet and the live store, and
the code under test is the code that operates both. Any default path in a test is a live action.

- Five tests set `$SKEIN_HOME` and not `$SKEIN_FLEET_ROOT`. Harmless until an agent's address moved
  to a function that reads the fleet root, which then defaulted to the live one: the tests ran their
  scripts at fleet scope, overwrote four installed scripts with uncommitted working-tree versions,
  and left two fleet agents running side by side.
- A fixture that set neither variable wrote a `resume.log` into the live store's per-box state,
  through the store path's fallback. Deleted, it came back within the hour from an ordinary
  `cargo test`. No search for tests that set `SKEIN_HOME` could have found it.
- Running every test in its own process then found fifteen that passed only on a neighbour's leaked
  `$SKEIN_HOME`, two of them containment tests computing paths inside the live store. A parallel
  run samples one interleaving; a green suite is not evidence anything is pinned.

The marker that says "this is a test" comes from cargo's `[env]` table, so a plain `cargo test`
carries it with nothing to export — deliberately, because the write came from a run by someone told
to export nothing. `cfg!(test)` was rejected: it is false inside the library when the library is
linked into a `tests/*.rs` binary, which is where the integration suites that drive the most
machinery run.

**Pinning the default is refused too** (SKEIN-676, SKEIN-789, 2026-12-14). Eleven unit tests
satisfied the guard by setting `$SKEIN_FLEET_ROOT` to `/boxes`, so they could assert the strings
production builds on a real fleet. None of them opened a path, and what kept it so was a comment —
so the next test copied from them could stat or write the live fleet and nothing would object, the
same absence that matches no grep. Two rules were weighed:

- a marker that the path-opening calls refuse — only as good as the list of calls that check it,
  and a call left off that list is invisible, which is the defect this record exists to stop;
- refusing the default at its one source — chosen. Every fleet path skein opens is derived from
  `util::fleet_root`, so a test that pins `/boxes` (or `/boxes/`, or a symlink to it) is refused
  before any path-opening call can be reached, in the test process and in any `skein` or
  `skein-server` it spawns, which inherit the marker.

A test that asserts the default's literal — `.skein/private`, which box-session.sh's `--tmpfs`
covers; the `-boxes-…` transcript slug; the root bootstrap.sh's kit heredoc carries — compares
against `util::DEFAULT_FLEET_ROOT`, a constant it never puts in the environment. Everything else
points at a temp-dir fixture. It is a refusal rather than a convention because a refusal cannot be
copied wrongly.

What it does not reach: a test that writes a literal `/boxes/…` path itself, bypassing
`fleet_root`; and a shell or Python script a test runs with `$SKEIN_FLEET_ROOT` empty, which those
scripts default to `/boxes` on their own (`src/plugin/bin/skein-mcp`, `src/plugin/bin/skein-job`).

**Rules out.**

- A fallback to a real path from any test process.
- Trusting a green parallel run as evidence of isolation.
- A test pinning `$SKEIN_FLEET_ROOT` at the live default to assert a string, however harmless the
  test that does it today.

**Enforced at.**

- `src/util.rs` — `fleet_root` refuses, in a test, an unset `$SKEIN_FLEET_ROOT` and one
  pinned at the default (`names_the_fleet_root`).
- `src/config.rs` — `skein_home` refuses an unset `$SKEIN_HOME` in a test.
- `src/fleet/containers.rs` — `docker_program` refuses a test that names no docker
  (`$SKEIN_TEST_DOCKER`). The live daemon is reached through its socket, not under the fleet root
  (SKEIN-1408).
- `.cargo/config.toml` — `$DOCKER_HOST` and `$SKEIN_BOX_DOCKER`, forced to a place where nothing can
  be: a test that runs `docker` itself, and one that starts a box and runs it there, reach no daemon
  until they name a stub (SKEIN-2055). A test that clears its child's environment, or talks to the
  socket itself, is not covered. Two tests use a real daemon, both ignored but in
  `image/docker-check.sh`, whose daemon is in the image it booted.
- `src/place/mod.rs` — `may_change_this_machine`, the one question asked before skein changes what
  neither path moves. A test's skein, and a server or command a test started, may not, unless the
  test has installed a stand-in. Asked before the Docker watchdog looks, `daemon.json` is written, a
  package is installed, a filesystem quota is set, the cockpit's default port is held, and a login
  is moved in or out of the home of the person running the suite.
- `src/fleet/boxcgroup.rs` — `Kernel::over`: a run over a tree that is not the machine's sets no
  property on the user manager's slices.
- `src/util.rs` — `cgroup_root` refuses a test that names no cgroup root
  (`$SKEIN_TEST_CGROUP_ROOT`), or names the machine's. The cgroup tree is the kernel's, not under
  the fleet root, and a test server's unowned pass offered every real box's empty cgroup to `rmdir`
  (SKEIN-1840).
- `src/util.rs` — `in_test`, the predicate the guards read.
- `src/util.rs` — `DEFAULT_FLEET_ROOT`, the literal a test compares against instead.
- `.cargo/config.toml` — the marker every test carries, whichever runner starts it.
- `.config/nextest.toml` — the runner of the `test` gate, which gives every test a process of its own.
- `tools/fleet-pin-check.py` — its value clause refuses a literal pin of the default, which a
  script child would otherwise take as given.

// The `skein-server` a browser suite drives, started once here instead of seven times.
//
// Six browser suites and `attach.mjs` each carried their own `startServer`: same spawn, same
// `door.close()`, same 100×100ms poll, same `srv.kill(); throw` — and the same three paragraphs of
// comment pasted with them, so the subtle part (the inherited socket) was explained six times and
// owned by nobody. What actually differed between the copies was the environment, which is the one
// thing that belongs to a suite: its registry, its stubbed `sbx`, its fake GitHub. So that is the
// argument, and everything around it lives here.
//
// `lift.mjs` already makes this case for `openDoor` and `serverBinary` — one copy of a subtle thing
// beats six — and then the code around them was copied anyway.
import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { serverBinary } from "../lift.mjs";
import { fixtureScopes, quiesceOnExit } from "./leaks.mjs";
import { writeExecutable } from "./executable.mjs";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");

/**
 * The GitHub credential every suite's server runs on.
 *
 * Shaped like one (`gho_`) and worth nothing: the only GitHub these suites reach is the stub their
 * own `SKEIN_GITHUB_API` names, and it never looks at the header. It is spelled out in the value so
 * that a token turning up in a log, a fixture or a request trace says what it is.
 */
export const FIXTURE_GH_TOKEN = "gho_fixture_not_a_real_credential";

/**
 * The file a fixture home is stamped with, so a box seeded from one can be told from a box seeded
 * from a real one.
 *
 * Absence is not the same evidence. `src/box-session.sh` skips a seed path it cannot find
 * (`[ -e "$HOME/$rel" ] || continue`), so an empty home leaves the box with nothing seeded at all —
 * which is indistinguishable from a launch that never reached the seed loop, and would let the
 * check in `onboarding.mjs` pass for a box that never started. A file that could only have come
 * from here makes the copy itself observable.
 *
 * Written twice, because the two copies now answer opposite questions (SKEIN-1235). The one in
 * `.profile`, which the launcher still seeds whole, must arrive: it is the evidence that the box
 * was seeded from this home. The one in `.claude` must NOT: a new box's `~/.claude` holds the login
 * and skein's own defaults, and nothing else of the home it was started from.
 */
export const FIXTURE_HOME_SENTINEL = "seeded-from-a-ui-fixture-home";

/** The deepest directory that contains both paths. */
function commonAncestor(a, b) {
  const x = path.resolve(a).split("/");
  const y = path.resolve(b).split("/");
  let i = 0;
  while (i < x.length && i < y.length && x[i] === y[i]) i++;
  return x.slice(0, i).join("/") || "/";
}

/**
 * The `HOME` this suite's server runs on: a directory inside the suite's own fixture, holding a
 * `.claude` with [`FIXTURE_HOME_SENTINEL`] in it, a `.profile` naming it, and nothing else.
 *
 * **Unpinned, `$HOME` is the home of whoever ran the suite, and a box start copies it whole**
 * (SKEIN-657). `src/box-session.sh` seeded each box from `$HOME` — `.claude` and `.claude.json`
 * until SKEIN-1235, `.codex` until SKEIN-1511, and still `.gitconfig`, `.bashrc`, `.profile` — with
 * `cp -a "$HOME/$rel" "$mine" 2>/dev/null || { …; exit 1; }`, so the copy is not merely wasteful,
 * it is *fatal to the launch* when it returns non-zero. Measured while writing this: `du -sh
 * ~/.claude` on the box this was fixed on said 463 MB, and the copy of it that landed in one
 * `onboarding.mjs` box summed to 477.9 MB — per box, and `review.mjs` starts four. The rest is
 * SKEIN-657's diagnosis rather than this file's: that directory loses files while it is being
 * read (backup rotation and Claude Code's write-to-temp-then-rename of its session keys, five in
 * 120 seconds on a quiet machine), `cp -a` returns 1 when a source file disappears between
 * readdir and stat, and a paired-arm run with the churn moved outside `$HOME/.claude` and the
 * load otherwise identical was green 3/3 where it had been red 3/3.
 *
 * **And the copy is the smaller half.** With `$HOME` unpinned, `box-session.sh` binds
 * `~/.local`, `~/.cargo`, `~/.rustup` and `~/.npm` read-WRITE into the box it starts, binds
 * `~/.claude/sessions` read-write, and reconciles
 * credentials back into `~/.claude/.credentials.json` — all of them the runner's own, in a test
 * (SKEIN-681). `tests/fleet_launch/` reached this conclusion first and says it plainest: "`sbx
 * exec` here means 'run it on this machine', so a box placed over the real `$HOME` is a box
 * driving the developer's own home directory".
 *
 * **Derived from the two pins rather than taken as an argument**, for the reason this file already
 * gives about the credential: what a suite has to remember, a new suite forgets, and the direction
 * it forgets in is silent. Every suite that starts a server already says where its fixture is,
 * twice — `SKEIN_HOME` for the store and `SKEIN_FLEET_ROOT` for the fleet — and in every one of
 * them those are siblings inside one `mkdtempSync` directory. Their common ancestor is that
 * directory; the home goes beside them, which also means it can never contain the fleet root, and
 * so can never trip `box-session.sh`'s refusal of a box root under `$HOME`.
 *
 * **It refuses rather than guessing.** A suite that pins neither, or one whose two pins share only
 * `/` or `/var/tmp`, would otherwise be handed a home shared with every other suite on the box, or
 * the runner's own — which is the bug, arrived at through the code that exists to prevent it. The
 * same shape as `leaks.mjs` refusing to run when it derives no fixture names.
 *
 * Nothing else is seeded, deliberately. A box's git identity is written by provisioning rather
 * than read from a seeded file (`src/fleet.rs`: `git config --global --get user.name … ||
 * git config --global user.name …`), and `.bashrc`/`.profile` decide nothing any suite
 * asks about — so seeding them would be asserting that they matter.
 */
function fixtureBase(env) {
  const store = env.SKEIN_HOME;
  const fleet = env.SKEIN_FLEET_ROOT;
  const refuse = why => {
    throw new Error(
      `startServer cannot place a fixture HOME for this suite: ${why}. Pin SKEIN_HOME and ` +
        "SKEIN_FLEET_ROOT at two siblings inside the suite's own fixture directory — without them " +
        "the server would seed its boxes from, and bind ~/.local and ~/.cargo read-write out of, " +
        "the home of whoever ran the suite (SKEIN-657, SKEIN-681)",
    );
  };
  if (!store || !path.isAbsolute(store)) refuse("SKEIN_HOME is not an absolute path");
  if (!fleet || !path.isAbsolute(fleet)) refuse("SKEIN_FLEET_ROOT is not an absolute path");
  const base = commonAncestor(store, fleet);
  if (base.split("/").filter(Boolean).length < 2) {
    refuse(`SKEIN_HOME and SKEIN_FLEET_ROOT share only ${base}, which is not a fixture directory`);
  }
  if (base === path.resolve(store) || base === path.resolve(fleet)) {
    refuse("SKEIN_FLEET_ROOT and SKEIN_HOME are nested rather than siblings, so there is no " +
      "directory beside both of them to put a home in");
  }
  return base;
}

/**
 * The port the fleet's own cockpit listens on — `fleet::server_sandbox_port`'s default
 * (src/fleet/install.rs), and the one every bookmark of the live cockpit names.
 *
 * A suite's server must never be handed it as the port of the doorway it supervises (SKEIN-1290).
 * `heal_fleet` starts that doorway at boot, as `server-doorway.py <$SKEIN_SERVER_PORT>` in a tmux
 * session under the fixture's fleet root, and with the variable unset it is this number: on a
 * machine where the live cockpit holds the port the fixture's doorway fails to bind and respawns
 * every two seconds for the life of the suite, and on one where it does not, a fixture server sits
 * where the owner's browser expects the real one.
 */
export const LIVE_COCKPIT_PORT = 7878;

/**
 * The disk every suite's server reads unless the suite pins its own: `$SKEIN_TEST_DISK`, as
 * `<total> <used> <available>` in MiB (`util::test_disk`, SKEIN-1632). It is half full, with
 * about 470 GB available.
 *
 * **Unpinned, a suite's server measures the machine running the suite** (SKEIN-1637). A fixture
 * is a directory on the real disk (`/var/tmp/skein-uifix`), so `df` on it gives that machine's
 * fullness. Every path reads it: the health report's fleet-disk row, the fleet's resource
 * figures, and the free space a migration measures. On a machine past 85% the server's disk watch
 * mailed a real fleet-disk warning into a fixture box's inbox, and the health banner of any suite
 * that loads `/api/health` showed the disk failing. Whether such a suite passed depended on how
 * full the machine was.
 *
 * Honoured only by a debug build under the test marker, which `lift.mjs` sets on every suite
 * process, so a server built for release ignores it. To read the real `df` again, a suite passes
 * `SKEIN_TEST_DISK: ""`, and `hatches.mjs` checks both cases.
 */
export const ROOMY_TEST_DISK = "1000000 500000 480000";

/** A loopback port nothing was listening on a moment ago, asked of the kernel. */
function freePort() {
  return new Promise((resolve, reject) => {
    const s = net.createServer();
    s.once("error", reject);
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
  });
}

/** [`fixtureBase`]'s home: `server-home` inside the fixture, stamped with the sentinel. */
function fixtureHome(base) {
  const home = path.join(base, "server-home");
  fs.mkdirSync(path.join(home, ".claude"), { recursive: true });
  fs.writeFileSync(
    path.join(home, ".claude", FIXTURE_HOME_SENTINEL),
    "Written by tests/ui/harness/server.mjs. A box carrying this file was seeded from a UI\n" +
      "fixture's home rather than from the home of whoever ran the suite.\n",
  );
  fs.writeFileSync(
    path.join(home, ".profile"),
    `# ${FIXTURE_HOME_SENTINEL}: written by tests/ui/harness/server.mjs, and seeded into every box\n`,
  );
  // The agent CLI a box this server launches runs: a stand-in, on every machine (SKEIN-1312).
  // Replaced by rename, never written over: this runs on every `startServer`, and a suite that
  // starts several on one fixture rewrites a file an earlier server's processes may be running,
  // which is `ETXTBSY` (SKEIN-1465, `executable.mjs`).
  const bin = path.join(home, ".local", "bin");
  fs.mkdirSync(bin, { recursive: true });
  for (const executable of BOX_AGENT_EXECUTABLES) {
    writeExecutable(path.join(bin, executable), fixtureBoxAgent(executable));
  }
  return home;
}

/**
 * What a box's agent session prints first when it is the fixture's stand-in, and not a real CLI.
 *
 * **A box's agent is the first `<executable>` on the box's PATH, and that was whatever the runner
 * had** (SKEIN-1312). `agent_session_shell` (src/sandbox.rs) runs `command -v claude` inside the
 * box, and the box's PATH is `box_path` in src/box-session.sh — `$HOME/.local/bin` first, then
 * `/usr/local/share/npm-global/bin`, with `$HOME` the launcher's, which is this server's. On a dev
 * box the second of those holds the real CLI, so `onboarding.mjs`'s box started it, under a fixture
 * home, with its first-run screen on the page; on a CI runner there is none and the session fell to
 * "not installed" and a shell. One suite, two different paths, decided by the machine.
 *
 * So the server's home carries a stand-in in `.local/bin`, which is first on that PATH and which
 * `box-session.sh` overlays into every box (`overlay_paths`), and the box runs it everywhere. It
 * says what it is, then stays up the way an agent does, so the session and its attach behave as a
 * box's do. The fixture's path is in its argv (`$0`), so the leak check can name it.
 */
export const FIXTURE_BOX_AGENT = "skein-fixture-box-agent";
/** The executables `src/runtime.rs` names (`RuntimeInfo::executable`), one stand-in each. */
const BOX_AGENT_EXECUTABLES = ["claude"];
function fixtureBoxAgent(executable) {
  return "#!/bin/sh\n# Written by tests/ui/harness/server.mjs: the agent CLI a box started by a UI suite's\n" +
    "# server finds first on its PATH. It runs nothing and says so (SKEIN-1312).\n" +
    `echo "${FIXTURE_BOX_AGENT}: ${executable} in this box is the UI fixture's stand-in, not the real CLI"\n` +
    'while :; do read -r _ || sleep 1; done\n';
}

/**
 * The directory every bare `tmux` a suite's server runs puts its default socket in — the fixture's
 * own, and short, because a unix socket path cannot exceed 108 bytes and tmux appends
 * `tmux-<uid>/default` to it (`updatestall.mjs` measured the same limit and chose the same name).
 */
function fixtureTmuxDir(base) {
  const dir = path.join(base, "t");
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  return dir;
}

/**
 * **A fleet that has Claude Code rolled out**, so a box this suite starts goes past
 * `versions::ensure_claude` instead of fetching the floor from npm and testing skein's mod against
 * it (SKEIN-1382): on CI the onboarding suite's first start did exactly that, reached the registry,
 * and failed the test it could not run in a fixture. The entry is laid out as npm lays one out,
 * the package under `lib/node_modules` and `bin/claude` a relative link into it, because a start
 * hands over only an entry a box can be given (`versions::cli_is_bindable`, SKEIN-1967): an empty
 * directory reads as no rollout, and the start goes to fetch one. The box still runs the fixture's
 * agent. A record the suite wrote itself is left alone.
 */
function plantClaudeRollout(env) {
  const record = path.join(env.SKEIN_HOME, "versions.json");
  if (fs.existsSync(record)) return;
  const floor = fs.readFileSync(path.join(REPO, "src", "claude-code.version"), "utf8").trim();
  const entry = `claude@${floor}`;
  const at = path.join(env.SKEIN_FLEET_ROOT, ".skein", "depot", "agent-cli", entry);
  const pkg = "@anthropic-ai/claude-code";
  const program = path.join(at, "lib", "node_modules", pkg, "bin", "claude.exe");
  fs.mkdirSync(path.dirname(program), { recursive: true });
  fs.writeFileSync(program, `#!/bin/sh\necho '${floor} (Claude Code)'\n`, { mode: 0o755 });
  fs.mkdirSync(path.join(at, "bin"), { recursive: true });
  // Replaced rather than made: a suite that starts a second server on one fleet root, with a fresh
  // `SKEIN_HOME`, finds the entry already planted, and the link is the one part that cannot be
  // written over.
  const link = path.join(at, "bin", "claude");
  fs.rmSync(link, { force: true });
  fs.symlinkSync(`../lib/node_modules/${pkg}/bin/claude.exe`, link);
  fs.mkdirSync(env.SKEIN_HOME, { recursive: true });
  fs.writeFileSync(record, JSON.stringify({ current: { claude: { entry, previous: null, at: 0 } } }));
}

/**
 * Start a `skein-server` on `door` and wait until it answers.
 *
 * `door` is the open listening socket from `openDoor` — not a port number. `env` is what this
 * suite's fixture needs on top of the caller's own environment; `token` is the fixture's API token,
 * omitted by a suite that runs with `SKEIN_NO_API_AUTH`. Resolves `{srv, log}`, where `log()` is
 * everything the server has said on stdout and stderr so far.
 *
 * **`SKEIN_IN_FLEET` was stripped here too, and is not any more** (SKEIN-643). It is set in every
 * skein box, which is where the work on this project happens — so a suite run by hand inside a box
 * started a server that believed it was the fleet's own cockpit. `sbx ls` was then not asked at all
 * ("which boxes exist is read from their placement records instead"), and `onboarding.mjs`'s check
 * that health reports sbx as `satisfied` failed on a machine where sbx answers perfectly well. It
 * read as a FLAKE rather than as a bug — the same tree, two answers, decided by an ambient variable
 * neither run mentions.
 *
 * SKEIN-521 then deleted the deployment that variable chose between, and nothing has read it since.
 * The strip went with it rather than being kept as insurance: a fixture that removes a value no
 * code consults asserts that it decides something, and if the name were ever given a real meaning
 * again, a silent strip is how these suites would go on disagreeing with production. What survives
 * the variable is the lesson — **a fixture that pins two of the three things its question depends
 * on has pinned two thirds of it**, which is why `SKEIN_HOME` and `SKEIN_FLEET_ROOT` are a suite's
 * own business and the credential below is this file's.
 *
 * **The GitHub credential is pinned to [`FIXTURE_GH_TOKEN`], and it cost a red master to learn**
 * (SKEIN-621). The server's GitHub calls find a credential in `$GH_TOKEN`, then `$GITHUB_TOKEN`
 * (`gitgate::environment_token`), then the stored tokens, then `gh auth token` — the order is
 * `host_credential` in `src/gitgate/host.rs`, and `credential_for_repo` for a call about one
 * repository. Every skein box exports a `GH_TOKEN`, so on a box a suite runs on the *developer's*
 * credential and passes. The PR-queue suites did exactly that, and the first time CI ran them, on
 * a runner with no token, `actfail`, `connections` and `review` all failed with an empty queue:
 * 16 of 25, 4 of 8 and 62 of 82 checks. Removing `$GH_TOKEN` and `$GITHUB_TOKEN` on an otherwise
 * untouched box reproduced all three exactly. Those suites went with the queue (SKEIN-1735); the
 * lesson is about any suite whose server asks GitHub.
 *
 * A suite pins `SKEIN_GITHUB_API` at a stub and then has to pin the credential that stub is asked
 * with, or it has pinned half the question — the same sentence as the paragraph above. Pinning it
 * here also means no suite can reach the real api.github.com carrying a real token: the value is
 * not a credential anywhere.
 *
 * A suite that wants the no-credential case says `GH_TOKEN: ""` in its own `env` — empty is "no
 * token" to the reader above, which skips a blank value rather than treating it as one. **That is
 * the first of four sources and not the whole chain**: `host_credential` falls through to the
 * stored read token, then any write PAT, then `gh auth token` from `$PATH`. A fresh `$SKEIN_HOME`
 * empties the two stored ones; `gh` needs a stub on the suite's `$PATH`, or on a machine where
 * somebody has run `gh auth login` the server is quietly handed that credential and the suite
 * asserts nothing while passing. `hatches.mjs` closes all four and demonstrates the last one.
 *
 * **The hatch and the pin are both checked by `tests/ui/hatches.mjs`** — because the order they
 * depend on is invisible where it matters. The pin is an assignment here and the escape is the
 * `...env` spread ten lines below; a `childEnv.GH_TOKEN = …` written after the spread instead of
 * before turns the documented hatch into a no-op, and it breaks in exactly one direction: the suite
 * asking for the no-credential case gets a credential and goes green (SKEIN-624).
 *
 * serverBinary() only builds when run by hand; under `cargo test` the binary arrives pre-built via
 * SKEIN_SERVER_BIN, because a nested cargo fighting the outer one for the build lock is the load
 * that made the review suite flake (SKEIN-119 — the story is on `serverBinary` in lift.mjs).
 *
 * The port arrives as an OPEN listening socket rather than a number — `openDoor` in lift.mjs says
 * why (SKEIN-443). `door.stdio` puts that descriptor at 3 in the child and `door.env` says one was
 * passed; no `SKEIN_ADDR` goes with it, because a server handed a socket reports where the socket is
 * bound instead of binding anywhere of its own (`listen` in src/bin/skein-server/main.rs, through
 * `doorway::inherited`).
 *
 * **Everything this run starts is stopped on the way out, and `srv.kill()` was never that**
 * (SKEIN-645). Two gaps, and each one alone is enough to leak:
 *
 * - `srv.kill()` sits at the top level of a suite, after the last check. A throw before it — a
 *   browser that will not launch, a `page.goto` that times out, a `mustSee` outside a `check` — or
 *   a Ctrl-C skips it entirely, and node runs no `exit` handler for SIGINT at all.
 * - It would not be enough if it always ran. The tmux server is **not** `skein-server`'s child:
 *   the server starts a detached session at `<fleet>/.skein/server.tmux` (`fleet::server_tmux_sock`)
 *   whose window is door.sh's `skein_door_pane` loop, `while [ -f <doorway> ]; do … done`, and that loop
 *   outlives whatever started it. Measured: a *passing* `smoke.mjs` left three processes behind —
 *   the tmux server, the loop, and the python it had just respawned.
 *
 * Those three do stop when the fixture is deleted, because deleting it takes the loop's condition
 * with it. That is precisely why the leak was invisible until it mattered: a suite keeps its
 * fixture when it FAILS, deliberately (SKEIN-590), so the loop's condition survives and the
 * supervisor restarts a python every two seconds for ever. Four tmux servers between two and nine
 * hours old were counted that way, and 122 processes older than half an hour on one box.
 *
 * So the fixture directory is left exactly as the suite wants it and the processes go regardless —
 * the same division `Scratch` makes in `tests/common/mod.rs`, where `quiesce` runs on every path
 * and only the removal is conditional. `fixtureScopes` says why the kill cannot reach another
 * agent's run.
 */
export async function startServer({ door, env = {}, token = "", cwd = REPO, tries = 100, program = null, ready = "/api/boxes" }) {
  const { port } = door;
  // First, so a suite that pinned neither path is refused before anything is written or started.
  const base = fixtureBase(env);
  plantClaudeRollout(env);
  // Built rather than spread inline, so the replacement below is visible at the spawn. A suite that
  // wants a different credential passes one in its own `env`, which still wins — this drops only
  // what was inherited from whoever typed the command.
  const childEnv = { ...process.env, ...door.env };
  // `$GITHUB_TOKEN` goes and `$GH_TOKEN` is replaced, in that order, because the reader takes the
  // first of the two that is set: leaving `$GITHUB_TOKEN` behind would put the caller's own
  // credential back the moment a suite asked for the no-token case with `GH_TOKEN: ""`.
  delete childEnv.GITHUB_TOKEN;
  childEnv.GH_TOKEN = FIXTURE_GH_TOKEN;
  // The warden, at an address where nothing listens. The server asks one at boot, and it carries
  // `$SKEIN_TEST` from cargo's `[env]` table into here — so `warden_client` refuses it the default
  // rather than letting it ask whatever warden the machine running the suite can reach, which is
  // the owner's on any machine running one (SKEIN-762). Port 1 on loopback is refused by the kernel
  // before a packet leaves the machine.
  //
  // Before the spread and therefore overridable, for `$GH_TOKEN`'s reason: a suite that stands up
  // its own fake warden says so in its own `env`, and what is being ruled out is the AMBIENT one.
  childEnv.SKEIN_WARDEN = "127.0.0.1:1";
  // GitHub, likewise, where nothing listens: the server's GitHub tick reads CI for every repo with a
  // GitHub remote at boot (`ci::watch_pass`, SKEIN-1554), and `github::api_base` refuses an unpinned
  // test process by panicking on that thread. Before the spread: a suite with a stub names it.
  childEnv.SKEIN_GITHUB_API = "http://127.0.0.1:1";
  // And docker where nothing is (SKEIN-1408): a stop or destroy the page asks for runs the box's
  // docker teardown, `docker rm -f` included, and the server's unowned-container pass asks docker at
  // boot. `fleet::docker_program` refuses a test process that names no docker, and the machine's
  // own daemon is never this suite's. `/dev/null` is not a directory, so nothing can be there.
  // Before the spread: a suite with a fake docker of its own names it.
  childEnv.SKEIN_TEST_DOCKER = "/dev/null/docker";
  // And the cgroup tree where nothing is (SKEIN-1840): the same unowned pass removes the empty
  // cgroups of boxes the fleet does not list, and this suite's fleet lists none of this machine's.
  // A stop writes the box's `cgroup.kill`. `util::cgroup_root` refuses a test process that names no
  // root, and refuses one that names the machine's. Before the spread, for the docker pin's reason.
  childEnv.SKEIN_TEST_CGROUP_ROOT = "/dev/null/cgroup";
  // **`$SKEIN_LISTEN_INHERITED_ONLY` goes, and it is the pin the block above says to write when a
  // name is given a real meaning again** (SKEIN-962). It now has one: `apiauth` reads it to decide
  // where `$SKEIN_NO_API_AUTH` is refused, so a server carrying it and the switch serves nothing
  // but the refusal.
  //
  // And it is ambient in a box, for the same reason `$SKEIN_IN_FLEET` was: `src/server-doorway.py`
  // sets it on the cockpit it execs, a box session is started by that cockpit, and the environment
  // comes down with it — `env | grep SKEIN_LISTEN` in a box in this fleet answers `=1`. So a suite
  // run by hand in a box started a server that believed it was the fleet's own cockpit, which is
  // SKEIN-643's story repeated with a live variable: `attach.mjs` runs with `SKEIN_NO_API_AUTH` and
  // died on `server never came up`, on a machine where nothing was wrong with the server.
  //
  // Before the spread, like the warden: what is ruled out is the AMBIENT value, and a suite that
  // means to say it is the fleet's cockpit still can. `hatches.mjs` checks both halves.
  delete childEnv.SKEIN_LISTEN_INHERITED_ONLY;
  // **And `$SKEIN_IN_BOX`, for the same reason and on purpose this time** (SKEIN-1086). The box
  // launcher exports it into every box so a `skein-server` a box starts refuses
  // `$SKEIN_NO_API_AUTH`; a suite run by hand in a box would otherwise get exactly that refusal.
  // Before the spread for the same reason as the line above, and `hatches.mjs` check 4 asserts both.
  delete childEnv.SKEIN_IN_BOX;
  // **And the runner's tmux goes** (SKEIN-1091). A suite run from a tmux pane — which is every run
  // in a skein box — carries `$TMUX`, and tmux obeys it over its default socket, so a bare `tmux`
  // the server ran (`fleet::detached_alive`'s `tmux has-session -t skein-update`, asked by
  // `update::settle` on every `/api/update`, before SKEIN-952 gave it `-S`) was a question put to
  // the runner's own tmux server, and `update::cancel`'s `kill-session` would have been an order to
  // it. `$TMUX_PANE` goes with it
  // because it names a pane there. `$TMUX_TMPDIR` is pinned at the fixture so the default socket a
  // bare `tmux` falls back to is one only this suite's server can have made. Before the spread, as
  // the lines above are: `updatestall.mjs` names a tmux directory of its own and has to win.
  delete childEnv.TMUX;
  delete childEnv.TMUX_PANE;
  childEnv.TMUX_TMPDIR = fixtureTmuxDir(base);
  // **The doorway the server supervises gets a port of its own, never the live cockpit's**
  // (SKEIN-1290) — see [`LIVE_COCKPIT_PORT`]. Before the spread, because `restart.mjs` names the
  // port its doorway is stamped with and has to win; the refusal after the spread is what stops any
  // suite, or the runner's own environment, putting the live port back.
  childEnv.SKEIN_SERVER_PORT = String(await freePort());
  // **The disk every reading answers with is [`ROOMY_TEST_DISK`], unless the suite pins its own**
  // (SKEIN-1637). Before the spread, because `diskask.mjs` pins figures of its own and has to win.
  // Empty means the real `df`, and the line after the spread is what makes that true.
  childEnv.SKEIN_TEST_DISK = ROOMY_TEST_DISK;
  // **And no git config of the person running the suite.** With nothing of a box's own, the
  // committer the server shows is the host's git config (`fleet::box_identity`), so a suite's server
  // would read and serve that person's name and email. CI's runner has none, which is what this
  // gives every machine. Before the spread, so a suite that needs a committer can name a config.
  childEnv.GIT_CONFIG_GLOBAL = "/dev/null";
  childEnv.GIT_CONFIG_SYSTEM = "/dev/null";
  childEnv.GIT_CONFIG_NOSYSTEM = "1";
  const spawnEnv = { ...childEnv, ...env };
  // `util::test_disk` panics on a value that is not three numbers, rather than falling back to the
  // real `df`. So the empty value a suite passes to ask for the real disk is removed here instead of
  // handed to the server.
  if (spawnEnv.SKEIN_TEST_DISK === "") delete spawnEnv.SKEIN_TEST_DISK;
  if (!/^[1-9][0-9]*$/.test(spawnEnv.SKEIN_SERVER_PORT || "") || Number(spawnEnv.SKEIN_SERVER_PORT) === LIVE_COCKPIT_PORT) {
    throw new Error(
      `startServer will not start a server whose fleet doorway would listen on ` +
        `${JSON.stringify(spawnEnv.SKEIN_SERVER_PORT ?? "")}: that is, or falls back to, ${LIVE_COCKPIT_PORT}, the ` +
        "live cockpit's port (SKEIN-1290). Say nothing and the harness picks a free one, or name another",
    );
  }
  // **After the spread, and the credential above is before it on purpose** — the two pins want
  // opposite things from a suite. A suite has a real reason to want no GitHub credential, so that
  // one is overridable and `hatches.mjs` checks the hatch opens. There is no such reason here: the
  // only `HOME` a suite could ask for instead is a real one, and asking for a real one IS the bug
  // (SKEIN-657, SKEIN-681). So this wins over whatever the suite said, and `hatches.mjs` checks it
  // by asking for the runner's home and being given the fixture's anyway.
  //
  // **On the child and not on this process**, which is why it is pinned here rather than by each
  // suite. Playwright resolves its browser from the SUITE process's `$HOME/.cache/ms-playwright`,
  // so a suite that replaced its own `HOME` dies at `browserType.launch: Executable doesn't exist
  // at <fixture>/.cache/ms-playwright/…` — observed, not guessed. The server is the process that
  // starts boxes, so the server is where the home belongs.
  spawnEnv.HOME = fixtureHome(base);
  // `program` is an argv to run in the server's place — `restart.mjs` runs the doorway, which then
  // runs the server — and it gets every pin above, because what it starts inherits them.
  const [bin, ...args] = program || [serverBinary()];
  const srv = spawn(bin, args, {
    cwd,
    stdio: door.stdio,
    env: spawnEnv,
  });
  // Our copy of the door goes now the child holds its own. Between the two the port was never
  // unbound, so no second lane could have been handed it.
  door.close();
  // Registered here rather than after the poll below, because the poll is where a suite most often
  // dies: `startServer` throws "server never came up" having already started a server that got far
  // enough to open its tmux session, and the caller's `srv.kill()` line is never reached.
  //
  // `env` and not `process.env`: the scope has to be this suite's own fixture paths, and the
  // ambient environment on this box carries `/tmp` paths belonging to everything else running here.
  quiesceOnExit(fixtureScopes(env), () => srv.kill());
  let log = "";
  srv.stdout.on("data", d => { log += d; });
  srv.stderr.on("data", d => { log += d; });
  const headers = token ? { Authorization: `Bearer ${token}` } : {};
  // The per-attempt deadline is not decoration: connecting now succeeds the moment the socket
  // exists, whoever is listening on it, because the kernel queues the connection. Without it the
  // first attempt would block for as long as a server that never accepts stays alive, and the
  // "never came up" sentence below — the one that carries the server's own stderr — would never be
  // reached.
  for (let i = 0; i < tries; i++) {
    // The log goes back with the process: the server narrates its failures on stderr (`skein:
    // reading acme: …` when a mirror cannot be made), and a suite that swallows that sentence makes
    // every downstream check fail without its diagnosis.
    try {
      const r = await fetch(`http://127.0.0.1:${port}${ready}`, { headers, signal: AbortSignal.timeout(2000) });
      if (r.ok) return { srv, log: () => log };
    } catch {}
    await new Promise(r => setTimeout(r, 100));
  }
  srv.kill();
  throw new Error(`server never came up on ${port}\n${log}`);
}

// What a person sends from the Mac for a route the host terminal's floor holds (SKEIN-1944): the
// request with the host's own credential, which the server minted into `home` as it started and
// the page never holds. A suite uses it to do what the page now only shows, so what follows still
// has the state it had when the page sent the request itself.
export async function asHost(base, home, method, route, body) {
  const token = fs.readFileSync(path.join(home, "private", "host-token"), "utf8").trim();
  const headers = { Authorization: `Bearer ${token}` };
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const r = await fetch(base + route, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  return { status: r.status, text: await r.text() };
}

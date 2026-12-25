import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  FIRST_RUN_STEPS, firstRunAccess, firstRunIdentity, firstRunIdentityBody, firstRunInstallUrl, firstRunInstalledOn,
  firstRunMachineProblem, firstRunNoRepos, firstRunOpens, firstRunPolls, firstRunSteps,
} from "../src/firstrun.mjs";

const states = walk => walk.steps.map(s => `${s.key}:${s.state}`);
const appIdentity = { id: "personal", name: "personal", credentials: [{ id: "app", kind: "app" }] };
const ready = { app_id: "123", app_ready: true, app_problem: "", identities: [appIdentity], credentials: [] };
const installed = { app_installed_on: ["octo", "acme"], repos: [
  { slug: "octo/one", credential: "app" }, { slug: "octo/two", credential: "app" },
  { slug: "acme/three", credential: "app" }, { slug: "solo/tok", credential: "tok-1" },
] };
const named = { name: "mac-studio", hostname: "sbx-1" };

// Broken by: a step ticked by anything but its own reading, or more than one step open at once.
test("a machine with nothing on it opens the first step and no other", () => {
  const walk = firstRunSteps({});
  assert.deepEqual(FIRST_RUN_STEPS.map(s => s.key), ["machine", "signin", "identity", "access", "repo", "box"]);
  assert.deepEqual(states(walk), ["machine:now", "signin:todo", "identity:todo", "access:todo", "repo:todo", "box:todo"]);
  assert.equal(walk.current, "machine");
  assert.equal(walk.left, 6);
  assert.match(walk.head, /^0 of 6 done/);
});

// Broken by: the walk reading steps in a fixed order of completion, so a later step done first
// (a repo added on the CLI) is not ticked.
test("each step ticks from its own reading, in any order, and the first not done is open", () => {
  const walk = firstRunSteps({ health: { logins: ["claude"] }, repos: [{ id: "r" }] });
  assert.deepEqual(states(walk), ["machine:now", "signin:done", "identity:todo", "access:todo", "repo:done", "box:todo"]);
  assert.match(walk.steps[1].note, /claude/);
  assert.match(walk.head, /^2 of 6 done/);
  const on = firstRunSteps({ machine: named, health: { logins: ["claude"] }, repos: [{ id: "r" }] });
  assert.deepEqual(states(on).slice(0, 3), ["machine:done", "signin:done", "identity:now"]);
  assert.match(on.head, /^3 of 6 done/);
});

// Broken by: the machine step ticked by the sandbox's hostname, which the server always reports,
// rather than by a name the person gave.
test("the machine step is done only once the person has named it, and says the name", () => {
  const unnamed = firstRunSteps({ machine: { name: null, hostname: "sbx-1" } });
  assert.equal(unnamed.current, "machine");
  const walk = firstRunSteps({ machine: named });
  assert.equal(walk.steps[0].state, "done");
  assert.match(walk.steps[0].note, /Called mac-studio/);
});

// Broken by: a name the owner claim cannot carry let through (a space, a colon), or a good one
// refused; the same rule as fence::machine_name_problem.
test("a machine name is letters, digits, dot, dash and underscore", () => {
  assert.equal(firstRunMachineProblem(" mac-studio "), "");
  assert.equal(firstRunMachineProblem("m3_max.local"), "");
  assert.match(firstRunMachineProblem("Mac Studio"), /no spaces/);
  assert.match(firstRunMachineProblem("a:b"), /letters, digits/);
  assert.match(firstRunMachineProblem(""), /Give this machine a name/);
  assert.match(firstRunMachineProblem("x".repeat(64)), /at most 63/);
  assert.equal(firstRunMachineProblem("x".repeat(63)), "");
});

// Broken by: counting an archived repo, or opening on the walk with a box on the board.
test("an archived repo does not count, and a board with a box opens on the Inbox", () => {
  const walk = firstRunSteps({ machine: named, repos: [{ id: "old", archived: true }], boxes: [] });
  assert.equal(walk.steps[4].state, "todo");
  assert.equal(walk.steps[5].state, "todo");
  assert.equal(firstRunOpens([], true), true);
  assert.equal(firstRunOpens([{ name: "y" }], true), false);
  assert.equal(firstRunOpens([], false), false, "nothing is decided before the fleet has been read");
});

// Broken by: the App counting as done because it is set up, before GitHub lists an installation.
test("an identity holding the App waits until the App is installed, then moves on", () => {
  const base = { machine: named, health: { logins: ["claude"] }, grants: ready };
  const waiting = firstRunSteps(base);
  assert.equal(waiting.current, "access");
  assert.equal(waiting.access.kind, "waiting");
  assert.equal(firstRunPolls(waiting), true);
  const empty = firstRunSteps({ ...base, listing: { repos: [], notes: [], app_installed_on: [] } });
  assert.equal(empty.access.kind, "waiting", "no installation is not an installation");
  const done = firstRunSteps({ ...base, listing: installed });
  assert.equal(done.access.kind, "app");
  assert.deepEqual(done.access.owners, ["octo", "acme"]);
  assert.equal(done.current, "repo");
  assert.equal(firstRunPolls(done), false);
  assert.match(done.steps[3].note, /installed on octo, acme/);
});

// Broken by: the link being the owner's own list of Apps again (SKEIN-1709), which does not list an
// App an organisation owns; or a URL the server did not make drawn as the link.
test("the waiting App links to its own install page, and only to one", () => {
  const app = "https://github.com/apps/skein-test-app/installations/new";
  const step = install => firstRunAccess({ ...ready, app_install_url: install }, null, false);
  assert.equal(step(app).kind, "waiting");
  assert.equal(step(app).install, app);
  assert.equal(step("").install, "", "no name known is no link");
  for (const bad of ["https://github.com/settings/apps", "https://evil.example/apps/x/installations/new",
    "https://github.com/apps/x/installations/new\"><script>", "javascript:alert(1)", "https://github.com/apps/../installations/new"])
    assert.equal(firstRunInstallUrl(bad), "", bad);
});

// Broken by: "installed" read from the repositories the App lists (SKEIN-1606): an installation
// given no repository yet lists none, and the step waited for ever.
test("an installation with no repository is an installation", () => {
  const bare = { repos: [], notes: [], app_installed_on: ["octo"] };
  assert.deepEqual(firstRunInstalledOn(bare), ["octo"]);
  const walk = firstRunSteps({ machine: named, health: { logins: ["claude"] }, grants: ready, listing: bare });
  assert.equal(walk.access.kind, "app");
  assert.equal(walk.current, "repo");
  // And a listing of repositories with no installation count is not read as one.
  assert.deepEqual(firstRunInstalledOn({ repos: [{ slug: "solo/tok", credential: "app" }] }), []);
  assert.deepEqual(firstRunInstalledOn(null), []);
});

// Broken by: the step reading only the App's identity or the first (SKEIN-1606): a token under a
// second identity left the step open.
test("a write token under any identity is done, not only the first one's", () => {
  const two = { app_id: "", app_ready: false, credentials: [{ id: "t2", label: "work token" }],
    identities: [{ id: "personal", name: "personal", credentials: [] }, { id: "work", name: "work", credentials: [{ id: "t2", kind: "classic" }] }] };
  const a = firstRunAccess(two, null, false);
  assert.deepEqual([a.kind, a.done, a.label, a.identity], ["token", true, "work token", "work"]);
  const walk = firstRunSteps({ machine: named, health: { logins: ["claude"] }, grants: two });
  assert.equal(walk.steps[3].state, "done");
  assert.match(walk.steps[3].note, /work token, under work/);
  // The App under a second identity, installed, is done too.
  const app = { ...ready, identities: [{ id: "a", name: "a", credentials: [] }, appIdentity] };
  assert.equal(firstRunAccess(app, installed, false).kind, "app");
});

test("an identity that does not hold the App is not done by a listing that names it", () => {
  const other = { ...ready, identities: [{ id: "w", name: "w", credentials: [] }] };
  assert.equal(firstRunAccess(other, installed, false).kind, "offer");
});

// Broken by: asking GitHub from any step but the open GitHub one, or before the App can mint.
test("the App is asked about only while the GitHub step is open and waiting", () => {
  assert.equal(firstRunPolls(firstRunSteps({ grants: ready })), false, "sign-in is the open step");
  const broken = { ...ready, app_ready: false, app_problem: "the GitHub App key is not at /home/agent/k.pem" };
  const walk = firstRunSteps({ machine: named, health: { logins: ["claude"] }, grants: broken });
  assert.equal(walk.access.kind, "broken");
  assert.match(walk.access.problem, /key is not at/);
  assert.equal(firstRunPolls(walk), false);
  assert.equal(firstRunPolls(null), false);
});

// Broken by: a read-only token counted as push access; the App kind mistaken for a token.
test("a write token is done, a read token is not, and reading only is a choice", () => {
  const tok = { app_id: "", app_ready: false, credentials: [{ id: "t1", label: "work token" }],
    identities: [{ id: "w", credentials: [{ id: "t1", kind: "fine_grained" }] }] };
  const a = firstRunAccess(tok, null, false);
  assert.deepEqual([a.kind, a.done, a.label], ["token", true, "work token"]);
  const readOnly = { identities: [{ id: "w", credentials: [{ id: "read", kind: "classic", reads_only: true }] }] };
  assert.equal(firstRunAccess(readOnly, null, false).kind, "none");
  assert.deepEqual([firstRunAccess(readOnly, null, true).kind, firstRunAccess(readOnly, null, true).done], ["skipped", true]);
  assert.equal(firstRunAccess({ app_id: "123", app_ready: true, identities: [{ id: "w", credentials: [] }] }, null, false).kind, "offer");
});

// Broken by: skipping the access step before an identity exists.
test("reading only does not tick the GitHub step without an identity", () => {
  const walk = firstRunSteps({ machine: named, health: { logins: ["claude"] }, skipped: true });
  assert.deepEqual(states(walk).slice(2, 4), ["identity:now", "access:todo"]);
});

test("the walk is about the identity holding the App, else the first", () => {
  assert.equal(firstRunIdentity({ identities: [{ id: "a", credentials: [] }, appIdentity] }).id, "personal");
  assert.equal(firstRunIdentity({ identities: [{ id: "a" }, { id: "b" }] }).id, "a");
  assert.equal(firstRunIdentity(null), null);
});

test("every step done reads as done", () => {
  const walk = firstRunSteps({ machine: named, health: { logins: ["claude"] }, grants: ready, listing: installed,
    repos: [{ id: "r" }], boxes: [{ name: "r-main" }] });
  assert.equal(walk.left, 0);
  assert.equal(walk.current, "");
  assert.equal(walk.head, "All done.");
});

// Broken by: ticking the last step for any row on the board, as it was before SKEIN-2084.
test("the last step is ticked once a box is up, and names one that is not", () => {
  const walk = boxes => firstRunSteps({ machine: named, health: { logins: ["claude"] }, grants: ready, listing: installed,
    repos: [{ id: "r" }], boxes });
  const step = boxes => { const w = walk(boxes).steps.at(-1); return [w.state, w.note]; };
  assert.deepEqual(step([{ name: "r-one", state: "starting", dir: "" }]),
    ["now", "r-one is starting. This step completes by itself once it is up."]);
  assert.deepEqual(step([{ name: "r-one", state: "failed", dir: "" }]),
    ["now", "r-one did not start. Opening it says why and starts it again."]);
  assert.deepEqual(step([{ name: "r-one", state: "failed", dir: "" }, { name: "r-two", state: "idle", dir: "/boxes/r-two/tree" }]),
    ["done", "1 box: r-two."]);
  // It came up once, so the step stays ticked when a later start of it runs or fails.
  assert.equal(step([{ name: "r-one", state: "failed", dir: "/boxes/r-one/tree" }])[0], "done");
});

// Broken by: sending an empty committer pair as a change, or accepting "Commits as" with no address.
test("the identity form sends a name, and a committer only when one was written", () => {
  assert.deepEqual(firstRunIdentityBody(" personal ", ""), { body: { name: "personal" } });
  assert.deepEqual(firstRunIdentityBody("work", "Ada Lovelace <ada@example.com>"),
    { body: { name: "work", commit_name: "Ada Lovelace", commit_email: "ada@example.com" } });
  assert.ok(firstRunIdentityBody("", "").problem);
  assert.ok(firstRunIdentityBody("w", "Ada").problem);
  assert.ok(firstRunIdentityBody("w", "<ada@example.com>").problem);
});

// Screen 15. What would make it fail: the choices shown while an earlier step is still open, or still
// shown once a repo is there; the identity's name not the one set up; or reading only opening the
// GitHub choice on a listing nothing can make.
test("with set-up done and no repo yet, the walk gives way to the two choices", () => {
  const tokened = { identities: [{ id: "personal", name: "personal", credentials: [{ id: "t", kind: "token" }] }], credentials: [{ id: "t", label: "laptop" }] };
  const base = { machine: named, health: { logins: ["claude"] }, grants: tokened };
  const none = firstRunNoRepos(firstRunSteps(base));
  assert.equal(none.head, 'Set up is done. Boxes use the GitHub identity "personal".');
  assert.equal(none.github.mode, "github");
  assert.match(none.github.note, /"personal" can reach/);
  assert.equal(firstRunNoRepos(firstRunSteps({ ...base, repos: [{ id: "r" }] })), null, "a repo is there");
  assert.equal(firstRunNoRepos(firstRunSteps({ ...base, repos: [{ id: "r", archived: true }] })).github.mode, "github", "an archived repo is not one");
  assert.equal(firstRunNoRepos(firstRunSteps({ ...base, machine: null })), null, "the machine step is open");
  const reading = firstRunNoRepos(firstRunSteps({ ...base, grants: { identities: [{ id: "personal", name: "personal", credentials: [] }] }, skipped: true }));
  assert.equal(reading.github.mode, "paste");
  assert.match(reading.github.note, /cannot push/);
});

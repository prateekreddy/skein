import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  FIRST_RUN_STEPS, firstRunAccess, firstRunIdentity, firstRunIdentityBody, firstRunInstalledOn,
  firstRunOpens, firstRunPolls, firstRunSteps,
} from "../src/firstrun.mjs";

const states = walk => walk.steps.map(s => `${s.key}:${s.state}`);
const appIdentity = { id: "personal", name: "personal", credentials: [{ id: "app", kind: "app" }] };
const ready = { app_id: "123", app_ready: true, app_problem: "", identities: [appIdentity], credentials: [] };
const installed = { repos: [
  { slug: "octo/one", credential: "app" }, { slug: "octo/two", credential: "app" },
  { slug: "acme/three", credential: "app" }, { slug: "solo/tok", credential: "tok-1" },
] };

// Broken by: a step ticked by anything but its own reading, or more than one step open at once.
test("a machine with nothing on it opens the first step and no other", () => {
  const walk = firstRunSteps({});
  assert.deepEqual(FIRST_RUN_STEPS.map(s => s.key), ["signin", "identity", "access", "repo", "box"]);
  assert.deepEqual(states(walk), ["signin:now", "identity:todo", "access:todo", "repo:todo", "box:todo"]);
  assert.equal(walk.current, "signin");
  assert.equal(walk.left, 5);
  assert.match(walk.head, /^0 of 5 done/);
});

// Broken by: the walk reading steps in a fixed order of completion, so a later step done first
// (a repo added on the CLI) is not ticked.
test("each step ticks from its own reading, in any order, and the first not done is open", () => {
  const walk = firstRunSteps({ health: { logins: ["claude"] }, repos: [{ id: "r" }] });
  assert.deepEqual(states(walk), ["signin:done", "identity:now", "access:todo", "repo:done", "box:todo"]);
  assert.match(walk.steps[0].note, /claude/);
  assert.match(walk.head, /^2 of 5 done/);
});

// Broken by: counting an archived repo or a sandbox skein did not make.
test("an archived repo and a foreign sandbox do not count", () => {
  const walk = firstRunSteps({ repos: [{ id: "old", archived: true }], boxes: [{ name: "x", foreign: true }] });
  assert.equal(walk.steps[3].state, "todo");
  assert.equal(walk.steps[4].state, "todo");
  assert.equal(firstRunOpens([{ name: "x", foreign: true }], true), true);
  assert.equal(firstRunOpens([{ name: "y" }], true), false);
  assert.equal(firstRunOpens([], false), false, "nothing is decided before the fleet has been read");
});

// Broken by: the App counting as done because it is set up, before GitHub lists an installation.
test("an identity holding the App waits until the App is installed, then moves on", () => {
  const base = { health: { logins: ["claude"] }, grants: ready };
  const waiting = firstRunSteps(base);
  assert.equal(waiting.current, "access");
  assert.equal(waiting.access.kind, "waiting");
  assert.equal(firstRunPolls(waiting), true);
  const empty = firstRunSteps({ ...base, listing: { repos: [], notes: [] } });
  assert.equal(empty.access.kind, "waiting", "an empty listing is not an installation");
  const done = firstRunSteps({ ...base, listing: installed });
  assert.equal(done.access.kind, "app");
  assert.deepEqual(done.access.owners, ["octo", "acme"]);
  assert.equal(done.current, "repo");
  assert.equal(firstRunPolls(done), false);
  assert.match(done.steps[2].note, /installed on octo, acme/);
});

// Broken by: a repository a token reached being read as an App installation.
test("only repositories reached through the App say where it is installed", () => {
  assert.deepEqual(firstRunInstalledOn(installed), ["octo", "acme"]);
  assert.deepEqual(firstRunInstalledOn({ repos: [{ slug: "solo/tok", credential: "tok-1" }] }), []);
  assert.deepEqual(firstRunInstalledOn(null), []);
  // And an identity that does not hold the App is not done by a listing that names it.
  const other = { ...ready, identities: [{ id: "w", name: "w", credentials: [] }] };
  assert.equal(firstRunAccess(other, installed, false).kind, "offer");
});

// Broken by: asking GitHub from any step but the open GitHub one, or before the App can mint.
test("the App is asked about only while the GitHub step is open and waiting", () => {
  assert.equal(firstRunPolls(firstRunSteps({ grants: ready })), false, "sign-in is the open step");
  const broken = { ...ready, app_ready: false, app_problem: "the GitHub App key is not at /home/agent/k.pem" };
  const walk = firstRunSteps({ health: { logins: ["claude"] }, grants: broken });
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
  const walk = firstRunSteps({ health: { logins: ["claude"] }, skipped: true });
  assert.deepEqual(states(walk).slice(1, 3), ["identity:now", "access:todo"]);
});

test("the walk is about the identity holding the App, else the first", () => {
  assert.equal(firstRunIdentity({ identities: [{ id: "a", credentials: [] }, appIdentity] }).id, "personal");
  assert.equal(firstRunIdentity({ identities: [{ id: "a" }, { id: "b" }] }).id, "a");
  assert.equal(firstRunIdentity(null), null);
});

test("every step done reads as done", () => {
  const walk = firstRunSteps({ health: { logins: ["claude"] }, grants: ready, listing: installed,
    repos: [{ id: "r" }], boxes: [{ name: "r-main" }] });
  assert.equal(walk.left, 0);
  assert.equal(walk.current, "");
  assert.equal(walk.head, "All five done.");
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

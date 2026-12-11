import { test } from "node:test";
import assert from "node:assert/strict";
import { loginClosed, loginForCheck, loginItems, loginLive, loginOutcome, loginRestartAlso, loginRestarted, loginRestarts, loginsAndItems } from "../src/login.mjs";

// `/api/health`'s two login fields, spelled the way `HealthReport` serialises them.
const dead = (extra = {}) => ({ runtime: "claude", expired_at: "2026-08-22T10:00:00Z", witness: "credential", ...extra });
const stamp = iso => `<${iso}>`;

// What would make it fail: a dead login left out of the Inbox (the queue has no row for it), one
// per witness rather than one per runtime, or the runtime not carried for the button to sign into.
test("each runtime whose fleet login is dead is one Inbox item that offers its login", () => {
  const items = loginItems({ expired_logins: [dead(), dead({ witness: "refusal" }), dead({ runtime: "codex" }), { runtime: "" }] }, stamp);
  assert.deepEqual(items.map(i => [i.key, i.source, i.tag, i.check, i.login, i.bad]), [
    ["login/claude", "login", "Sign in", "claude login", "claude", true],
    ["login/codex", "login", "Sign in", "codex login", "codex", true],
  ]);
  assert.match(items[0].fix, /`skein login` in a shell does the same/);
  assert.match(items[0].stops, /a box that starts or restarts has no working login/);
  assert.deepEqual(loginItems(null), []);
  assert.deepEqual(loginItems({ expired_logins: [] }), []);
});

// What would make it fail: the two witnesses written as one sentence (a refusal is a moment, the
// credential's date is a fact about the file), the moment printed as the server wrote it, or the
// runtime's own words dropped.
test("a credential that expired and a login that was refused read differently, each with its moment", () => {
  const [expired] = loginItems({ expired_logins: [dead()] }, stamp);
  assert.equal(expired.text, "The fleet's claude login expired <2026-08-22T10:00:00Z>.");
  const [refused] = loginItems({ expired_logins: [dead({ witness: "refusal", said: "OAuth session expired. " })] }, stamp);
  assert.equal(refused.text, "The fleet's claude login was refused at <2026-08-22T10:00:00Z>: OAuth session expired.");
  const [bare] = loginItems({ expired_logins: [{ runtime: "claude", witness: "refusal" }] }, stamp);
  assert.equal(bare.text, "The fleet's claude login was refused.");
});

// What would make it fail: the box-at-the-sign-in-screen check offering a login while the fleet
// holds a working one (its fix is then a restart), offering one before health has been read, or
// another check offering one at all.
test("the agent-login check offers the login only while the fleet holds no working Claude login", () => {
  const check = { source: "setup", check: "agent_login", key: "setup/agent_login/" };
  assert.equal(loginForCheck(check, { logins: [] }), "claude");
  assert.equal(loginForCheck(check, { logins: ["claude"] }), "");
  assert.equal(loginForCheck(check, null), "");
  assert.equal(loginForCheck({ ...check, check: "agent_trust" }, { logins: [] }), "");
  assert.equal(loginForCheck({ ...check, source: "box" }, { logins: [] }), "");
});

// What would make it fail: the dead logins put after the queue's rows, the queue's order changed, or
// the agent-login row not carrying the login it offers.
test("the Inbox lists the dead logins first, then the queue's items in their order", () => {
  const queue = [{ key: "question/a/q-1", source: "question" }, { key: "setup/agent_login/", source: "setup", check: "agent_login" }];
  const all = loginsAndItems(queue, { logins: [], expired_logins: [dead()] }, stamp);
  assert.deepEqual(all.map(i => [i.key, i.login || ""]), [["login/claude", "claude"], ["question/a/q-1", ""], ["setup/agent_login/", "claude"]]);
  assert.deepEqual(loginsAndItems(queue, null).map(i => i.key), ["question/a/q-1", "setup/agent_login/"]);
});

// What would make it fail: the coaching line reported as what happened when a login was abandoned
// before it began, or the "skein: " left on the sentence.
test("a terminal's outcome is the server's sentence, never its coaching", () => {
  assert.equal(loginOutcome("skein: type /login once it starts, then /exit — `setup-token` returns a token\r\n"), "");
  assert.equal(loginOutcome("skein: every new box inherits this claude login, and 2 existing box(es) now hold it: a, b\r\n"),
    "every new box inherits this claude login, and 2 existing box(es) now hold it: a, b");
  assert.equal(loginOutcome("skein: login exited 1 — nothing changed\r\n"), "login exited 1 — nothing changed");
  assert.equal(loginOutcome(""), "");
});

// What would make it fail: "signed in" taken from the terminal closing rather than from health read
// after it, a dead login counted as live because `logins` lists it, or a failed sign-in that says
// nothing about what to do next.
test("whether the sign-in worked is health's answer, and a failed one says what to do next", () => {
  assert.equal(loginLive({ logins: ["claude"], expired_logins: [] }, "claude"), true);
  assert.equal(loginLive({ logins: ["claude"], expired_logins: [dead()] }, "claude"), false);
  assert.equal(loginLive({ logins: [], expired_logins: [] }, "claude"), false);
  assert.equal(loginLive(null, "claude"), false);
  assert.deepEqual(loginClosed("claude", "every new box inherits this claude login", true),
    { ok: true, text: "Signed in to claude: every new box inherits this claude login." });
  const failed = loginClosed("claude", "login exited 1 — nothing changed", false);
  assert.equal(failed.ok, false);
  assert.equal(failed.text, "Login exited 1 — nothing changed. claude is still not signed in; log in again, or run `skein login` in a shell.");
  assert.match(loginClosed("claude", "", false).text, /^The sign-in closed and claude is still not signed in\. Log in again/);
});

// SKEIN-1760. What would make it fail: the restart offered while the fleet holds no working login
// (there is nothing for a start to hand the box, and the row offers the login instead), or before
// health is read; boxes read from anywhere but the check's own `boxes`; one box offered where the
// check names two; the row carrying both a login and restarts.
test("once the fleet's login works, the sign-in row offers a restart of each box the check names", () => {
  const row = { key: "setup/agent_login/", source: "setup", check: "agent_login" };
  const named = { boxes: ["web-main", "api-fix", "web-main", "", 7] };
  assert.deepEqual(loginRestarts(row, { logins: ["claude"], agent_login: named }), ["web-main", "api-fix"]);
  assert.deepEqual(loginRestarts(row, { logins: [], agent_login: named }), []);
  assert.deepEqual(loginRestarts(row, { agent_login: named }), []);
  assert.deepEqual(loginRestarts(row, null), []);
  assert.deepEqual(loginRestarts(row, { logins: ["claude"], agent_login: { detail: "web-main has no Claude login" } }), []);
  assert.deepEqual(loginRestarts({ ...row, check: "agent_trust" }, { logins: ["claude"], agent_login: named }), []);
  const live = loginsAndItems([row], { logins: ["claude"], expired_logins: [], agent_login: named });
  assert.deepEqual(live.map(i => [i.login || "", i.restarts || []]), [["", ["web-main", "api-fix"]]]);
  const none = loginsAndItems([row], { logins: [], expired_logins: [], agent_login: named });
  assert.deepEqual(none.map(i => [i.login || "", i.restarts || []]), [["claude", []]]);
});

// What would make it fail: the box view and the Inbox handed different reasons for the same box
// (two restarts for one box), a box the check does not name made a whole-box restart, or one made
// so while the fleet has no login a start could hand it.
test("a box at the sign-in screen adds the login to its restart, wherever Restart is pressed", () => {
  const health = { logins: ["claude"], agent_login: { boxes: ["web-main"] } };
  assert.deepEqual(loginRestartAlso("web-main", health), ["login"]);
  assert.deepEqual(loginRestartAlso("api-fix", health), []);
  assert.deepEqual(loginRestartAlso("web-main", { ...health, logins: [] }), []);
  assert.deepEqual(loginRestartAlso("web-main", null), []);
});

// What would make it fail: "past the sign-in screen" taken from the route's answer rather than from
// health read after it, a restart whose box is still named said as a success, a refusal said
// without its reason or without what to do next.
test("what a restart from the sign-in row did is health's answer, and each outcome says what next", () => {
  const plan = { done: "web-main restarted.", failed: "web-main not restarted" };
  const past = loginRestarted("web-main", plan, { ok: true }, { agent_login: { boxes: [] } });
  assert.deepEqual(past, { ok: true, text: "web-main restarted. It started with the fleet's login, and Claude Code no longer waits at its sign-in screen." });
  const still = loginRestarted("web-main", plan, { ok: true }, { agent_login: { boxes: ["web-main"] } });
  assert.equal(still.ok, false);
  assert.equal(still.text, "web-main restarted. It still opens on Claude Code's sign-in screen, so its start did not take the fleet's login. Open the box to see its screen, or restart it again.");
  const refused = loginRestarted("web-main", plan, { ok: false, error: "web-main is already being restarted — wait for that to finish." }, { agent_login: { boxes: ["web-main"] } });
  assert.deepEqual(refused, { ok: false, text: "web-main not restarted: web-main is already being restarted — wait for that to finish. Restart it again, or run `skein restart web-main` in a shell." });
  assert.match(loginRestarted("web-main", plan, null, null).text, /^web-main not restarted: no reason given\. /);
});

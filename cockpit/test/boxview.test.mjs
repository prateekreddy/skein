import { strict as assert } from "node:assert";
import { test } from "node:test";
import { groupOf, labelOf } from "../src/groups.mjs";
import { railDot } from "../src/rail.mjs";
import {
  BOX_PANES, BOX_SETTING_WHEN, boxEngineState, boxHeadState, boxPane, boxSettingRows, boxSettingWrite, fileKind,
  filesCrumbs, filesDir, filesJoin, filesPlaces, filesResolve, rulesCount,
  boxCanStop, boxStopAsk, boxEndWait, boxNotUpWhy, destroyArmed, destroyLoss, destroyNotice, boxRestartPlan, boxRestartOlder,
  SAVE_SAYS, saveOffered, savedFile, savedSays,
} from "../src/boxview.mjs";

const NOW = Date.parse("2026-12-10T12:00:00Z");
const head = box => boxHeadState(box, NOW, { groupOf, labelOf, railDot });

// The tabs are the drawn ones, in the drawn order (screen 2).
test("a box has Agent, Shell, Files, Transcript and Rules, and a remembered tab that is gone opens the Agent", () => {
  assert.deepEqual(BOX_PANES.map(p => p.label), ["Agent", "Shell", "Files", "Transcript", "Rules"]);
  assert.equal(boxPane("files"), "files");
  assert.equal(boxPane("diff"), "agent");
  assert.equal(boxPane(undefined), "agent");
});

// SKEIN-1629 for the box view: the engine's four newer states are said as themselves. Every one of
// them falls to `stale` in the rail's groups, so drawn through `railDot` and `labelOf` alone each
// would read as a stopped box with its wire word.
test("the header says starting, failed with its reason, compacting, and not reporting with its age", () => {
  assert.deepEqual(head({ state: "starting" }), { dot: "work", word: "starting", tone: "work", detail: "", step: "", todo: "" });
  const failed = head({ state: "failed", failure: "sbx: no space left on device" });
  assert.equal(failed.word, "failed to start");
  assert.equal(failed.dot, "attn");
  assert.equal(failed.detail, "sbx: no space left on device");
  assert.match(head({ state: "failed" }).detail, /no reason/);
  const compacting = head({ state: "compacting" });
  assert.equal(compacting.word, "compacting");
  assert.equal(compacting.dot, "work");
  const quiet = head({ state: "not-reporting", engine_seen: "2026-12-10T11:56:00Z" });
  assert.equal(quiet.word, "not reporting");
  assert.match(quiet.detail, /last reported 4 min ago/);
  assert.match(head({ state: "not-reporting", engine_seen: "" }).detail, /has not reported/);
});

// The start steps (`BoxView.start`, `fleet::StartView`): a start says which of the seven it is on,
// and a failed one where it stopped and what that leaves to do, beside its reason. Fails on: the
// step read from `step` (the wire key) rather than `doing`, `what_to_do` dropped, or a step drawn
// before the first one (`start` null).
test("a start says its step, and a failed one where it stopped and what to do", () => {
  const clone = { step: "clone", doing: "Cloning the repo into the box", number: 3, of: 7 };
  const starting = head({ state: "starting", start: clone });
  assert.equal(starting.step, "Step 3 of 7: Cloning the repo into the box");
  assert.equal(starting.todo, "");
  const failed = head({
    state: "failed", failure: "git clone: branch nope not found",
    start: { ...clone, what_to_do: "The clone did not finish. Check that the branch exists." },
  });
  assert.equal(failed.detail, "git clone: branch nope not found");
  assert.equal(failed.step, "Stopped at step 3 of 7: Cloning the repo into the box");
  assert.equal(failed.todo, "The clone did not finish. Check that the branch exists.");
  assert.equal(head({ state: "failed", failure: "x", start: null }).step, "");
  assert.equal(head({ state: "starting", start: null }).step, "");
});

// Within a long step, what it is doing this moment (`StartView.now`, SKEIN-409), after the step's
// name. Fails on: `now` dropped, so a stalled provisioning reads only as its step.
test("a starting box names what its step is doing now", () => {
  const prov = { step: "provision", doing: "Installing the kit, hooks and approved packages", number: 6, of: 7, now: "linking the shared folder" };
  assert.equal(head({ state: "starting", start: prov }).step,
    "Step 6 of 7: Installing the kit, hooks and approved packages — linking the shared folder");
  assert.equal(head({ state: "starting", start: { ...prov, now: undefined } }).step,
    "Step 6 of 7: Installing the kit, hooks and approved packages");
});

// SKEIN-2005: a box whose agent started and has said nothing since says what it waits on, in the
// words the server put on the row, or that its agent has not started. What would make it fail: the
// state falling to the groups (`stale`, a stopped box with the wire word), the header not saying the
// row's headline, or the line lost when the row carries none.
test("the header says a box whose agent has not started, and what it waits on", () => {
  const trust = "Its agent is waiting for you to trust this folder: open its terminal and answer Yes to \"Do you trust the files in this folder?\".";
  assert.deepEqual(head({ state: "not-started", headline: trust }),
    { dot: "wait", word: "not started", tone: "wait", detail: trust, step: "", todo: "" });
  assert.equal(head({ state: "not-started" }).detail,
    "Its agent has not started. Open its terminal to see what it is showing.");
  const e = boxEngineState({ state: "not-started", headline: trust }, NOW);
  assert.deepEqual([e.note, e.doing, e.group], ["not started", trust, "attn"]);
});

// SKEIN-2005: before its first hook a box's agent is starting, and says for how long. What would
// make it fail: the state falling to the groups (a stopped box), or the time it started not aged.
test("the header says an agent that is starting, and how long it has taken so far", () => {
  assert.deepEqual(head({ state: "agent-starting", agent_started: "2026-12-10T11:59:40Z" }),
    { dot: "work", word: "starting", tone: "work", detail: "Its agent is starting: 20s so far.", step: "", todo: "" });
  assert.equal(head({ state: "agent-starting" }).detail, "Its agent is starting.");
  const e = boxEngineState({ state: "agent-starting", agent_started: "2026-12-10T11:59:40Z" }, NOW);
  assert.deepEqual([e.note, e.group], ["starting 20s", "working"]);
});

// The rail's and the Fleet page's words for the same states, from the one definition.
test("the rail's note and the Fleet page's line for the engine's states", () => {
  const e = box => boxEngineState(box, NOW);
  assert.equal(e({ state: "working" }), null, "a state the groups know is theirs");
  const clone = { step: "clone", doing: "Cloning the repo into the box", number: 3, of: 7 };
  assert.deepEqual([e({ state: "starting", start: clone }).note, e({ state: "starting", start: clone }).doing],
    ["step 3 of 7", "Step 3 of 7: Cloning the repo into the box"]);
  assert.equal(e({ state: "starting" }).note, "starting");
  assert.deepEqual([e({ state: "failed", failure: "no space" }).note, e({ state: "failed", failure: "no space" }).doing], ["failed", "no space"]);
  const quiet = e({ state: "not-reporting", engine_seen: "2026-12-10T11:56:00Z" });
  assert.deepEqual([quiet.note, quiet.doing], ["quiet 4 min", "Its agent last reported 4 min ago"]);
  assert.deepEqual([e({ state: "failed" }).group, e({ state: "starting" }).group, quiet.group], ["error", "working", "idle"]);
});

test("every other state is the rail's word and dot", () => {
  assert.deepEqual(head({ state: "needs-input" }), { dot: "wait", word: "needs you", tone: "wait", detail: "", step: "", todo: "" });
  assert.deepEqual(head({ state: "working" }), { dot: "work", word: "working", tone: "", detail: "", step: "", todo: "" });
  assert.equal(head({ state: "stale" }).dot, "stop");
});

// SKEIN-752: a word that says nothing of what to do gets the line that does. Fails if either detail
// goes back to "" (the word alone), or if a box under an older cover is not told its own reasons.
test("a stopped box, and one under an older cover, say what to do under the word", () => {
  // A stopped box says it beside Restart (`boxNotUpWhy`), and not twice (SKEIN-2011).
  assert.equal(head({ state: "stale" }).detail, "");
  assert.equal(boxRestartPlan({ name: "a", state: "stale" }, groupOf).why,
    "It is not running, so there is nothing to restart. Opening its Agent or Shell tab starts it again, as it was left.");
  assert.equal(head({ state: "idle", cover: "older", stale: ["scope", "workshop"] }).detail,
    "It started before its GitHub access was changed and before its skein developer box setting was changed, "
      + "which only a restart of the whole box picks up: Restart does that.");
  assert.equal(head({ state: "working", cover: "older", stale: [] }).detail,
    "It started before the last update, which only a restart of the whole box picks up: Restart does that.");
  // SKEIN-2012: a box born with skein's home open says which restart it is waiting for.
  assert.equal(head({ state: "idle", cover: "older", stale: ["home"] }).detail,
    "It started before a security fix that keeps skein's own files out of reach, which only a restart "
      + "of the whole box picks up: Restart does that.");
  assert.equal(head({ state: "idle", cover: "" }).detail, "");
  // SKEIN-2024: a box whose broker switch is on while the broker is not running says so, by name,
  // and not as a restart. Fails if the row's `gh_broker` is not read, or is read as a stale key.
  assert.equal(head({ name: "web-main", state: "idle", gh_broker: "not-running" }).detail,
    "skein's GitHub broker is not running, so web-main is using its own token.");
  assert.doesNotMatch(head({ name: "web-main", state: "idle", gh_broker: "not-running" }).detail, /Restart/);
  assert.equal(head({ name: "web-main", state: "idle", gh_broker: "" }).detail, "");
});

// SKEIN-752: a box in `error` or `ended` says its row's headline, which carries the reason and the
// step (`board::outcome_line`), and a box held by a dialog says which and where it is answered.
// Fails if either state goes back to the word alone, if a blocked box's kind is not read, or if a
// kind the board does not write is given a line.
test("a box that stopped on an error, ended, or is held by a dialog says what to do under the word", () => {
  const why = "API error: overloaded. Its turn stopped there, and it is waiting at its prompt: tell it to "
    + "carry on in the box's terminal.";
  assert.equal(head({ state: "error", headline: why }).detail, why);
  assert.equal(head({ state: "ended", headline: "Its session has ended: open the box's terminal to start it again." }).detail,
    "Its session has ended: open the box's terminal to start it again.");
  assert.equal(head({ state: "needs-input", blocked_kind: "permission" }).detail,
    "It is asking permission on its screen: answer it in its Agent tab or the Inbox.");
  assert.equal(head({ state: "needs-input", blocked_kind: "question" }).detail,
    "It is asking a question on its screen: answer it in its Agent tab or the Inbox.");
  // The two kinds the screen grammar wrote until SKEIN-1523, which nothing writes now.
  assert.equal(head({ state: "needs-input", blocked_kind: "trust" }).detail, "");
  assert.equal(head({ state: "needs-input", blocked_kind: "auth" }).detail, "");
  assert.equal(head({ state: "needs-input", blocked_kind: "constructor" }).detail, "");
});

test("the whole box's paths are walked from its root", () => {
  assert.deepEqual(filesCrumbs(""), [{ label: "/", path: "" }]);
  assert.deepEqual(filesCrumbs("home/agent/.local"), [
    { label: "/", path: "" }, { label: "home", path: "home" },
    { label: "agent", path: "home/agent" }, { label: ".local", path: "home/agent/.local" },
  ]);
  assert.equal(filesJoin("", "etc"), "etc");
  assert.equal(filesJoin("home/agent", "notes.md"), "home/agent/notes.md");
  assert.equal(filesDir("home/agent/notes.md"), "home/agent");
  assert.equal(filesDir("README.md"), "");
  assert.equal(filesResolve("work/repo/docs", "../README.md"), "work/repo/README.md");
  assert.equal(filesResolve("", "../../etc/x"), "etc/x");
  assert.equal(filesResolve("a", "./b/c.png"), "a/b/c.png");
});

test("the listing's places become shortcuts, the checkout first, without the root or a repeat", () => {
  assert.deepEqual(filesPlaces({ home: "home/agent", checkout: "work/repo" }),
    [{ label: "Checkout", path: "work/repo" }, { label: "Home", path: "home/agent" }]);
  assert.deepEqual(filesPlaces({ home: "home/agent", checkout: "home/agent" }), [{ label: "Checkout", path: "home/agent" }]);
  assert.deepEqual(filesPlaces({ home: "", checkout: "/" }), []);
  assert.deepEqual(filesPlaces(undefined), []);
});

test("a file is shown as an image, as markdown or as text, by its extension", () => {
  assert.equal(fileKind("a/b.PNG"), "image");
  assert.equal(fileKind("docs/x.md"), "markdown");
  assert.equal(fileKind("Makefile"), "text");
  assert.equal(fileKind(".bashrc"), "text");
  assert.equal(fileKind("x.svg"), "text", "an SVG is a document, never drawn inline");
});

// Screen 12: every setting says when it takes effect. The words are the readers' (see the comment
// on BOX_SETTING_WHEN); disk is the one that applies at once.
test("each setting says when it takes effect", () => {
  const rows = boxSettingRows({ repo: "alpha", effective_disk_mb: 12288 }, []);
  const when = Object.fromEntries(rows.map(r => [r.key, r.when]));
  assert.equal(when.disk, "Applies at once.");
  for (const k of ["identity", "privileged"]) assert.equal(when[k], "From this box's next start.", k);
  assert.match(when.tracking, /token/);
  assert.equal(when.agent, "From the agent's next start.");
  for (const r of rows) assert.equal(r.when, BOX_SETTING_WHEN[r.key]);
  assert.equal(rows.find(r => r.key === "disk").placeholder, "12 GB");
  // The fleet-wide GitHub scope is gone (SKEIN-1643): every box is scoped, so there is no choice.
  assert.equal(rows.find(r => r.key === "git-scope"), undefined);
});

// SKEIN-1698: the privileged switch is named for what it is, skein's developer box, as the classic
// page names it, and says what it is for before what it grants.
test("the privileged switch is called the skein developer box", () => {
  const on = boxSettingRows({ repo: "alpha", privileged: true }, []).find(r => r.key === "privileged");
  const off = boxSettingRows({ repo: "alpha", privileged: false }, []).find(r => r.key === "privileged");
  assert.equal(on.label, "skein developer box");
  assert.match(on.hint, /^For developing and debugging skein itself/);
  // SKEIN-1763: and every grant it makes, as the old page's switch named them.
  for (const grant of ["credentials and conversations", "acts at fleet scope", "the mount cover is off for it"]) {
    assert.ok(on.hint.includes(grant), `the developer box's hint does not name "${grant}": ${on.hint}`);
  }
  for (const r of [on, off]) assert.doesNotMatch(`${r.label} ${r.hint}`, /workshop/i);
});

// SKEIN-863: the switch that lets a box start uncovered is under Mount cover, and only where it
// means something: a box that matches no repo, or one already allowed (so it can be taken back).
test("Start uncovered is offered only for an uncovered box, or one already allowed", () => {
  const keys = cur => boxSettingRows(cur, []).map(r => r.key);
  const covered = keys({ repo: "alpha", exposure: "covered" });
  assert.ok(!covered.includes("uncovered"), "a covered box is offered the switch");
  assert.ok(!keys({ exposure: "workshop" }).includes("uncovered"), "the developer box is offered the switch");
  const adrift = keys({ exposure: "uncovered" });
  assert.equal(adrift[adrift.indexOf("exposure") + 1], "uncovered", `the switch is not right under Mount cover: ${adrift}`);
  const stale = boxSettingRows({ repo: "alpha", exposure: "covered", uncovered_allowed: true }, []).find(r => r.key === "uncovered");
  assert.ok(stale && stale.value === true, "an allowed box that is covered now cannot have the permission taken back");
  const off = boxSettingRows({ exposure: "uncovered" }, []).find(r => r.key === "uncovered");
  assert.equal(off.label, "Start uncovered");
  assert.equal(off.kind, "switch");
  assert.equal(off.value, false);
  // The repo is the fix and is said first; the switch is the way round it.
  assert.ok(off.hint.indexOf("repo it is for") < off.hint.indexOf("On starts it anyway"), off.hint);
  for (const r of [off, stale]) assert.doesNotMatch(`${r.label} ${r.hint}`, /workshop/i);
  assert.deepEqual(boxSettingWrite("uncovered", true), { path: "uncovered", body: { on: true } });
  assert.deepEqual(boxSettingWrite("uncovered", false), { path: "uncovered", body: { on: false } });
});

// SKEIN-2002: each box's own switch for the GitHub broker, off unless set, from its next start.
test("GitHub through the broker is a switch of the box's own, saved through its route", () => {
  const off = boxSettingRows({ repo: "alpha" }, []).find(r => r.key === "gh_broker");
  const on = boxSettingRows({ repo: "alpha", gh_broker: true }, []).find(r => r.key === "gh_broker");
  assert.equal(off.label, "GitHub through the broker");
  assert.equal(off.kind, "switch");
  assert.equal(off.value, false);
  assert.equal(on.value, true);
  assert.equal(on.when, "From this box's next start.");
  assert.match(on.hint, /placeholders/);
  assert.deepEqual(boxSettingWrite("gh_broker", true), { path: "gh-broker", body: { on: true } });
  assert.deepEqual(boxSettingWrite("gh_broker", false), { path: "gh-broker", body: { on: false } });
});

test("an inherited choice names what inheriting means, and tracking tells none from inherit", () => {
  const conns = [{ id: "c1", label: "Plane", ready: true }, { id: "c2", label: "Other", ready: false }];
  const inherit = boxSettingRows({ repo_connection: "Plane", has_tracking_override: false }, conns);
  const track = inherit.find(r => r.key === "tracking");
  assert.equal(track.value, "");
  assert.equal(track.options[0].label, "Repo default: Plane");
  assert.deepEqual(track.options.slice(2).map(o => o.label), ["Plane", "Other (not ready)"]);
  const none = boxSettingRows({ connection: "", has_tracking_override: true }, conns);
  assert.equal(none.find(r => r.key === "tracking").value, "none");
});

// One write per setting, and the absent/empty grammar each route reads.
test("saving a setting sends that setting alone, with a cleared field inheriting again", () => {
  assert.deepEqual(boxSettingWrite("tracking", ""), { path: "tracking", body: { connection: null } });
  assert.deepEqual(boxSettingWrite("tracking", "none"), { path: "tracking", body: { connection: "" } });
  assert.deepEqual(boxSettingWrite("tracking", "c1"), { path: "tracking", body: { connection: "c1" } });
  assert.deepEqual(boxSettingWrite("identity", [" A Dev ", "a@x"]), { path: "identity", body: { name: "A Dev", email: "a@x" } });
  assert.deepEqual(boxSettingWrite("identity", ["", " "]), { path: "identity", body: {} });
  assert.deepEqual(boxSettingWrite("disk", " 10g "), { path: "disk", body: { limit: "10g" } });
  assert.deepEqual(boxSettingWrite("disk", ""), { path: "disk", body: { limit: null } });
  assert.equal(boxSettingWrite("git-scope", "fleet"), null, "a removed setting has no route");
  assert.deepEqual(boxSettingWrite("privileged", true), { path: "privileged", body: { on: true } });
  assert.equal(boxSettingWrite("agent", "codex"), null, "the agent has no route of its own here");
});

test("the Rules tab counts the rules once read", () => {
  assert.equal(rulesCount(null), "");
  assert.equal(rulesCount({ rules: [] }), "0");
  assert.equal(rulesCount({ rules: ["a", "b", "c"] }), "3");
});

// SKEIN-1596: Stop is offered only for a box that is up. SKEIN-2011: a box that is up with its agent
// gone quiet (`not-reporting`) is up, and was refused Stop as if it were stopped, because the rail's
// groups file that state under `stale`. Fails if `not-reporting` goes back to false, or Stop and
// Restart are offered on different boxes.
test("Stop is offered for a box that is up, and not for a stopped one or a failed start", () => {
  assert.equal(boxCanStop({ state: "working" }, groupOf), true);
  assert.equal(boxCanStop({ state: "idle" }, groupOf), true);
  assert.equal(boxCanStop({ state: "not-reporting" }, groupOf), true);
  assert.equal(boxCanStop({ state: "stale" }, groupOf), false);
  assert.equal(boxCanStop({ state: "unknown" }, groupOf), false);
  assert.equal(boxCanStop({ state: "starting" }, groupOf), false);
  assert.equal(boxCanStop({ state: "failed" }, groupOf), false);
  assert.equal(boxCanStop(null, groupOf), false);
  for (const state of ["working", "idle", "waiting", "not-reporting", "stale", "unknown", "starting", "failed", "error", "ended"]) {
    assert.equal(boxCanStop({ name: "a", state }, groupOf), boxRestartPlan({ name: "a", state }, groupOf).can, state);
  }
});

// SKEIN-2011: a disabled Stop or Restart says why beside it, and what works instead. The owner's
// box was placed in an earlier boot with no session and no directory, which the board reads as
// `unknown`: both buttons were disabled and the header said nothing. Fails if any state that
// disables them answers "", if a box that is up is given a reason, or if a reason names no step.
test("a box that is not up says why Stop and Restart are held back, and what to do instead", () => {
  for (const state of ["stale", "unknown", "starting", "failed", "some-new-state"]) {
    for (const verb of ["stop", "restart"]) {
      const why = boxNotUpWhy({ name: "a", state }, groupOf, verb);
      assert.match(why, new RegExp(`nothing (is running )?to ${verb}`), `${state} ${verb}: ${why}`);
    }
  }
  assert.equal(boxNotUpWhy({ name: "a", state: "unknown" }, groupOf, "restart"),
    "skein cannot see it running, so there is nothing to restart. Opening its Agent or Shell tab starts it, or reconnects to it if it is up after all.");
  assert.equal(boxNotUpWhy({ name: "a", state: "failed" }, groupOf, "stop"),
    "Its last start failed, so nothing is running to stop. Opening its Agent or Shell tab starts it again.");
  assert.equal(boxNotUpWhy({ name: "a", state: "starting" }, groupOf, "restart"),
    "It is still starting, so there is nothing to restart yet. Restart comes back once it is up.");
  for (const state of ["stale", "unknown", "failed"]) assert.match(boxNotUpWhy({ state }, groupOf, "stop"), /Opening its Agent or Shell tab/);
  for (const state of ["working", "idle", "not-reporting"]) assert.equal(boxNotUpWhy({ name: "a", state }, groupOf, "stop"), "");
  assert.equal(boxNotUpWhy(null, groupOf, "stop"), "");
  // The plan carries it, so the header's line and tooltip read the same words.
  assert.equal(boxRestartPlan({ name: "a", state: "unknown" }, groupOf).why, boxNotUpWhy({ state: "unknown" }, groupOf, "restart"));
  assert.equal(boxRestartPlan({ name: "a", state: "idle" }, groupOf).why, "");
});

// SKEIN-2011: Stop and Delete hold each other back while one is in flight, and say so. Fails if
// either press in flight says nothing, or names the wrong one as waiting.
test("while Stop or Delete runs, the other says it is waiting for it", () => {
  assert.equal(boxEndWait("a", "stopping"), "Stopping a. Delete waits until the stop is done.");
  assert.equal(boxEndWait("a", "deleting"), "Deleting a. Stop waits until the delete is done.");
  assert.equal(boxEndWait("a", ""), "");
});

// SKEIN-1596: what goes with a deleted box, said before its name is asked for. Fails if a box that
// could not be read is said to have nothing to lose, if the counts or where they were read are not
// said, or if the button's words leave out what it loses.
test("Delete says what it loses, where that was read, and never reads an unknown as nothing", () => {
  const lots = destroyLoss("web-main", { known: true, commits: 3, changes: 1, stashes: 2, from: "checkout" });
  assert.equal(lots.tone, "loss");
  assert.equal(lots.says, "Deleting web-main loses work no remote has: 3 commits no remote has, 1 uncommitted change and 2 stashes. It cannot be undone.");
  assert.equal(lots.from, "Read from its checkout, since it is stopped.");
  assert.equal(lots.button, "Delete and lose 3 commits, 1 uncommitted change and 2 stashes");
  assert.equal(lots.push, true);
  const one = destroyLoss("web-main", { known: true, commits: 1, changes: 0, stashes: 0, from: "box" });
  assert.equal(one.button, "Delete and lose 1 commit");
  assert.equal(one.from, "Asked of the box itself.");
  const none = destroyLoss("web-main", { known: true, commits: 0, changes: 0, stashes: 0, from: "box" });
  assert.equal(none.tone, "none");
  assert.equal(none.push, false);
  assert.match(none.says, /loses only the box/);
  assert.equal(none.button, "Delete web-main");
  for (const u of [{ known: false, why: "skein could not read web-main's checkout: no HEAD." }, { known: false }, null, { commits: 0, changes: 0 }]) {
    const l = destroyLoss("web-main", u);
    assert.equal(l.tone, "unknown", JSON.stringify(u));
    assert.equal(l.push, true);
    assert.doesNotMatch(l.says, /loses only the box/);
    assert.match(l.says, /^skein could not tell what deleting web-main would lose: /);
    assert.equal(l.button, "Delete web-main anyway");
  }
  assert.equal(destroyLoss("web-main", { known: false, why: "it is running, but git in it did not answer." }).says,
    "skein could not tell what deleting web-main would lose: it is running, but git in it did not answer. Anything in it that no remote has goes with it.");
});

test("Delete is armed by the box's own name typed, and nothing else", () => {
  assert.equal(destroyArmed("web-main", "web-main"), true);
  assert.equal(destroyArmed("web-main", " web-main "), true);
  for (const typed of ["", "web", "Web-Main", "web-main2", undefined]) assert.equal(destroyArmed("web-main", typed), false, typed);
  assert.equal(destroyArmed("", ""), false);
});

// SKEIN-1651: the warning outlives the box's view, so the sentence has to carry the box's name.
test("a delete that left something to do says so by the box's name, and a clean one says nothing", () => {
  assert.equal(destroyNotice("web-main", { ok: true, warning: "its work-tracking token was not revoked: 503" }),
    "web-main is deleted, but its work-tracking token was not revoked: 503");
  assert.equal(destroyNotice("web-main", { ok: true, warning: "  a clone was left behind.\n" }), "web-main is deleted, but a clone was left behind.");
  for (const answer of [{ ok: true }, { ok: true, warning: "" }, { ok: true, warning: "  " }, { ok: true, warning: null }, { ok: true, warning: 3 }, null, undefined]) {
    assert.equal(destroyNotice("web-main", answer), "", JSON.stringify(answer));
  }
});

// "Save to this Mac" (SKEIN-1658). Fails if it is offered while the loss is still being asked or for
// uncommitted changes alone (a bundle holds neither), withheld when the loss could not be read, or
// if what is said afterwards stops naming the file, its branches and `git clone`.
test("Save to this Mac is offered for commits no remote has, and says where the file went and how to open it", () => {
  assert.equal(saveOffered(undefined), false);
  assert.equal(saveOffered({ known: true, commits: 0, changes: 4, stashes: 1 }), false);
  assert.equal(saveOffered({ known: true, commits: 2, changes: 0, stashes: 0 }), true);
  assert.equal(saveOffered({ known: false, why: "no answer" }), true);
  assert.equal(saveOffered(null), true);
  assert.match(SAVE_SAYS, /git clone/);
  assert.match(SAVE_SAYS, /Uncommitted changes and stashes are not in it/);

  assert.deepEqual(savedFile("web-main", "web-main-2026-12-11-0300.bundle", "work,fix%2Fa%20b"),
    { file: "web-main-2026-12-11-0300.bundle", branches: ["work", "fix/a b"] });
  assert.deepEqual(savedFile("web-main", null, ""), { file: "web-main.bundle", branches: [] });
  assert.equal(savedSays("w.bundle", ["work"]),
    "Saved w.bundle where this browser keeps its downloads. It holds the branch work. To open it: git clone w.bundle");
  assert.equal(savedSays("w.bundle", ["a", "b", "c"]),
    "Saved w.bundle where this browser keeps its downloads. It holds the branches a, b and c. To open it: git clone w.bundle");
});

// SKEIN-1720: one Restart, and skein chooses (SKEIN-1326). The row's `cover` is the only thing that
// picks the whole box; the agent-only restart asks only of a working box (SKEIN-1262).
test("Restart picks the agent alone unless the box started under an older cover, and asks only when it costs", () => {
  // A runtime the page has no word for (none since Codex went, SKEIN-1511) is passed through as
  // named, and called "the agent".
  const idle = boxRestartPlan({ name: "a", state: "idle", agent: "other", cover: "", stale: [] }, groupOf);
  assert.equal(idle.whole, false);
  assert.equal(idle.path, "restart-agent");
  assert.deepEqual(idle.body, { runtime: "other" });
  assert.equal(idle.ask, false);
  assert.equal(idle.can, true);
  assert.equal(idle.question, "Restart the agent in a?");
  const working = boxRestartPlan({ name: "a", state: "working", agent: "claude" }, groupOf);
  assert.equal(working.ask, true);
  assert.equal(working.path, "restart-agent");
  assert.deepEqual(working.body, { runtime: "claude" });
  assert.match(working.says, /Its conversation and the files it wrote stay/);
  assert.deepEqual(boxRestartPlan({ name: "a", state: "idle" }, groupOf).body, { runtime: "claude" });
  const older = boxRestartPlan({ name: "a", state: "idle", agent: "claude", cover: "older", stale: ["scope", "workshop"] }, groupOf);
  assert.equal(older.whole, true);
  assert.equal(older.path, "restart");
  assert.equal(older.body, null);
  assert.equal(older.ask, true);
  assert.equal(older.button, "Restart box");
  assert.equal(older.says, "This box started before its GitHub access was changed and before its skein developer box setting "
    + "was changed, so restarting Claude alone won't pick them up. Restarting the box stops everything running in it "
    + "(Claude, its shell and anything left running in the background) and starts it again. Its files and conversation stay.");
  // A reason with no words, or none at all, reads as the last update rather than as nothing.
  assert.match(boxRestartPlan({ name: "a", state: "idle", cover: "older", stale: ["new-thing"] }, groupOf).says,
    /^This box started before the last update, so restarting the agent alone won't pick it up\./);
  assert.match(boxRestartPlan({ name: "a", state: "idle", cover: "older" }, groupOf).title, /before the last update/);
});

// SKEIN-1760. What would make it fail: a box at the sign-in screen restarted agent-only (the
// launcher hands it the fleet's login only as the box starts, so it would open on the same screen),
// its reason not said, an older cover's own reasons lost beside it, or a key with no words making a
// whole-box restart out of nothing.
test("a reason only the box's start picks up makes it the whole-box restart, said with the others", () => {
  const login = boxRestartPlan({ name: "a", state: "idle", agent: "claude", cover: "" }, groupOf, ["login"]);
  assert.equal(login.whole, true);
  assert.equal(login.path, "restart");
  assert.equal(login.body, null);
  assert.equal(login.ask, true);
  assert.match(login.says, /^This box started before the fleet held a working Claude login, so restarting Claude alone won't pick it up\./);
  const both = boxRestartPlan({ name: "a", state: "idle", agent: "claude", cover: "older" }, groupOf, ["login"]);
  assert.match(both.says, /^This box started before the last update and before the fleet held a working Claude login, so restarting Claude alone won't pick them up\./);
  assert.equal(boxRestartPlan({ name: "a", state: "idle", agent: "claude" }, groupOf, ["nothing-known"]).whole, false);
  assert.equal(boxRestartPlan({ name: "a", state: "idle", agent: "claude" }, groupOf, []).whole, false);
  assert.equal(boxRestartPlan({ name: "a", state: "stale" }, groupOf, ["login"]).can, false);
});

// SKEIN-2061. What would make it fail: the server's `stale` not read (the refusal is then only words,
// and nothing offers the restart that works), its reasons lost for the row's, or a plan made of an
// answer that is not about the box's age.
test("a box the server finds out of date is asked about whole, whatever its row said", () => {
  const row = { name: "a", state: "idle", agent: "claude", cover: "", stale: [] };
  const plan = boxRestartOlder(row, { ok: false, error: "x", stale: ["scope"] }, groupOf);
  assert.deepEqual(plan, boxRestartPlan({ ...row, cover: "older", stale: ["scope"] }, groupOf));
  assert.equal(plan.whole, true);
  assert.equal(plan.ask, true);
  assert.match(boxRestartOlder(row, { ok: false, stale: ["launcher"] }, groupOf, ["login"]).says,
    /^This box started before the last update and before the fleet held a working Claude login,/);
  for (const answer of [{ ok: true }, { ok: false, error: "x" }, { ok: false, stale: [] }, null]) {
    assert.equal(boxRestartOlder(row, answer, groupOf), null, JSON.stringify(answer));
  }
  assert.equal(boxRestartOlder({ ...row, state: "stale" }, { ok: false, stale: ["scope"] }, groupOf), null);
  assert.equal(boxRestartOlder(null, { ok: false, stale: ["scope"] }, groupOf), null);
});

// SKEIN-2063. What would make it fail: the server's `unfinished` not read, so the refusal is only
// words, or asked about as a box out of date.
test("a box the server finds with its last start unfinished is asked about whole, whatever its row said", () => {
  const row = { name: "a", state: "idle", agent: "claude", cover: "", stale: [] };
  const plan = boxRestartOlder(row, { ok: false, error: "x", unfinished: "the kit was not installed" }, groupOf);
  assert.equal(plan.path, "restart");
  assert.equal(plan.ask, true);
  assert.match(plan.says, /^This box's last start did not finish,/);
  assert.equal(boxRestartOlder(row, { ok: false, unfinished: "" }, groupOf), null);
  assert.equal(boxRestartOlder({ ...row, state: "stale" }, { ok: false, unfinished: "x" }, groupOf), null);
});

test("a stopped box or a failed start has nothing to restart, and no box has no plan", () => {
  assert.equal(boxRestartPlan({ name: "a", state: "stale" }, groupOf).can, false);
  assert.equal(boxRestartPlan({ name: "a", state: "unknown" }, groupOf).can, false);
  assert.equal(boxRestartPlan({ name: "a", state: "failed" }, groupOf).can, false);
  assert.equal(boxRestartPlan({ name: "a", state: "waiting" }, groupOf).can, true);
  assert.equal(boxRestartPlan({ name: "a", state: "starting" }, groupOf).can, false);
  assert.equal(boxRestartPlan({ name: "a", state: "not-reporting" }, groupOf).can, true);
  assert.equal(boxRestartPlan(null, groupOf), null);
});

// SKEIN-1922: a running box whose last start or relaunch brought it up and then failed at its
// provisioning keeps its own state, says why beside it, and Restart is the whole box, the only start
// that provisions. What would make it fail: the line dropped, or read for a `failed` box too (which
// says its start its own way), or the agent-only restart offered for a box it cannot finish.
test("a running box whose last start did not finish says so, and Restart is the whole box", () => {
  const box = {
    name: "a", state: "idle", agent: "claude", failure: "env exited non-zero",
    start: { step: "provision", doing: "Installing the kit, hooks and approved packages", number: 6, of: 7 },
  };
  const h = head(box);
  assert.equal(h.word, labelOf("idle"));
  assert.equal(h.detail, "It is running, but its last start stopped at step 6 of 7 (Installing the kit, hooks and "
    + "approved packages), so its hooks may not report what it is doing: env exited non-zero. Restart restarts the "
    + "whole box, which runs that step again.");
  const plan = boxRestartPlan(box, groupOf);
  assert.equal(plan.whole, true);
  assert.equal(plan.path, "restart");
  assert.equal(plan.can, true);
  assert.match(plan.says, /^This box's last start did not finish, and restarting Claude alone won't finish it\./);
  assert.equal(head({ ...box, failure: "" }).detail, "");
  assert.equal(boxRestartPlan({ ...box, failure: "" }, groupOf).whole, false);
  assert.match(head({ ...box, state: "failed" }).word, /failed to start/);
  assert.equal(boxRestartPlan({ ...box, state: "failed" }, groupOf).whole, false);
});

// SKEIN-1518: a start's spec is compared whole, so a box can wait on more than the switches. Fails if
// a key has no words on the page, where it would read as "the last update".
test("each thing a start is given is named when it changed", () => {
  const said = key => head({ state: "idle", cover: "older", stale: [key] }).detail;
  for (const [key, words] of [
    ["mounts", "a new folder was shared with the fleet"],
    ["store", "where its repository is kept was changed"],
    ["moved", "skein's own folder was moved"],
    ["cgroup", "the way a box's memory is limited was changed"],
    ["broker-address", "skein's GitHub broker moved"],
  ]) {
    assert.equal(said(key),
      `It started before ${words}, which only a restart of the whole box picks up: Restart does that.`);
  }
});

// SKEIN-2085. What would make it fail: a box at work stopped on one press, a box with no turn to cut
// off asked about, or Stop and Restart disagreeing about which that is.
test("Stop asks first of the boxes Restart asks first of", () => {
  for (const state of ["working", "live", "compacting", "waiting", "idle", "needs-input", "not-reporting", "ended"]) {
    assert.equal(!!boxStopAsk({ name: "a", state }, groupOf), boxRestartPlan({ name: "a", state }, groupOf).ask, state);
  }
  assert.equal(boxStopAsk({ name: "a", state: "working" }, groupOf).question, "Stop a?");
  assert.equal(boxStopAsk({ name: "a", state: "waiting" }, groupOf), null);
  assert.equal(boxStopAsk(null, groupOf), null);
});

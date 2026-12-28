import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  UPD_WORDS, updFellBack, updNextTry, updQuiet, updReleased, updRestartRefused, updRev, updRoll, updRollRefused, updRolledBack, updSeal, updSealSaid, updDoorwayRestored, updBoxesOld, updStalledMinutes, updVerdict, updVersionStatus, updVersionView,
} from "../src/update.mjs";

test("not knowing the remote is never being behind", () => {
  // Fails if an unanswered check, or a fleet with no checkout, is read as an update: the button
  // would light on a fleet that is current.
  assert.deepEqual(updVerdict({ running: "abc", source: "abc", remote: "", why: "timed out" }), { tone: "", text: "Could not ask GitHub: timed out." });
  assert.deepEqual(updVerdict({ running: "abc", source: "", remote: "def", behind: true }), { tone: "", text: UPD_WORDS.noCheckout });
  assert.equal(updVerdict({ running: "abc", source: "abc", remote: "def", behind: true }).tone, "behind");
  assert.deepEqual(updVerdict({ running: "a", source: "a", remote: "a" }), { tone: "ok", text: "This is the newest skein." });
});

test("an installed build waiting for a restart, and a binary that is not its checkout, are different sentences", () => {
  const restart = updVerdict({ source: "a", remote: "a", restartable: true, unbuilt: true });
  const unbuilt = updVerdict({ source: "a", remote: "a", unbuilt: true });
  assert.equal(restart.text, UPD_WORDS.restartable);
  assert.equal(unbuilt.text, UPD_WORDS.unbuilt);
  // GitHub not answering hides no build that is already installed (SKEIN-2165).
  assert.equal(updVerdict({ source: "a", remote: "", why: "timed out", restartable: true }).text, UPD_WORDS.restartable);
  // Being behind outranks both: it is what the pane was opened for.
  assert.equal(updVerdict({ source: "a", remote: "b", behind: true, restartable: true }).text, UPD_WORDS.behind);
});


test("a newer release is said with the way to update what is older, and nothing without one", () => {
  // Fails if a line is drawn for a fleet that is up to date, or the VM's command is shown where only
  // skein itself is older, or left out where the VM is.
  for (const none of [null, {}, { version: "", skein: false, machine: null }, { version: "0.3.0", skein: false, machine: null }]) assert.equal(updReleased(none), null);
  const skein = updReleased({ version: "0.3.0", skein: true, machine: null });
  assert.equal(skein.note, "0.3.0 is out");
  assert.match(skein.text, /^skein 0\.3\.0 is out\. Press Update skein/);
  assert.deepEqual([skein.cmd, skein.ends], ["", ""]);
  const vm = updReleased({ version: "0.3.0", skein: false, machine: "skein-fleet update" });
  assert.equal(vm.cmd, "skein-fleet update");
  assert.doesNotMatch(vm.text, /Update skein/);
  assert.match(vm.ends, /restarts, so everything running in your boxes ends/);
  const both = updReleased({ version: "0.3.0", skein: true, machine: "skein-fleet update" });
  assert.match(both.text, /Press Update skein.*host/);
  assert.equal(both.cmd, "skein-fleet update");
});

test("a revision is cut by cutting the sha, never the marker", () => {
  assert.equal(updRev("89cf36b-dirty"), "89cf36b");
  assert.equal(updRev("deadbeef".repeat(5)), "deadbeefdead");
  assert.equal(updRev(""), "");
  assert.equal(updRev(null), "");
});

test("a quiet log is no progress only when the server says so and the run has not ended", () => {
  assert.equal(updQuiet({ stalled: true, quiet: 610, done: false }), 610);
  assert.equal(updQuiet({ stalled: true, quiet: 610, done: true }), 0);
  assert.equal(updQuiet({ stalled: false, quiet: 610 }), 0);
  assert.equal(updStalledMinutes(610), 10);
  assert.equal(updStalledMinutes(30), 5);
});

test("a refused token is sent where that token is replaced", () => {
  // Fails if one sentence is used for every source: $GH_TOKEN and the host's gh login are not
  // replaced in the cockpit at all.
  assert.match(UPD_WORDS.tokenRefused("env"), /\$GH_TOKEN/);
  // The host command is the server's, and a fleet with none is given none (SKEIN-2079).
  assert.match(UPD_WORDS.tokenRefused("env", "sbx secret set github --sandbox f"), /environment \(sbx secret set github --sandbox f on your host\), then/);
  assert.match(UPD_WORDS.tokenRefused("env", null), /environment, then restart skein/);
  assert.match(UPD_WORDS.tokenRefused("gh"), /gh auth login/);
  assert.match(UPD_WORDS.tokenRefused("repo"), /Settings → GitHub identities/);
  assert.match(UPD_WORDS.tokenRefused("read"), /read token/);
  assert.notEqual(UPD_WORDS.tokenRefused("env"), UPD_WORDS.tokenRefused("gh"));
});

test("a refused restart says why, and offers the command when there is one", () => {
  const h = { port: 7878, server: 42, doorway: 0 };
  assert.deepEqual(updRestartRefused({ code: "no-doorway", holder: h }), { tone: "warn", text: UPD_WORDS.noDoorway(h), cmd: "kill 42", declined: UPD_WORDS.noDoorwayDeclined(h) });
  assert.deepEqual(updRestartRefused({ code: "nothing-newer", error: "Nothing newer." }), { tone: "", text: "Nothing newer.", cmd: "", declined: "" });
  assert.equal(updRestartRefused({ ok: false, error: "boom" }).text, "Could not restart: boom");
});

test("the restart's kill line says what leaving it unrun leaves (SKEIN-452)", () => {
  // Fails if the line is offered with no cost of declining, or if that sentence stops naming the
  // server it is about, or reads as a fault.
  const r = updRestartRefused({ code: "no-doorway", holder: { port: 7878, server: 42, doorway: 0 } });
  assert.match(r.declined, /^If you don't: this server \(pid 42\) goes on serving this page/);
  assert.match(r.declined, /Nothing breaks\.$/);
  assert.equal(updRestartRefused({ code: "no-doorway" }).declined, "", "no command, so nothing to decline");
});

test("Claude Code offers no Roll out, a Rust toolchain that passed does, and Remove is the server's word", () => {
  // Fails if the `automatic` check is dropped (claude rows get a Roll out), if it is widened to
  // every component (the toolchain loses its press), or if an untested agent CLI can be rolled out.
  const passed = { ok: true };
  const entry = (name, more = {}) => ({ name, bytes: 2 * 1048576, boxes: [], tested: passed, current: false, previous: false, removable: false, ...more });
  const view = updVersionView({ typescript: { entry: "typescript@5.9.3", published: false }, components: [
    { component: "claude", kind: "agent-cli", current: "claude@2.1.300", upstream: "2.1.302", floor: "2.1.300", automatic: true,
      waiting_to_restart: [{ name: "web-main", why: "turn", what: [] }],
      entries: [entry("claude@2.1.300", { current: true }), entry("claude@2.1.301"), entry("claude@2.1.302")] },
    { component: "rust", kind: "rust-toolchain", current: "1.98.0", automatic: false, waiting_to_restart: [],
      entries: [entry("1.98.0", { current: true }), entry("1.99.0"), entry("1.97.0", { removable: true, tested: null })] },
    { component: "codex", kind: "agent-cli", current: null, automatic: false, waiting_to_restart: [],
      entries: [entry("codex@1", { tested: { ok: false } }), entry("codex@2", { tested: null })] },
    { component: "gemini", kind: "agent-cli", current: null, entries: [] },
  ] });
  const offers = c => view.components.find(x => x.component === c).entries.map(e => [e.name, e.rollout, e.remove]);
  assert.deepEqual(offers("claude"), [["claude@2.1.302", false, false], ["claude@2.1.301", false, false], ["claude@2.1.300", false, false]]);
  assert.deepEqual(offers("rust"), [["1.97.0", true, true], ["1.99.0", true, false], ["1.98.0", false, false]]);
  assert.deepEqual(offers("codex"), [["codex@2", false, false], ["codex@1", false, false]]);
  // A component with nothing to say is not drawn.
  assert.deepEqual(view.components.map(c => c.component), ["claude", "rust", "codex"]);
  const claude = view.components[0];
  assert.equal(claude.line, "New boxes start on claude@2.1.300. Newest on npm: 2.1.302.");
  assert.equal(claude.floor, UPD_WORDS.floor("claude", "2.1.300"));
  assert.equal(claude.waiting.length, 1);
  assert.equal(view.components[2].line, "Nothing rolled out yet: the next box to start fetches codex, tests it and rolls it out first.");
  assert.match(view.typescript, /^skein's mod is type-checked with typescript@5\.9\.3 .*Not fetched yet/);
  assert.equal(updVersionView(null).components.length, 0);
});

test("a rollout the store no longer holds is said missing, never as what new boxes start on (SKEIN-1516)", () => {
  // Fails if the line reads `missing` as `current`, or if a component whose only word is a missing
  // rollout is not drawn at all.
  const view = updVersionView({ components: [
    { component: "claude", kind: "agent-cli", status: "missing", current: null, missing: "claude@2.1.301", floor: "2.1.300", automatic: true, entries: [] },
    { component: "rust", kind: "rust-toolchain", status: "missing", current: null, missing: "1.98.0", automatic: false, entries: [] },
  ] });
  assert.deepEqual(view.components.map(c => c.line), [
    "claude@2.1.301 is rolled out, but the fleet's store no longer holds it, so no box can be given it. The next box to start fetches claude 2.1.300, tests skein's mod against it and rolls it out first.",
    "1.98.0 is rolled out, but the fleet's store no longer holds it, so no box can be given it. Boxes use the toolchain the sandbox was set up with until a toolchain is rolled out again.",
  ]);
});

test("each toolchain whose fetch failed is said with its reason and its next try, even when that is all there is (SKEIN-1416)", () => {
  // Fails if the failures are dropped from the view, if a component with nothing else to say is
  // still left out, which is the fleet with no toolchain in its store, or if the time is read in
  // the wrong unit (seconds from the server, milliseconds here).
  const now = 1_000_000;
  const view = updVersionView({ components: [
    { component: "rust", kind: "rust-toolchain", current: null, missing: null, entries: [],
      failed: [{ name: "1.80.0-x", why: "error: no such host", next_try: now + 7200 }, { name: "1.81.0-x", why: "", next_try: 0 }] },
  ] }, now * 1000);
  assert.deepEqual(view.components.map(c => c.failed), [[
    { name: "1.80.0-x", line: "Could not add 1.80.0-x to the fleet's store. skein tries again by itself in about 2 hours.", why: "error: no such host" },
    { name: "1.81.0-x", line: "Could not add 1.81.0-x to the fleet's store. skein tries again by itself soon.", why: "It gave no reason." },
  ]]);
});

test("the next try of a failed fetch is said in minutes, then hours, and soon once it is due (SKEIN-1416)", () => {
  // Fails if a time that has come is counted ("in about 0 minutes"), or one unit is said as many.
  const said = secs => updNextTry(1000 + secs, 1000 * 1000);
  assert.deepEqual([-600, 0, 30, 300, 1800, 7200, 43200].map(said), [
    "soon", "soon", "in about 1 minute", "in about 5 minutes", "in about 30 minutes", "in about 2 hours", "in about 12 hours",
  ]);
});

test("each version's state is said in words", () => {
  assert.equal(updVersionStatus({ current: true }), "current");
  assert.equal(updVersionStatus({ previous: true }), "kept for rollback");
  assert.equal(updVersionStatus({}), "not tested yet");
  assert.equal(updVersionStatus({ tested: { ok: true } }), "passed its tests");
  assert.equal(updVersionStatus({ tested: { ok: false } }), "failed its tests");
});

test("an update whose build never answered is said until an install succeeds (SKEIN-1869)", () => {
  // Fails if the line keys on anything but `state=rolled-back`: drawn for no `release` (an install
  // that succeeded removed the file), it says the cockpit fell back when it did not; drawn for
  // `stopped`, it says a build is serving when none is.
  const fell = { state: "rolled-back", failed: "b2c3d4e", failed_build: "b2c3d4e-dirty", failed_why: "it exited with status 1 before answering", serving: "a1b2c3d", serving_build: "a1b2c3d" };
  assert.deepEqual(updFellBack(fell), {
    text: "The last update's build, b2c3d4e-dirty, did not start, so the cockpit is on the build before it, a1b2c3d.",
    why: "The doorway gave up on it because it exited with status 1 before answering. What it printed is in skein's server.log. Press Update skein to try it again.",
  });
  assert.equal(updFellBack(null), null);
  assert.equal(updFellBack(undefined), null);
  assert.equal(updFellBack({ ...fell, state: "stopped" }), null);
  // The build from before releases were kept has no revision: its sentence has no slot for one.
  assert.equal(
    updFellBack({ ...fell, serving: "before-releases", serving_build: "the build installed before this update" }).text,
    "The last update's build, b2c3d4e-dirty, did not start, so the cockpit is on the build that was installed before it.",
  );
});

test("the Roll back button offers the build before, and Roll forward once a person rolled back (SKEIN-1877)", () => {
  // Fails if the button is offered with no `previous`; if it is offered while the doorway's own
  // fall-back stands (then `previous` is the build that did not start, and Update is the way back);
  // if the label does not turn into Roll forward after a person's roll back; or if `to` is not the
  // release the server checks the press against.
  const prev = { name: "a1b2c3d", build: "a1b2c3d-dirty" };
  assert.equal(updRoll({}), null);
  assert.equal(updRoll({ previous: null }), null);
  assert.deepEqual(updRoll({ previous: prev }), {
    to: "a1b2c3d",
    label: "Roll back",
    ask: "Roll back to a1b2c3d-dirty? The cockpit restarts on it behind the same port, and this page reconnects by itself. Roll forward brings this build back.",
  });
  assert.equal(updRoll({ previous: prev, release: { state: "rolled-back" } }), null);
  assert.equal(updRoll({ previous: prev, release: { state: "stopped" } }), null);
  assert.deepEqual(updRoll({ previous: { name: "b2c3d4e", build: "b2c3d4e" }, release: { state: "rolled-back-by-person" } }), {
    to: "b2c3d4e",
    label: "Roll forward",
    ask: "Roll forward to b2c3d4e? The cockpit restarts on it behind the same port, and this page reconnects by itself.",
  });
  // The build from before releases were kept is offered too, in a sentence without a revision slot.
  assert.equal(
    updRoll({ previous: { name: "before-releases", build: "the build installed before this update" } }).ask,
    "Roll back to the build that was installed before this one? The cockpit restarts on it behind the same port, and this page reconnects by itself. Roll forward brings this build back.",
  );
});

test("a person's roll back is said as theirs, not as the doorway's fall-back (SKEIN-1877)", () => {
  // Fails if the line keys on anything but `rolled-back-by-person`: drawn for the doorway's
  // `rolled-back`, the pane would say twice that the cockpit went back, once as the person's doing;
  // and if `serving` and `previous` are swapped in the sentence.
  const mine = { state: "rolled-back-by-person", serving: "a1b2c3d", serving_build: "a1b2c3d", previous: "b2c3d4e", previous_build: "b2c3d4e-dirty" };
  assert.deepEqual(updRolledBack(mine), {
    text: "Rolled back by you: the cockpit is on a1b2c3d, the build before b2c3d4e-dirty.",
    why: "Roll forward runs the newer build again. Update skein installs the newest from GitHub.",
  });
  assert.equal(updRolledBack(null), null);
  assert.equal(updRolledBack({ ...mine, state: "rolled-back" }), null);
  assert.equal(updFellBack(mine), null);
  assert.equal(
    updRolledBack({ ...mine, serving: "before-releases", serving_build: "the build installed before this update" }).text,
    "Rolled back by you: the cockpit is on the build that was installed before b2c3d4e-dirty.",
  );
  // After a roll back the checkout is the newer build, which is not "a build that did not finish".
  assert.equal(updVerdict({ source: "b2c3d4e", remote: "b2c3d4e", unbuilt: true, release: mine }).text, UPD_WORDS.onEarlier);
  assert.equal(updVerdict({ source: "b2c3d4e", remote: "b2c3d4e", unbuilt: true }).text, UPD_WORDS.unbuilt);
});

test("a refused roll says why in the pane's words (SKEIN-1877)", () => {
  assert.deepEqual(updRollRefused({ code: "moved", error: "Not rolled." }), { tone: "warn", text: "Not rolled.", cmd: "", declined: "" });
  assert.equal(updRollRefused({ code: "nothing-to-roll-to", error: "Nothing." }).tone, "");
  assert.equal(updRollRefused({ error: "boom" }).text, "Could not roll: boom");
  assert.equal(updRollRefused({ code: "no-doorway", holder: { port: 7878, server: 12 } }).cmd, "kill 12");
});

test("an update whose new doorway did not start says the doorway from before was kept (SKEIN-1886)", () => {
  // Fails if the line keys on anything but `doorway-restored`: drawn for a fall-back or a roll back,
  // it says the new build is serving when the build before is; and if it names a build other than
  // `serving`, the new one, which is answering.
  const kept = { state: "doorway-restored", serving: "b2c3d4e", serving_build: "b2c3d4e-dirty" };
  assert.deepEqual(updDoorwayRestored(kept), {
    text: "The last update's new doorway did not start, so the cockpit kept the doorway from before it. The new build, b2c3d4e-dirty, is serving.",
    why: "What the new doorway printed is in skein's server.log. Press Update skein to try it again.",
  });
  assert.equal(updDoorwayRestored(null), null);
  assert.equal(updDoorwayRestored({ ...kept, state: "rolled-back" }), null);
  assert.equal(updDoorwayRestored({ ...kept, state: "rolled-back-by-person" }), null);
  assert.equal(updFellBack(kept), null);
  assert.equal(updRolledBack(kept), null);
  // A roll back stays on offer: the builds are as an install that succeeded left them.
  assert.equal(updRoll({ previous: { name: "a1b2c3d", build: "a1b2c3d" }, release: kept }).label, "Roll back");
});

test("server new, boxes old: running boxes on the build before's launcher or kit are named (SKEIN-1557)", () => {
  // Fails if a box the update did not leave behind is named (one not running, one current, one
  // older only for a setting a person changed); if a box older for its launcher or its kit, or
  // older with no key, is left out; or if the sentence calls the cockpit's build new after a roll
  // back, when it is the older one.
  const boxes = [
    { name: "kilo", cover: "older", stale: ["kit"] },
    { name: "alpha", cover: "older", stale: ["launcher", "scope"] },
    { name: "bare", cover: "older" },
    { name: "scoped", cover: "older", stale: ["scope"] },
    { name: "fresh", cover: "", stale: [] },
    { name: "stopped", state: "stale" },
  ];
  assert.deepEqual(updBoxesOld(boxes, null), {
    text: "The cockpit is on the new build, but 3 running boxes still run as the build before it started them: alpha, bare, kilo.",
    why: "A box picks up a build's launcher, setup scripts and agent tools only when it restarts. Restart them all here, or open one and press Restart; until then it keeps working as it is.",
    names: ["alpha", "bare", "kilo"],
  });
  assert.equal(
    updBoxesOld([boxes[0]], { state: "doorway-restored" }).text,
    "The cockpit is on the new build, but 1 running box still runs as the build before it started it: kilo.",
  );
  for (const state of ["rolled-back", "rolled-back-by-person"]) {
    assert.equal(
      updBoxesOld([boxes[0]], { state }).text,
      "1 running box started under a different build from the one the cockpit is on now: kilo.",
    );
  }
  assert.equal(updBoxesOld(boxes.slice(3), null), null);
  assert.deepEqual(updBoxesOld([{ name: "a", cover: "older", stale: ["plugin"] }], null).names, ["a"]);
  assert.equal(updBoxesOld(null, null), null);
});

test("the seal card is offered only while a schema change is held, and its confirmation says it is one way", () => {
  // Fails if a build holding nothing offers a seal, or if the press names a schema other than the
  // one the server offered: a stale page would then seal what it was not shown.
  assert.equal(updSeal(null), null);
  assert.equal(updSeal({ to: 2, changes: [] }), null);
  const o = updSeal({ to: 2, changes: ["boxes keep their files in a new place"] });
  assert.equal(o.to, 2);
  assert.equal(o.text, "This update holds back a change to how skein keeps your data: boxes keep their files in a new place.");
  assert.match(o.ask, /one way/);
  assert.match(o.ask, /build before cannot open your data/);
  assert.match(updSeal({ to: 3, changes: ["a", "b"] }).text, /holds back 2 changes/);
  assert.deepEqual(updSealSaid({ ok: true, schema: 2 }), { tone: "ok", text: UPD_WORDS.sealed });
  assert.deepEqual(updSealSaid({ code: "moved", error: "Not sealed." }), { tone: "warn", text: "Not sealed." });
  assert.equal(updSealSaid({ error: "disk full" }).text, "Could not seal: disk full");
});

test("a CLI with nothing rolled out says the next start makes one, never that boxes run the sandbox's own (SKEIN-1382)", () => {
  // Fails if the line goes back to the sandbox's own copy, which no box runs any more, or if the
  // floor the start fetches is not the one the server sent.
  const view = updVersionView({ components: [
    { component: "claude", kind: "agent-cli", current: null, floor: "2.1.300", automatic: true, waiting_to_restart: [],
      entries: [{ name: "claude@2.1.300", bytes: 1, boxes: [], tested: { ok: false }, current: false, removable: false }] },
  ] });
  assert.equal(view.components[0].line,
    "Nothing rolled out yet: the next box to start fetches claude 2.1.300, tests skein's mod against it and rolls it out first.");
  assert.doesNotMatch(view.components[0].line, /sandbox's own/);
});

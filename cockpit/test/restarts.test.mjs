import test from "node:test";
import assert from "node:assert/strict";
import { RST_WORDS, restartsAsk, restartsClock, restartsSaid } from "../src/restarts.mjs";

// Broken by: the counts of idle and working boxes swapped or left out; a box that cannot hear the
// notice not marked, or an idle one marked; the names sent not being the ones shown.
test("before it is pressed it says what restarts, what runs, and which box may not hear", () => {
  const ask = restartsAsk([
    { name: "c", work: [], hears: false },
    { name: "web", work: ["1 subagent"], hears: true },
    { name: "api", work: ["a turn"], hears: false },
  ]);
  assert.equal(ask.text, "This restarts 3 boxes: 1 is idle and restarts at once, and 2 have work running and get 2 minutes' notice, or less once idle. Files and conversations are kept. A few restart at a time.");
  assert.equal(ask.go, "Restart 3 boxes");
  assert.deepEqual(ask.names, ["c", "web", "api"]);
  assert.deepEqual(ask.rows, [
    { name: "api", says: "a turn", warn: RST_WORDS.deaf },
    { name: "web", says: "1 subagent", warn: "" },
    { name: "c", says: "idle", warn: "" },
  ]);
  assert.match(restartsAsk([{ name: "c", work: [] }]).text, /^This restarts 1 box: 1 is idle and restarts at once\. /);
  assert.equal(restartsAsk([]), null);
});

// Broken by: the time not counted down from when the server gave it; the reason a box asked for
// more time left out; a box in line shown with no word; buttons offered with nothing left waiting.
test("a run counts down each box with work running and says what each asked", () => {
  const run = {
    standing: true, cancelled: false, boxes: [
      { name: "a", state: "restarted", worked: false },
      { name: "b", state: "restarted", worked: false },
      { name: "c", state: "restarting", worked: false },
      { name: "d", state: "waiting", worked: false },
      { name: "web", state: "waiting", left: 495, worked: true, more: { id: "t", minutes: 7, why: "tests are finishing" } },
      { name: "api", state: "waiting", left: 103, worked: true },
    ],
  };
  const said = restartsSaid(run, 3);
  assert.equal(said.text, "Restarting 6 boxes. 2 were idle and are done. c is restarting now. d is next. 2 have work running: api in 1:40, web in 8:12 (asked for 7 more minutes: \"tests are finishing\").");
  assert.equal(said.waits, true);
  assert.match(restartsSaid(run, 200).text, /api next, web in 4:55/);
  // Told together, they count down together: one time for all of them. Broken by: a time each.
  const together = ["api", "docs", "web"].map(name => ({ name, state: "waiting", left: 103, worked: true }));
  assert.match(restartsSaid({ ...run, boxes: [...together, run.boxes[4]] }, 0).text, /4 have work running: api, docs and web in 1:43, web in 8:15 \(asked/);
  assert.equal(restartsSaid({ ...run, boxes: run.boxes.slice(0, 3) }, 0).waits, false);
  assert.equal(restartsClock(-4), "0:00");
});

// Broken by: a box that did not come back counted as restarted or left out; Cancel's count taken
// from every box; a run the server no longer gives still shown; a failure said to mean that no box
// was restarted.
test("a run that is over says what came of it", () => {
  const over = boxes => restartsSaid({ standing: false, cancelled: false, boxes }, 0);
  const a = { name: "a", state: "restarted" }, b = { name: "b", state: "failed", why: "no disk left." };
  assert.deepEqual(over([a, b]), { standing: false, text: "Restarted 1 box. b did not restart fully: no disk left.", bad: true, waits: false });
  assert.equal(over([b]).text, "b did not restart fully: no disk left.");
  assert.equal(over([{ name: "c", state: "stopped" }]).text, "No box was restarted. c was stopped meanwhile.");
  const cancelled = restartsSaid({ standing: false, cancelled: true, boxes: [a, { name: "c", state: "cancelled" }] }, 0);
  assert.equal(cancelled.text, "Cancelled. 1 box had already restarted.");
  assert.equal(restartsSaid({ standing: false, cancelled: true, boxes: [{ name: "c", state: "cancelled" }] }, 0).text, "Cancelled. No box had restarted.");
  assert.equal(over([{ name: "s", state: "stopped" }, a]).text, "Restarted 1 box. s was stopped meanwhile.");
  assert.equal(restartsSaid(null, 0), null);
});

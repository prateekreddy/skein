import { strict as assert } from "node:assert";
import { test } from "node:test";
import { fleetAgo } from "../src/fleetset.mjs";
import { groupOf } from "../src/groups.mjs";
import { moveGoes, moveInFlight, movePassProblem, moveSteps, moveTargets } from "../src/movedlg.mjs";

// Broken by: a machine that holds no repos, that was never heard, or that speaks another protocol
// offered as a place to move to, or one that answered once and does not now; the Holds-off reason said in other words than the design's.
test("the To list offers only a machine that holds repos and answers, and says why the others cannot be picked", () => {
  const status = (more) => ({ fleet_id: "f", machine: "m", protocol: 1, arch: "aarch64", cores: 12, holds_repos: true, takes_jobs: true, ...more });
  const rows = moveTargets([
    { fleet_id: "a", name: "mac-studio", heard: { ago: 5, status: status({}) } },
    { fleet_id: "b", name: "builder", heard: { ago: 3, status: status({ holds_repos: false }) } },
    { fleet_id: "c", name: "laptop", heard: { missed: "connection refused" } },
    { fleet_id: "d", name: "old", heard: { ago: 1, status: status({ protocol: 0 }) } },
    { fleet_id: "e", name: "asleep", heard: { ago: 90000, missed: "no route to host", status: status({}) } },
  ], 1, fleetAgo);
  assert.deepEqual(rows.map(r => [r.name, r.ok]), [["mac-studio", true], ["builder", false], ["laptop", false], ["old", false], ["asleep", false]]);
  assert.equal(rows[0].says, "12 cores · aarch64 · seen 5 s ago");
  assert.equal(rows[1].says, "Takes jobs only. Turn on Holds repos and boxes there to move a repo to it.");
  assert.match(rows[2].says, /^Not reachable from here: connection refused/);
  assert.match(rows[3].says, /different skein/);
  assert.equal(rows[4].says, "Not reachable from here: no route to host · seen 25 h ago");
  assert.deepEqual(moveTargets(null, 1), []);
});

// Broken by: another repo's agents or jobs counted; a waiting job counted as running; the warning
// said when nothing is in flight; the boxes left unnamed.
test("the warning counts this repo's agents mid-turn and its heavy jobs running", () => {
  const boxes = [
    { name: "acme-a", repo: "acme", state: "working" },
    { name: "acme-b", repo: "acme", state: "working" },
    { name: "acme-c", repo: "acme", state: "idle" },
    { name: "zed-a", repo: "zed", state: "working" },
  ];
  const jobs = { jobs: [{ repo: "acme", box: "acme-c", state: "granted" }, { repo: "acme", state: "waiting" }, { repo: "zed", state: "granted" }] };
  const w = moveInFlight(boxes, jobs, "acme", groupOf);
  assert.deepEqual(w.agents, ["acme-a", "acme-b"]);
  assert.equal(w.jobs, 1);
  assert.equal(w.says, "2 agents are mid-turn (acme-a, acme-b) and 1 heavy job is running (acme-c). They are stopped at step 1. Wait for them, or move now and lose the turn in progress.");
  assert.equal(moveInFlight(boxes, null, "zed", groupOf).says.startsWith("1 agent is mid-turn (zed-a)."), true);
  assert.equal(moveInFlight([], { jobs: [] }, "acme", groupOf).says, "");
});

const PLAN = {
  boxes: [{ key: "acme-a", bytes: 2048, size: "2 KB" }], boxes_total: { bytes: 2048, size: "2 KB" },
  shared: { bytes: 1024, size: "1 KB" }, memories: { bytes: 10, size: "10 bytes" }, caches: { bytes: 5 << 20, size: "5.0 MB" },
  total: { bytes: 3082, size: "4 KB" }, total_with_caches: { bytes: 3082 + (5 << 20), size: "5.0 MB" }, free: { bytes: 7000, size: "7 KB" },
};
// Broken by: the caches ticked unless asked, or counted in the total when unticked; a box's size
// left out; free space that cannot hold the bundle and its sealed copy not said.
test("What goes ticks everything but the caches, and the total follows the caches' tick", () => {
  const off = moveGoes(PLAN, false);
  assert.deepEqual(off.rows.map(r => [r.key, r.on, r.fixed]), [["boxes", true, true], ["shared", true, true], ["memories", true, true], ["settings", true, true], ["caches", false, false]]);
  assert.match(off.rows[0].says, /^acme-a \(2 KB\): checkouts, branches/);
  assert.equal(off.total, "4 KB");
  assert.equal(off.tight, false);
  const on = moveGoes(PLAN, true);
  assert.equal(on.total, "5.0 MB");
  assert.equal(on.tight, true);
});

// Broken by: steps 3 and 4 ticked for a move by file, which happen on the other machine; a step
// ticked before its stage; the copy kept here ticked before the file is written.
test("the five steps tick as the move goes, and a file's steps 3 and 4 wait for the other machine", () => {
  const ticks = stage => moveSteps("", stage, "4 KB").map(s => s.done ? "x" : s.now ? ">" : "-").join("");
  assert.equal(ticks(""), "-----");
  assert.equal(ticks("stop"), ">----");
  assert.equal(ticks("pack"), "x>---");
  assert.equal(ticks("seal"), "x>---");
  assert.equal(ticks("done"), "xx--x");
  const file = moveSteps("", "", "4 KB");
  assert.equal(file[1].text, "Write the file, sealed with your passphrase (about 4 KB)");
  assert.equal(file[2].there && file[3].there, true);
  assert.equal(moveSteps("mac-studio", "", "").map(s => s.text)[1], "Copy to mac-studio");
});

// Broken by: a move to a machine's send, check or start stage read as not begun, or its done read
// as only this machine's part (steps 3 and 4 are this move's own, not the other machine's to do).
test("a move to a machine ticks the copy, the check and the start there as each is done", () => {
  const ticks = stage => moveSteps("mac-studio", stage, "4 KB").map(s => s.done ? "x" : s.now ? ">" : "-").join("");
  assert.equal(ticks("pack"), "x>---");
  assert.equal(ticks("send"), "x>---");
  assert.equal(ticks("check"), "xx>--");
  assert.equal(ticks("start"), "xxx>-");
  assert.equal(ticks("done"), "xxxxx");
  assert.equal(moveSteps("mac-studio", "", "").some(s => s.there), false);
});

// Broken by: an empty, short, or mistyped passphrase accepted.
test("a file's passphrase is typed twice, the same, and long enough", () => {
  assert.match(movePassProblem("", ""), /^Type a passphrase/);
  assert.match(movePassProblem("short", "short"), /at least 8/);
  assert.equal(movePassProblem("correct horse", "correct hoarse"), "The two passphrases differ.");
  assert.equal(movePassProblem("correct horse", "correct horse"), "");
});

import { strict as assert } from "node:assert";
import { test } from "node:test";
import { leftRunning, leftRunningPass } from "../src/leftrunning.mjs";

const FOUND = [
  { text: "1 container belongs to no box", offers: [
    { lead: "stopping:", command: "docker stop x" },
    { lead: "deleting:", command: "docker rm -f x", destructive: true },
  ] },
];

// Broken by: an empty answer drawn as a panel, or an absent one (no look yet) drawn at all.
test("nothing found, and no look yet, draw nothing", () => {
  assert.equal(leftRunning([], 600), null);
  assert.equal(leftRunning(undefined, 600), null);
  assert.equal(leftRunning(null, 600), null);
});

// Broken by: the warning dropped from a command that destroys, or put on one that does not.
test("each command keeps its words, and one that destroys something says so", () => {
  const { note, said } = leftRunning(FOUND, 600);
  assert.deepEqual(said[0].offers.map(o => [o.command, !!o.warn]), [["docker stop x", false], ["docker rm -f x", true]]);
  assert.match(note, /none of this/);
  assert.match(note, /every 10 minutes/);
});

// Broken by: a Docker that did not answer read as nothing found, or told with a note about commands
// there are none of.
test("a Docker that did not answer is said, with no word of commands", () => {
  const { note, said } = leftRunning([{ text: "docker did not answer" }], 0);
  assert.deepEqual(said, [{ text: "docker did not answer", offers: [] }]);
  assert.equal(note, "");
});

// Broken by: reading again on every event, or before the first pass has ended.
test("a pass is read once, when it has ended", () => {
  const loop = { name: "unowned", every_secs: 600, last_ended: "2026-12-25T10:00:00Z" };
  assert.deepEqual(leftRunningPass([{ name: "other" }, loop], ""), { ended: loop.last_ended, every: 600 });
  assert.equal(leftRunningPass([loop], loop.last_ended), null);
  assert.equal(leftRunningPass([{ ...loop, last_ended: null }], ""), null);
  assert.equal(leftRunningPass(undefined, ""), null);
});

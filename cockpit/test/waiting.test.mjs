import { strict as assert } from "node:assert";
import { test } from "node:test";
import { waitingCount, waitingReason } from "../src/waiting.mjs";

const say = (why, what = []) => waitingReason({ name: "web-main", why, what });

test("each reading that holds a box back is said in its own sentence, with what ends it", () => {
  // Fails if two readings share a sentence (the pane then cannot tell a box mid-turn from one with
  // a dev server left running), or if a sentence loses what the box is waiting for.
  assert.equal(say("turn"), "web-main is in the middle of a turn. It moves once the turn is over.");
  assert.equal(say("asking"), "web-main is asking you something in its session. It moves once you have answered and its turn is over.");
  assert.equal(say("owner"), "web-main is waiting for your answer to something it asked for. It moves once you have answered.");
  assert.equal(say("not-reporting"), "skein cannot tell whether web-main is idle: its session is not reporting what it is doing. It moves once that can be read.");
  assert.equal(say("requests-unread"), "skein cannot tell whether web-main is idle: what it has asked of you could not be read. It moves once that can be read.");
  assert.equal(say("processes-unread"), "skein cannot tell whether web-main is idle: what is running in it could not be read. It moves once that can be read.");
});

test("a box whose session cannot say it is idle is told apart, with the restart that cures it", () => {
  // Fails if this box is said to be idle or merely not known: it is the one box that never moves
  // by itself, and the sentence is the only place the owner learns a restart fixes that.
  assert.equal(say("no-facts"), "web-main will not move by itself: its session started before skein could tell a finished turn from one with a subagent still at work. Restart it once, and after that it moves when idle.");
});

test("the other processes are named, and the subagents counted", () => {
  // Fails if the names the server sent are dropped ("something else" is what the owner already
  // knew), or if one subagent and several read the same.
  assert.equal(say("processes", ["node (pid 20)", "cargo (pid 21)", "2 more"]),
    "web-main has something else running: node (pid 20), cargo (pid 21), 2 more. It moves once that has stopped.");
  assert.equal(say("processes"), "web-main has something else running. It moves once that has stopped.");
  assert.equal(say("subagents", ["1"]), "web-main has a subagent still running. It moves once it has finished.");
  assert.equal(say("subagents", ["3"]), "web-main has 3 subagents still running. It moves once they have finished.");
  assert.equal(say("subagents"), "web-main has a subagent still running. It moves once it has finished.");
});

test("an idle box is said to be idle, with the stretch the server gives", () => {
  // Fails if the stretch is a number of the page's own rather than the server's, or if a missing
  // one is drawn as "NaN minutes".
  assert.equal(say("idle", ["10"]), "web-main is idle. It moves once it has stayed idle for 10 minutes.");
  assert.equal(say("idle", ["1"]), "web-main is idle. It moves once it has stayed idle for 1 minute.");
  assert.equal(say("idle"), "web-main is idle. It moves once it has stayed idle for a while.");
});

test("a reading this page does not know is not known, never idle", () => {
  // Fails if an unknown `why` falls through to the idle sentence: a server with a new reason would
  // then show a held box as about to move.
  assert.equal(say("something-new"), "skein cannot tell why web-main has not moved yet.");
  assert.equal(waitingReason({ name: "web-main" }), "skein cannot tell why web-main has not moved yet.");
  assert.equal(waitingReason(null), "skein cannot tell why a box has not moved yet.");
});

test("the count is of boxes still to move", () => {
  // Fails if one box is said in the plural, or the count is not the list's.
  assert.equal(waitingCount([{}]), "1 running box has not moved onto it yet.");
  assert.equal(waitingCount([{}, {}, {}]), "3 running boxes have not moved onto it yet.");
});

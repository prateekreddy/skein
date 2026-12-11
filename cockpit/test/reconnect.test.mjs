import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  TERM_RETRY_MS, termAfterClose, termMayTry, termNext, termSays,
} from "../src/reconnect.mjs";

// The server's words, spelled as terminal.rs spells them (`AFTER_*`), not read from the module.
test("a close skein wrote is read by its first word, and any other close is the connection gone", () => {
  assert.equal(termAfterClose(1006, ""), "drop");
  assert.equal(termAfterClose(1000, "retry"), "drop");
  assert.equal(termAfterClose(4001, "child-ended the command exited 127"), "child-ended");
  assert.equal(termAfterClose(4001, "wait-pty"), "wait-pty");
  assert.equal(termAfterClose(4001, "wait-box"), "wait-box");
  assert.equal(termAfterClose(4001, "retry"), "retry");
  assert.equal(termAfterClose(4001, "no-watch"), "no-watch");
  // A word this build has never heard of cannot claim to be watching anything.
  assert.equal(termAfterClose(4001, "something-new later"), "no-watch");
  assert.equal(termAfterClose(4001, ""), "no-watch");
});

// The owner's delays, and the owner's Q2: a drop is tried on them too, under the card.
test("a dropped terminal and skein's own failure are tried at 3s, 10s, 30s, 60s and 120s, then offer the button", () => {
  assert.deepEqual(TERM_RETRY_MS, [3000, 10000, 30000, 60000, 120000]);
  for (const after of ["drop", "retry"]) {
    const waits = [0, 1, 2, 3, 4].map(n => termNext(after, n).retryIn);
    assert.deepEqual(waits, [3000, 10000, 30000, 60000, 120000], after);
    for (let n = 0; n < 5; n++) assert.equal(termNext(after, n).offer, false, `${after} try ${n + 1} offers a button`);
    const spent = termNext(after, 5);
    assert.equal(spent.retryIn, 0, `${after} goes on trying after the fifth`);
    assert.equal(spent.offer, true, `${after} offers nothing once the tries are spent`);
  }
  assert.equal(termNext("drop", 0).cover, true);
  assert.equal(termNext("retry", 0).cover, false);
});

// The closes that must not be retried on a timer.
test("a finished command is left alone, a refusal waits for its condition, and no-watch only offers", () => {
  assert.deepEqual(termNext("child-ended", 0), { cover: false, retryIn: 0, waitFor: "", offer: false });
  assert.deepEqual(termNext("wait-pty", 0), { cover: false, retryIn: 0, waitFor: "wait-pty", offer: false });
  assert.deepEqual(termNext("wait-box", 3), { cover: false, retryIn: 0, waitFor: "wait-box", offer: false });
  assert.deepEqual(termNext("no-watch", 0), { cover: false, retryIn: 0, waitFor: "", offer: true });
});

// A pane that is trying says when and has no button; one that is not has the button and says why.
test("what a closed terminal says: when it tries next, or why it does not, never both", () => {
  const now = 1_000_000;
  const drop = termSays("drop", termNext("drop", 1), 2, now + 9400, now);
  assert.deepEqual(drop, { title: "terminal not connected",
    body: "Reconnecting by itself: next try in 10s (2 of 5).", offer: false });
  const dropSpent = termSays("drop", termNext("drop", 5), 5, 0, now);
  assert.equal(dropSpent.offer, true);
  assert.match(dropSpent.body, /tried to reconnect 5 times over 4 minutes/);
  assert.deepEqual(termSays("retry", termNext("retry", 0), 1, now + 3000, now), {
    title: "skein could not open this terminal — trying again",
    body: "It retries on its own: next try in 3s (1 of 5). Nothing in your box is wrong.", offer: false });
  assert.equal(termSays("retry", termNext("retry", 5), 5, 0, now).offer, true);
  assert.equal(termSays("no-watch", termNext("no-watch", 0), 0, 0, now).offer, true);
  // The terminal's own words are all there is for these: no strip (Q2).
  for (const after of ["child-ended", "wait-pty", "wait-box"]) {
    assert.equal(termSays(after, termNext(after, 0), 0, 0, now), null, after);
  }
});

test("an automatic try waits at least 3s after the last one, whatever woke it", () => {
  assert.equal(termMayTry(0, 5000), true);
  assert.equal(termMayTry(5000, 7999), false);
  assert.equal(termMayTry(5000, 8000), true);
});

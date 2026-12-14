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

// SKEIN-1821. The box's session could not be brought back and the attach that followed failed: it
// was closed as `child-ended`, which offers nothing, so a reload was the only retry. Fails if
// `not-restored` is missing from the words this page knows (it reads as `no-watch`: a button, no
// tries), if `termNext` leaves it off the backoff, or if it borrows `retry`'s "Nothing in your box is
// wrong", which is false when the cause is a missing checkout.
test("a session that could not be restored is tried on the backoff, then offers the button, and does not blame skein", () => {
  assert.equal(termAfterClose(4001, "not-restored the command exited 1"), "not-restored");
  const waits = [0, 1, 2, 3, 4].map(n => termNext("not-restored", n));
  assert.deepEqual(waits.map(w => w.retryIn), TERM_RETRY_MS);
  for (const w of waits) assert.deepEqual({ cover: w.cover, offer: w.offer, waitFor: w.waitFor }, { cover: false, offer: false, waitFor: "" });
  assert.deepEqual(termNext("not-restored", 5), { cover: false, retryIn: 0, waitFor: "", offer: true });
  const now = 1_000_000;
  assert.deepEqual(termSays("not-restored", termNext("not-restored", 0), 1, now + 3000, now), {
    title: "skein could not start this box's session — trying again",
    body: "Each try starts it again: next try in 3s (1 of 5). Fix what the terminal says and it opens.", offer: false });
  assert.deepEqual(termSays("not-restored", termNext("not-restored", 5), 5, 0, now), {
    title: "skein could not start this box's session",
    body: "It tried 5 times over 4 minutes. Press Try again once what the terminal says is fixed.", offer: true });
  // And a command that simply finished keeps what it had: nothing.
  assert.equal(termAfterClose(4001, "child-ended the command exited 1"), "child-ended");
  assert.equal(termSays("child-ended", termNext("child-ended", 0), 0, 0, now), null);
});

// SKEIN-1822. A page on an origin skein refuses: the server's 4003 (door.rs `CLOSE_ORIGIN_REFUSED`,
// spelled here rather than read from the module) is its own answer, never a drop, and the pane does
// not try again by itself, because what fixes it is a setting read when skein-server starts.
// Fails if `termAfterClose` lets 4003 fall through to "drop" (five reconnects and "once skein is
// reachable"), or if the words lose the setting, the host to put in it, what declining costs, or
// the button.
import { termOriginSays } from "../src/reconnect.mjs";
test("a page on an origin skein refuses says so, names the setting and the host, and only offers", () => {
  assert.equal(termAfterClose(4003, "origin"), "origin");
  assert.equal(termAfterClose(4003, ""), "origin");
  const next = termNext("origin", 0);
  assert.deepEqual(next, { cover: false, retryIn: 0, waitFor: "", offer: true });
  const page = { origin: "https://proxy.local:8443", hostname: "proxy.local" };
  const said = termSays("origin", next, 0, 0, 0, page);
  assert.equal(said.title, "skein does not serve this page's address");
  assert.match(said.body, /open at https:\/\/proxy\.local:8443,/);
  assert.match(said.body, /add proxy\.local to SKEIN_ALLOWED_ORIGINS where skein-server is started/);
  assert.match(said.body, /restart skein-server, and press Try again\./);
  // What declining costs, last (SKEIN-1839): no terminal here, and the boxes untouched.
  assert.match(said.body, /Until you do one or the other, no terminal opens on this page; the boxes themselves go on working\.$/);
  assert.doesNotMatch(said.body, /reachable/);
  assert.equal(said.offer, true);
  assert.deepEqual(termSays("origin", next, 0, 0, 0, page), termOriginSays(page));
  // An IPv6 literal is listed without its brackets, as `origin_host` compares it.
  assert.match(termOriginSays({ origin: "http://[fd00::1]:7878", hostname: "[fd00::1]" }).body, /add fd00::1 to /);
});

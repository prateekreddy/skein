// What a tick from `/api/events` does to the board the page holds, and the stream's backoff
// (cockpit/src/stream.mjs, SKEIN-1523). The page's wiring is tests/ui/stream.mjs.
import { test } from "node:test";
import assert from "node:assert/strict";
import { boardAfter, boardOver, gaugesFrom, lostLine, staleAsks, startingLine, streamRetryIn, STREAM_RETRY_MS } from "../src/stream.mjs";
import { localStamp } from "../src/ago.mjs";

const box = (name, state, age) => ({ name, state, age_secs: age });

// Fails on: a change applied by replacing the list (b goes), by appending a box it already held
// (a twice), or ignoring `gone` (c stays).
test("a change replaces what moved, keeps what did not, drops what went and adds what is new", () => {
  const held = [box("a", "live", 1), box("b", "live", 2), box("c", "live", 3)];
  const next = boardAfter(held, 0, { event: "changed", boxes: [box("a", "waiting", 0), box("d", "live", 0)], gone: ["c"] }, 0);
  assert.deepEqual(next.boxes.map(b => `${b.name}:${b.state}`), ["a:waiting", "b:live", "d:live"]);
});

// Fails on: a held row left at the age it arrived with while `at` moves on, which turns a quiet
// box's "1m ago" back into "2s ago" at every change to another box.
test("a row the change does not carry is aged by the time it was held", () => {
  const next = boardAfter([box("b", "live", 2), box("u", "live", null)], 5_000, { event: "changed", boxes: [], gone: [] }, 65_000);
  assert.equal(next.boxes[0].age_secs, 62);
  assert.equal(next.boxes[1].age_secs, null, "an unknown age stays unknown, never becomes a number");
  assert.equal(next.at, 65_000);
});

// Fails on: the figures read from another field than the server's `resources` and `limits` (the
// rail draws "no reading" over a sandbox that answered); a missing one left undefined rather than
// null, which the gauges read as an answer; and a tick that is not the gauges taken for them.
test("the gauges are the figures a gauges tick carries, and nothing else is", () => {
  const resources = { cpus: 8, cpu_busy: 2.5, mem_total: 16384, mem_used: 4096 };
  const limits = { read_at: 7, from_box: "a", five_hour: { used_percentage: 42, resets_at: 9 }, seven_day: null };
  assert.deepEqual(gaugesFrom({ event: "gauges", resources, limits }), { res: resources, limits });
  assert.deepEqual(gaugesFrom({ event: "gauges", resources: null }), { res: null, limits: null });
  assert.equal(gaugesFrom({ event: "queue", resources, limits }), null);
  assert.equal(gaugesFrom(null), null);
});

// Fails on: a snapshot merged into the held board rather than replacing it.
test("a snapshot is the whole board", () => {
  const next = boardAfter([box("old", "live", 1)], 0, { event: "snapshot", boxes: [box("a", "live", 1)] }, 9);
  assert.deepEqual(next, { boxes: [box("a", "live", 1)], at: 9 });
});

// Fails on: a change applied to no board, which would draw a fleet of only the boxes that moved.
test("a change with no board held, and a tick that is not the board's, are not applied", () => {
  assert.equal(boardAfter(null, 0, { event: "changed", boxes: [box("a", "live", 1)], gone: [] }, 0), null);
  assert.equal(boardAfter([], 0, { event: "queue", waiting: [] }, 0), null);
  assert.equal(boardAfter([], 0, null, 0), null);
});

// An answer to a read of the list, landing after newer ticks (SKEIN-2059). Fails on: the answer drawn
// as it came (a goes back to "stale", c comes back); dropped whole for the ticks (b, which only the
// answer knows moved, stays as it was); the ticks applied newest first (a ends "starting"); or an
// answer with nothing newer than it changed at all.
test("ticks that came while a read of the list was on its way stand over its answer", () => {
  const listed = [box("a", "stale", 1), box("b", "waiting", 2), box("c", "live", 3)];
  const ticks = [
    { event: "changed", boxes: [box("a", "starting", 0)], gone: ["c"] },
    { event: "changed", boxes: [box("a", "live", 0), box("d", "live", 0)], gone: [] },
  ];
  assert.deepEqual(boardOver(listed, ticks, 7).boxes.map(b => `${b.name}:${b.state}`), ["a:live", "b:waiting", "d:live"]);
  assert.deepEqual(boardOver(listed, [], 7), { boxes: listed, at: 7 });
});

// Fails on: a fixed delay, or one that grows without bound.
test("the stream is opened again soon after a blip and no more than every half minute after", () => {
  assert.equal(streamRetryIn(0), 1000);
  assert.ok(streamRetryIn(1) > streamRetryIn(0));
  assert.equal(streamRetryIn(99), STREAM_RETRY_MS[STREAM_RETRY_MS.length - 1]);
  assert.equal(streamRetryIn(99), 30000);
});

// What a `stale` asks (SKEIN-1938). Fails on: a dialog's wait not woken by its route (only the
// page's own table read), a wait woken by another route, the table's ask dropped when a dialog
// also waits, or an inherited name such as "constructor" taken for a route.
test("a stale route asks the page's own ask and every dialog waiting on it, and nothing else", () => {
  const jobs = () => {}, first = () => {}, second = () => {}, other = () => {};
  const table = { "/api/fleet/jobs": jobs };
  const waits = new Map([["/api/acts/create-a", new Set([first, second])], ["/api/acts/create-b", new Set([other])]]);
  assert.deepEqual(staleAsks(table, waits, "/api/acts/create-a"), [first, second]);
  assert.deepEqual(staleAsks(table, waits, "/api/fleet/jobs"), [jobs]);
  waits.set("/api/fleet/jobs", new Set([other]));
  assert.deepEqual(staleAsks(table, waits, "/api/fleet/jobs"), [jobs, other]);
  assert.deepEqual(staleAsks(table, waits, "/api/nothing-shown"), []);
  assert.deepEqual(staleAsks(table, waits, "constructor"), []);
  assert.deepEqual(staleAsks(table, waits, undefined), [], "a tick that named no route asks nothing");
});

// Broken by: a line without the time, or one saying "what is shown" over an empty page.
test("the line for a server that does not answer says since when, and what is on screen", () => {
  const at = new Date(2026, 5, 1, 9, 5).getTime();
  assert.equal(lostLine(at, true, at + 6000, localStamp),
    "Not connected to skein since 09:05. What is shown is from before that. It is trying again by itself.");
  assert.equal(lostLine(at, false, at + 6000, localStamp), "Not connected to skein since 09:05. It is trying again by itself.");
  assert.equal(lostLine(at, false, at + 86400000, localStamp), "Not connected to skein since 2026-06-01 09:05. It is trying again by itself.");
});

// A server that answers and is still starting (SKEIN-2120). What would make it fail: any other
// refusal taken for one, the command given before the step has taken too long, or a command that ends
// what runs in the boxes given without that.
test("a server that is still starting is said in its own words", () => {
  const said = { error: "skein is starting. It is mending the fleet.", starting: true, command: "sbx exec f x" };
  assert.equal(startingLine(said, true),
    "skein is starting. It is mending the fleet. What is shown is from before that. This page goes on by itself when it is ready.");
  assert.equal(startingLine({ ...said, slow: true }, false),
    "skein is starting. It is mending the fleet. To start skein again, run this on your host: sbx exec f x");
  assert.equal(startingLine({ ...said, slow: true, ends: "Your boxes' work ends." }, false),
    "skein is starting. It is mending the fleet. To start skein again, run this on your host. Your boxes' work ends. The command: sbx exec f x");
  for (const other of [null, {}, { error: "no" }]) assert.equal(startingLine(other, true), null);
});

// Fails on: a stopped skein not said, or its owner not told what starts it.
test("a skein that is stopped is said, and to its owner with what starts it", () => {
  const said = { error: "The cockpit is not running.", stopped: true };
  assert.equal(startingLine({ ...said, command: "sbx exec f x" }, true),
    "The cockpit is not running. To start skein again, run this on your host: sbx exec f x");
  assert.equal(startingLine({ ...said, command: "stop && start", ends: "Your boxes' work ends." }, true),
    "The cockpit is not running. To start skein again, run this on your host. Your boxes' work ends. The command: stop && start");
  assert.equal(startingLine(said, true), "The cockpit is not running.");
  assert.equal(startingLine({ ...said, command: "x", roll: { to: "a", build: "a1", forward: false } }, true),
    "The cockpit is not running. The build before it is kept: reload this page to roll back to it. To start skein again, run this on your host: x");
});

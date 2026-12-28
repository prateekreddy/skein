// The rail's 5-hour and weekly gauges (SKEIN-1631). The clock is pinned to UTC so a reset time
// reads the same wherever the suite runs.
process.env.TZ = "UTC";
import { test } from "node:test";
import assert from "node:assert/strict";
import { limAgo, limAt, limGauge, limHeldSays, limUsedUpTill, limWhen } from "../src/limits.mjs";

// Thursday 2026-12-10 06:00:00 UTC.
const NOW = Date.UTC(2026, 11, 10, 6, 0, 0) / 1000;
// The two windows from different boxes, as the server may send them (SKEIN-1984).
const reading = {
  five_hour: { used_percentage: 42.4, resets_at: NOW + 3 * 3600 + 20 * 60, from_box: "web-main", read_at: NOW - 120 },
  seven_day: { used_percentage: 61, resets_at: NOW + 86400 + 3600, from_box: "docs-main", read_at: NOW - 3 * 3600 },
};

// What would make it fail: the reset drawn as a weekday within the day (or a time after it), the
// percentage not rounded, the bar not the share used, the hint not naming the window's own box and
// age, or the two windows read from each other's fields.
test("each gauge says the share used and when it resets, as the rail sketch draws it", () => {
  const five = limGauge(reading, "five_hour", NOW);
  assert.equal(five.key, "5 h");
  assert.equal(five.value, "42% · 09:20");
  assert.equal(five.pct, 42.4);
  assert.equal(five.none, false);
  assert.match(five.hint, /42% of the 5-hour limit used; it resets at 09:20 \(read from web-main's status line 2 min ago\)\./);
  const week = limGauge(reading, "seven_day", NOW);
  assert.equal(week.key, "Week");
  assert.equal(week.value, "61% · Fri");
  assert.match(week.hint, /resets at 07:00 on Fri \(read from docs-main's status line 3 h ago\)\./);
  assert.equal(limGauge({ ...reading, five_hour: { ...reading.five_hour, used_percentage: 130, resets_at: NOW + 60 } }, "five_hour", NOW).pct, 100,
    "a bar never runs past its end");
});

// SKEIN-2127. What would make it fail: a reading of hours ago with nothing beside its figure, the age
// said of one taken just now, or said of a figure that is not drawn.
test("a figure read long enough ago to mislead has its age, and a fresh one does not", () => {
  const at = ago => limGauge({ ...reading, five_hour: { ...reading.five_hour, read_at: NOW - ago } }, "five_hour", NOW);
  assert.equal(at(3 * 3600).age, "3 h ago");
  assert.equal(at(3 * 3600).value, "42% · 09:20", "the figure and its reset stay");
  assert.equal(at(16 * 60).age, "16 min ago");
  assert.equal(at(14 * 60).age, "");
  assert.equal(limGauge(null, "five_hour", NOW).age, "");
  assert.equal(limGauge({ five_hour: { ...reading.five_hour, resets_at: NOW - 60, read_at: NOW - 9000 } }, "five_hour", NOW).age, "");
});

// What would make it fail: a missing reading or window drawn as 0%, or a window that has reset
// since the reading still drawn at its old figure.
test("a figure nobody read says so, and a window that reset since says reset", () => {
  const none = limGauge(null, "seven_day", NOW);
  assert.equal(none.value, "not read");
  assert.equal(none.none, true);
  assert.match(none.hint, /No box has shown Claude's weekly limit for the window now running/);
  const noFive = limGauge({ ...reading, five_hour: null }, "five_hour", NOW);
  assert.equal(noFive.value, "not read");
  assert.match(noFive.hint, /No box has shown Claude's 5-hour limit for the window now running/);
  assert.equal(limGauge({ ...reading, five_hour: null }, "seven_day", NOW).value, "61% · Fri", "one window missing hides the other");
  const old = limGauge({ ...reading, five_hour: { used_percentage: 97, resets_at: NOW - 600, from_box: "web-main", read_at: NOW - 6 * 3600 } }, "five_hour", NOW);
  assert.equal(old.value, "reset");
  assert.equal(old.none, true);
  assert.doesNotMatch(old.value + old.hint, /97/);
  assert.match(old.hint, /reset at 05:50, after the last reading \(read from web-main's status line 6 h ago\)/);
});

test("times and ages read as a person would say them", () => {
  assert.equal(limWhen(NOW + 86399, NOW), "05:59");
  assert.equal(limWhen(NOW + 86400, NOW), "Fri");
  assert.deepEqual([30, 600, 7200, 3 * 86400].map(limAgo), ["just now", "10 min ago", "2 h ago", "3 days ago"]);
});

// What would make it fail: a limit with room called used up, the sooner of two resets given, or a reset
// in another day with no day.
test("when a used-up limit resets is the later of the two, with its day when that is not today's", () => {
  const spent = { ...reading.five_hour, used_percentage: 100 };
  assert.equal(limUsedUpTill(reading, NOW), "");
  assert.equal(limUsedUpTill(null, NOW), "");
  assert.equal(limUsedUpTill({ ...reading, five_hour: spent }, NOW), "09:20");
  assert.equal(limUsedUpTill({ five_hour: spent, seven_day: { ...reading.seven_day, used_percentage: 100 } }, NOW), "07:00 on Fri");
  assert.equal(limUsedUpTill({ five_hour: { ...spent, resets_at: NOW - 1 }, seven_day: null }, NOW), "", "it has reset");
  assert.equal(limAt(NOW + 86400, NOW), "06:00 on Fri");
});

// SKEIN-2191. What would make it fail: a message counted wrong or laid to another, a time made up where
// the box gives none, the owner's own said to wait for a reset they are taken before, a line past its
// reset, or one for a box that does not say.
test("what waits for a box says how many, until when and whose", () => {
  const at = secs => new Date((NOW + secs) * 1000).toISOString();
  const says = more => limHeldSays({ until: at(8 * 3600 + 20 * 60), tried: "", yours: 0, skein: 0, boxes: [], others: 0, ...more }, NOW);
  const auth = { name: "api-auth", n: 1 };
  assert.equal(says({ yours: 1, boxes: [auth] }), "2 messages wait until 14:20: yours, and one from api-auth.");
  assert.equal(says({ yours: 1 }), "1 message waits until 14:20: yours.");
  assert.equal(says({ yours: 2 }), "2 messages wait until 14:20: yours.");
  assert.equal(says({ yours: 2, skein: 1, boxes: [auth, { name: "web", n: 3 }], others: 4 }),
    "11 messages wait until 14:20: 2 of yours, one from api-auth, 3 from web, 4 from other boxes, and one from skein.");
  assert.equal(says({ others: 1 }), "1 message waits until 14:20: one from another box.");
  assert.equal(says({ yours: 1, boxes: [auth], until: at(3 * 86400), tried: at(240) }),
    "2 messages wait until 06:00 on Sun: yours, and one from api-auth. The box tries yours at 06:04, in case the limit is gone by then.");
  assert.equal(says({ boxes: [auth], until: "" }), "1 message waits until your Claude limit resets: one from api-auth.");
  assert.equal(says({ yours: 1, until: at(-1) }), "");
  assert.equal(says({ yours: 1, tried: at(-1) }), "1 message waits until 14:20: yours.", "a try that has passed is not said");
  assert.equal(says({}), "");
  assert.equal(limHeldSays(undefined, NOW), "");
});

// The rail's 5-hour and weekly gauges (SKEIN-1631). The clock is pinned to UTC so a reset time
// reads the same wherever the suite runs.
process.env.TZ = "UTC";
import { test } from "node:test";
import assert from "node:assert/strict";
import { limAgo, limGauge, limWhen } from "../src/limits.mjs";

// Thursday 2026-12-10 06:00:00 UTC.
const NOW = Date.UTC(2026, 11, 10, 6, 0, 0) / 1000;
const reading = {
  read_at: NOW - 120, from_box: "web-main",
  five_hour: { used_percentage: 42.4, resets_at: NOW + 3 * 3600 + 20 * 60 },
  seven_day: { used_percentage: 61, resets_at: NOW + 86400 + 3600 },
};

// What would make it fail: the reset drawn as a weekday within the day (or a time after it), the
// percentage not rounded, the bar not the share used, the hint not naming the box and age, or the
// two windows read from each other's fields.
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
  assert.match(week.hint, /resets at 07:00 on Fri/);
  assert.equal(limGauge({ ...reading, five_hour: { used_percentage: 130, resets_at: NOW + 60 } }, "five_hour", NOW).pct, 100,
    "a bar never runs past its end");
});

// What would make it fail: a missing reading or window drawn as 0%, or a window that has reset
// since the reading still drawn at its old figure.
test("a figure nobody read says so, and a window that reset since says reset", () => {
  const none = limGauge(null, "seven_day", NOW);
  assert.equal(none.value, "not read");
  assert.equal(none.none, true);
  assert.match(none.hint, /No box has shown Claude's weekly limit yet/);
  const noFive = limGauge({ ...reading, five_hour: null }, "five_hour", NOW);
  assert.equal(noFive.value, "not read");
  assert.match(noFive.hint, /carries no 5-hour figure \(read from web-main/);
  const old = limGauge({ ...reading, read_at: NOW - 6 * 3600, five_hour: { used_percentage: 97, resets_at: NOW - 600 } }, "five_hour", NOW);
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

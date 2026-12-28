import { test } from "node:test";
import assert from "node:assert/strict";
import {
  usd, fmtExact, fmtTok, usageAge, usageRead, USAGE_STALE_SECS,
  isoWeekStart, weekLabel,
  COST_KINDS, costLocalDay, costPeriod, costStep, costQuery, costLabel, costRunning, costTable,
} from "../src/usage.mjs";

// A fixed clock, twenty minutes after the 03:20 reading the freshness test reads, so it can talk
// about "read 20 minutes ago" without depending on when it runs.
const NOW = Date.parse("2026-09-12T03:40:00Z");

test("money is grouped and two-placed, the same way in every locale", () => {
  // Fails if the grouping is dropped: $30477.56, which is the number nobody can read at a glance.
  assert.equal(usd(30477.56), "$30,477.56");
  assert.equal(usd(1647.6), "$1,647.60");
  assert.equal(usd(0.03), "$0.03");
  assert.equal(usd(999), "$999.00");
  assert.equal(usd(1000), "$1,000.00");
  // Not zero. A missing cost and a cost of nothing are different claims.
  assert.equal(usd(undefined), "—");
  assert.equal(usd(null), "—");
});

test("exact counts and compact counts are different functions on purpose", () => {
  // Fails the moment one of them is made to call the other: an unpriced model's 12,345 tokens
  // becoming "12.3K" loses the exactness that is the entire reason the count is printed.
  assert.equal(fmtExact(12345), "12,345");
  assert.equal(fmtExact(1313), "1,313");
  assert.equal(fmtTok(44600000000), "44.6B");
  assert.equal(fmtTok(13430000000), "13.4B");
  assert.equal(fmtTok(124000000), "124.0M");
  assert.equal(fmtTok(757000), "757.0K");
  // Below a thousand the compact form has nothing to compact, so it is the exact one.
  assert.equal(fmtTok(999), "999");
});

test("staleness is said in words a sentence can end with, and never guessed", () => {
  // Fails if this is made to delegate to ago.mjs's compact glyphs: "47m ago" instead of
  // "47 minutes ago". Those are for a dense row; this ends a sentence somebody reads once.
  assert.equal(usageAge(47 * 60), "47 minutes ago");
  assert.equal(usageAge(20 * 60), "20 minutes ago");
  assert.equal(usageAge(10), "just now");
  assert.equal(usageAge(3 * 3600), "3 hours ago");
  assert.equal(usageAge(2 * 86400), "2 days ago");
  // `null`, not "just now". Fails if an unknown age is defaulted to the present — which is the
  // panel claiming a reading is current when it has no idea how old it is.
  assert.equal(usageAge(undefined), null);
  assert.equal(usageAge(null), null);
});

test("the panel reads both freshness fields, because they can disagree", () => {
  // The ordinary case: recent, and the reader is happy with it.
  const ok = usageRead("2026-09-12T03:20:00Z", true, NOW);
  assert.equal(ok.text, "read 20 minutes ago");
  assert.equal(ok.stale, false);

  // Old by the clock, whatever the flag says. Fails if `stale` stops consulting the age — which is
  // the panel calling a nine-hour-old reading current.
  const old = usageRead("2026-09-11T18:00:00Z", true, NOW);
  assert.equal(old.stale, true);
  assert.match(old.text, /over an hour old/);

  // Recent by the clock and known bad by the reader. Fails if `stale` stops consulting `fresh` —
  // which is the panel calling a failed reading current because it happens to be two minutes old.
  const bad = usageRead("2026-09-12T03:38:00Z", false, NOW);
  assert.equal(bad.stale, true);
  assert.match(bad.text, /out of date/);

  // An unparseable timestamp says so rather than picking a side.
  const unknown = usageRead(undefined, true, NOW);
  assert.equal(unknown.stale, true);
  assert.equal(unknown.secs, null);
  assert.match(unknown.text, /does not know when/);

  // The hour is one number in one place, and it is the hour the owner asked for.
  assert.equal(USAGE_STALE_SECS, 3600);
});


test("an ISO week starts on Monday, so a Sunday closes the week before it", () => {
  // Fails if the week is keyed on getUTCDay() without the Monday shift — a Sunday-start week files
  // 30 Aug with 31 Aug and 6 Sep with 7 Sep, which moves money across every boundary.
  assert.equal(isoWeekStart("2026-08-30"), "2026-08-24");
  assert.equal(isoWeekStart("2026-08-31"), "2026-08-31");
  assert.equal(isoWeekStart("2026-09-06"), "2026-08-31");
  // Across New Year: Thursday 1 Jan 2026 is in the week that began on Monday 29 Dec 2025.
  assert.equal(isoWeekStart("2026-01-01"), "2025-12-29");
  // Fails if an unparseable day is filed somewhere rather than nowhere.
  assert.equal(isoWeekStart("not a day"), null);
});

test("a week is labelled by its date range, with a year only where one is needed", () => {
  // Fails if the end is computed as start + 7 (an eight-day week) or the month is dropped.
  assert.equal(weekLabel("2026-09-21", 2026), "21–27 Sep");
  assert.equal(weekLabel("2026-08-31", 2026), "31 Aug–6 Sep");
  // Fails if the year is never printed: two Septembers a year apart would read the same.
  assert.equal(weekLabel("2025-09-22", 2026), "22–28 Sep 2025");
  assert.equal(weekLabel("2025-12-29", 2026), "29 Dec 2025–4 Jan 2026");
});

// ── the cost page: one chosen period (SKEIN-1623) ───────────────────────────────────────────────
//
// The owner's today is Thursday 10 Dec 2026, so the week of 7–13 Dec is four days in.
const TODAY = "2026-12-10";
const WEEK_P = { kind: "week", from: "2026-12-07", to: "2026-12-13" };

test("a period is a UTC day, a Monday-to-Sunday week, a calendar month or all time", () => {
  // Fails if a week starts on Sunday, or a month's end is a fixed 30 or 31.
  assert.deepEqual(costPeriod("week", "2026-12-13"), WEEK_P);
  assert.deepEqual(costPeriod("week", "2026-12-14"), { kind: "week", from: "2026-12-14", to: "2026-12-20" });
  assert.deepEqual(costPeriod("month", "2028-02-10"), { kind: "month", from: "2028-02-01", to: "2028-02-29" });
  assert.deepEqual(costPeriod("day", "2026-12-10"), { kind: "day", from: "2026-12-10", to: "2026-12-10" });
  assert.deepEqual(costPeriod("all", null), { kind: "all", from: null, to: null });
  assert.equal(costPeriod("week", "not a day"), null);
  assert.deepEqual(COST_KINDS.map(k => k.label), ["Day", "Week", "Month", "All time"]);
});

test("earlier and later step by the period's own length, across a year", () => {
  assert.deepEqual(costStep(costPeriod("month", "2026-01-15"), -1), { kind: "month", from: "2025-12-01", to: "2025-12-31" });
  assert.deepEqual(costStep(WEEK_P, 1), { kind: "week", from: "2026-12-14", to: "2026-12-20" });
  assert.deepEqual(costStep(costPeriod("day", "2026-03-01"), -1), { kind: "day", from: "2026-02-28", to: "2026-02-28" });
});

test("the page asks the server for exactly the chosen period, and all time is the plain route", () => {
  // Fails if a period is sent as anything but its own two UTC days, which the server would answer
  // as a different period (or refuse).
  assert.equal(costQuery(WEEK_P), "?from=2026-12-07&to=2026-12-13");
  assert.equal(costQuery(costPeriod("all")), "");
});

test("today is the owner's own date, not Greenwich's", () => {
  // 02:00 UTC on 11 Dec is still the evening of 10 Dec eight hours west (offset +480).
  const t = Date.parse("2026-12-11T02:00:00Z");
  assert.equal(costLocalDay(t, 480), "2026-12-10");
  assert.equal(costLocalDay(t, -60), "2026-12-11");
});

test("a period is labelled in words, with a year only where it is not this one", () => {
  assert.equal(costLabel(WEEK_P, 2026), "7–13 Dec");
  assert.equal(costLabel(costPeriod("day", "2026-12-09"), 2026), "Wed 9 Dec");
  assert.equal(costLabel(costPeriod("day", "2025-12-09"), 2026), "Tue 9 Dec 2025");
  assert.equal(costLabel(costPeriod("month", "2026-12-09"), 2026), "December 2026");
  assert.equal(costLabel(costPeriod("all")), "All time");
});

test("a period holding today is running, with the days begun", () => {
  assert.deepEqual(costRunning(WEEK_P, TODAY), { state: "running", daysIn: 4, days: 7 });
  assert.deepEqual(costRunning(costStep(WEEK_P, -1), TODAY), { state: "past", daysIn: 7, days: 7 });
  assert.equal(costRunning(costStep(WEEK_P, 1), TODAY).state, "future");
});

test("the table is each repo and its boxes, dearest first, summed from the period's cells", () => {
  const cell = (box, repo, cost, tokens) => ({ day: TODAY, box, repo, model: "opus-5", cost, tokens });
  const all = { input: 1, output: 2, cache_read: 30, cache_write: 400, cache_write_5m: 300, cache_write_1h: 100 };
  const rows = costTable({ cells: [
    cell("b-box", "beta", 20, all), cell("a-two", "alpha", 5, {}), cell("a-one", "alpha", 10, all),
    cell("a-one", "alpha", 10.5, all), cell("lone", null, 30, {}),
  ] });
  // Fails if the cells' order is trusted over the cost, if a box is listed once a cell, or if a cache
  // write is counted again by its time to live.
  assert.deepEqual(rows, [
    { repo: "no repo", cost: 30, tokens: 0, boxes: [{ box: "lone", cost: 30, tokens: 0 }] },
    { repo: "alpha", cost: 25.5, tokens: 866, boxes: [{ box: "a-one", cost: 20.5, tokens: 866 }, { box: "a-two", cost: 5, tokens: 0 }] },
    { repo: "beta", cost: 20, tokens: 433, boxes: [{ box: "b-box", cost: 20, tokens: 433 }] },
  ]);
  assert.deepEqual(costTable({}), []);
});

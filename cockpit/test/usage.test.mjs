import { test } from "node:test";
import assert from "node:assert/strict";
import {
  usd, fmtExact, fmtTok, usagePct, usageAge, usageRead, USAGE_STALE_SECS,
  isoWeekStart, weekLabel,
  COST_KINDS, costLocalDay, costPeriod, costStep, costQuery, costLabel, costRunning, costBars,
  costCompare, costBoxes, costRepos, costModels, costTokenMix, costDays,
  usageSessions, usageBoxSessions,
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

test("a share too small for two decimals is printed, not rounded to nothing", () => {
  // THE ASSERTION THIS FUNCTION EXISTS FOR. Fresh input is 0.0017% of this fleet's tokens. With a
  // fixed `toFixed(2)` that prints "0.00%", which reads as "none" — and "none" is a different and
  // much less interesting claim than "seventeen ten-thousandths of a percent". Replace the
  // precision branch with toFixed(2) and this line fails.
  assert.equal(usagePct(757000, 44600000000), "0.0017%");
  assert.equal(usagePct(43800000000, 44600000000), "98.21%");
  assert.equal(usagePct(124000000, 44600000000), "0.28%");
  // No total is not a zero share.
  assert.equal(usagePct(5, 0), "—");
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
// Two answers, as `/api/usage` gives them after SKEIN-1622 and SKEIN-1630: `ALL` with no period and
// `WEEK` for 7–13 Dec 2026. The owner's today is Thursday 10 Dec, so the week is four days in.
const TODAY = "2026-12-10";
const cell = (day, box, repo, model, cost) => ({ day, box, site: null, repo, model, cost, tokens: {}, turns: 1, calls: 0 });
const ALL = {
  read_at: "2026-12-10T09:00:00Z", fresh: true, prices_as_of: "2026-11-30",
  totals: { cost: 300, tokens: 1000 },
  daily: [
    { day: "2026-11-30", cost: 50, by_box: { "a-box": 50 } },      // Monday of last week
    { day: "2026-12-01", cost: 30, by_box: { "a-box": 30 } },
    { day: "2026-12-03", cost: 20, by_box: { "b-box": 20 } },      // last week's Thursday
    { day: "2026-12-05", cost: 100, by_box: { "a-box": 100 } },    // after it
    { day: "2026-12-07", cost: 60, by_box: { "a-box": 40, "b-box": 20 } },
    { day: "2026-12-09", cost: 40, by_box: { "a-box": 10, "b-box": 30 } },
  ],
  boxes: [{ box: "a-box", cost: 230 }, { box: "b-box", cost: 70 }, { box: "old-box", cost: 0 }],
};
const WEEK = {
  read_at: ALL.read_at, fresh: true, from: "2026-12-07", to: "2026-12-13",
  totals: { cost: 100, tokens: 1000, cache_read: 900, cache_write: 60, output: 30, input: 10 },
  daily: ALL.daily.filter(d => d.day >= "2026-12-07"),
  boxes: [
    { box: "b-box", cost: 50, tokens: 500, days: 2, models: { "opus-5": 45, "haiku-5": 5 } },
    { box: "a-box", cost: 50.5, tokens: 400, days: 2, models: { "opus-5": 50.5 } },
  ],
  cells: [
    cell("2026-12-07", "a-box", "alpha", "opus-5", 40), cell("2026-12-09", "a-box", "alpha", "opus-5", 10.5),
    cell("2026-12-07", "b-box", "beta", "opus-5", 20), cell("2026-12-09", "b-box", null, "haiku-5", 30),
  ],
  models: [{ model: "haiku-5", cost: 35, tokens: 300, priced: true }, { model: "opus-5", cost: 65, tokens: 700, priced: true },
    { model: "future-6", cost: 0, tokens: 5, priced: false }],
};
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

test("the chart is the chosen kind's periods ending at today's, and lights the chosen one", () => {
  const bars = costBars(ALL, costStep(WEEK_P, -1), TODAY);
  assert.equal(bars.length, 12);
  assert.equal(bars[11].from, "2026-12-07");
  assert.equal(bars[11].cost, 100);
  assert.equal(bars[11].running, true);
  // Fails if the bar's cost is not the sum of its own seven days, or the wrong bar is lit.
  assert.equal(bars[10].from, "2026-11-30");
  assert.equal(bars[10].cost, 200);
  assert.deepEqual(bars.filter(b => b.on).map(b => b.from), ["2026-11-30"]);
  // A period further back than the chart reaches moves the chart to it.
  const far = costBars(ALL, costPeriod("week", "2025-06-04"), TODAY);
  assert.equal(far[11].from, "2025-06-02");
  assert.ok(far[11].on);
  // All time is every month from the first with spend, and lights none.
  const months = costBars(ALL, costPeriod("all"), TODAY);
  assert.deepEqual(months.map(b => [b.label, b.cost]), [["Nov", 50], ["Dec", 250]]);
  assert.equal(months.filter(b => b.on).length, 0);
});

test("a running week is set against the same days of the week before, and its whole", () => {
  // This week Mon–Thu: 60 + 40 = 100. Last week Mon–Thu: 50 + 30 + 20 = 100, in full 200.
  // Fails if the comparison takes last week whole (it would say −50%).
  const c = costCompare(ALL, WEEK_P, TODAY);
  assert.equal(c.title, "Against last week");
  assert.equal(c.value, "0%");
  assert.equal(c.note, "Last week was $100.00 by its Thursday, $200.00 in full.");
  // A past week against its whole predecessor.
  const past = costCompare(ALL, costStep(WEEK_P, -1), TODAY);
  assert.equal(past.value, "—");
  assert.equal(past.note, "Last week spent nothing.");
  const day = costCompare(ALL, costPeriod("day", "2026-12-01"), TODAY);
  assert.deepEqual([day.title, day.value, day.note], ["Against the day before", "−40%", "The day before was $50.00."]);
  assert.equal(costCompare(ALL, costPeriod("all"), TODAY), null);
});

test("boxes are the period's, with their repo from its cells, active days of the days so far, and their models", () => {
  const { rows, idle } = costBoxes(WEEK, ALL, WEEK_P, TODAY);
  // Fails if the payload's order is trusted over the cost.
  assert.deepEqual(rows.map(r => r.name), ["a-box", "b-box"]);
  assert.equal(rows[0].repo, "alpha");
  assert.equal(rows[1].repo, "beta");
  assert.equal(rows[0].active, "2 of 4 days");
  assert.equal(rows[1].mix, "opus-5 $45.00 · haiku-5 $5.00");
  // A box the fleet knows that spent nothing in the period is named, not dropped silently.
  assert.deepEqual(idle, ["old-box"]);
  assert.deepEqual(costBoxes(WEEK, ALL, costPeriod("all"), TODAY).idle, []);
});

test("repos are summed from the box cells", () => {
  const r = costRepos(WEEK);
  // alpha 40 + 10.5, beta 20, a box no repo claims 30.
  assert.deepEqual(r.map(x => [x.repo, x.cost]), [["alpha", 50.5], ["no repo", 30], ["beta", 20]]);
  assert.equal(r[0].share, "50.50%");
});

test("models are the period's, most expensive first, an unpriced one said as unpriced", () => {
  const m = costModels(WEEK);
  assert.deepEqual(m.map(x => x.model), ["opus-5", "haiku-5", "future-6"]);
  assert.equal(m[2].priced, false);
});

test("the token mix is four shares of the period's tokens", () => {
  const mix = costTokenMix(WEEK);
  assert.deepEqual(mix.map(x => [x.key, x.share]), [["cache_read", "90.00%"], ["cache_write", "6.00%"], ["output", "3.00%"], ["input", "1.00%"]]);
});

test("the days of a running week are listed up to today, a day with no spend at zero", () => {
  const d = costDays(WEEK, WEEK_P, TODAY);
  // Fails if a day with no spend is left out (8 Dec), or a day not yet begun is listed.
  assert.deepEqual(d.rows.map(r => [r.label, r.cost]), [["Mon 7 Dec", 60], ["Tue 8 Dec", 0], ["Wed 9 Dec", 40], ["Thu 10 Dec", 0]]);
  assert.equal(d.rows[0].mix, "a-box $40.00 · b-box $20.00");
  assert.equal(d.ahead, 3);
  assert.deepEqual(costDays(WEEK, costPeriod("day", TODAY), TODAY).rows, []);
});

// ── the session distribution (SKEIN-838) ─────────────────────────────────────────────────────────

// The shape src/usage.rs's `SessionStats` serialises to, with the skew SKEIN-835 measured: a median
// of cents against a mean of dollars, one session carrying nearly all of it.
const SESSIONS = { count: 7, median: 0.03, mean: 61.55, p90: 4.2, top_share: 0.992 };

test("the session distribution is drawn in words: count, median, p90, mean and the top session's share", () => {
  // Fails if any of the five figures is dropped, or the share is printed as a fraction.
  assert.equal(usageSessions(SESSIONS, "this week"),
    "7 sessions. Half cost $0.03 or less and 9 in 10 cost $4.20 or less; the mean is $61.55. "
    + "The costliest session is 99.20% of the spend.");
  assert.equal(usageBoxSessions({ count: 3, median: 1.5, mean: 2, p90: 4, top_share: 0.5 }),
    "3 sessions, median $1.50, the costliest 50.00% of it");
});

test("an absent or empty session distribution says so rather than drawing nothing", () => {
  // Fails if a reading without the field, or a period with no session, renders an empty line or a
  // zero — "no figures" and "no sessions" are different facts, and both are said.
  assert.match(usageSessions(undefined, "this week"), /no per-session figures/);
  assert.match(usageSessions(null), /no per-session figures/);
  assert.equal(usageSessions({ count: 0, median: null, mean: null, p90: null, top_share: null }, "this week"),
    "No session spent anything this week.");
  assert.match(usageSessions({ count: 2, median: 0, mean: 0, p90: 0, top_share: null }),
    /2 sessions, but none of them has a cost at list prices/);
  assert.equal(usageSessions({ count: 1, median: 5, mean: 5, p90: 5, top_share: 1 }), "One session, $5.00: all of the spend.");
  assert.equal(usageBoxSessions(undefined), "no session figures");
  assert.equal(usageBoxSessions({ count: 0 }), "no sessions");
});

test("each box on the cost page carries its own session distribution", () => {
  const cur = { totals: { cost: 10 }, boxes: [{ box: "a-box", cost: 10, tokens: 1, days: 1,
    sessions: { count: 4, median: 0.5, mean: 2.5, p90: 8, top_share: 0.8 } }] };
  assert.equal(costBoxes(cur, cur, costPeriod("all"), "2026-09-12").rows[0].sessions,
    "4 sessions, median $0.50, the costliest 80.00% of it");
});

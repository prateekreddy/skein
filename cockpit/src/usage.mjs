// What the fleet costs, worked out for the cost page (src/web/next/cost.js draws it) — SKEIN-835's
// surface half.
//
// **Every judgement is a function of the reading.** Which period a figure covers, whether a reading
// is called stale, what an empty list says: each is here, where it can be called and tested, and the
// page fetches, calls these, and draws (docs/decisions/five-nouns-replace-the-primitives.md).
//
// `esc` is an argument because these modules are concatenated into one script and may not import
// (cockpit/build.mjs refuses one that does). The page's own `esc` (src/web/next/state.js) is the
// one it is called with, so there is one escaper in the product and no second copy to drift.
//
// **The numbers this was built against**, so the shapes below are not designed on lorem: a fleet
// reading on 2026-09-12 across 16 boxes and 1,313 transcripts came to $30,477.56 over 44.6B tokens,
// of which 98% were cache reads.

// An hour, which is the ceiling the owner set on re-reading: never on page load, on demand, and
// otherwise at most hourly. A reading older than this is still shown — it is the only reading
// there is — but it is shown as old rather than as current.
export const USAGE_STALE_SECS = 3600;

// Money. Hand-grouped rather than `toLocaleString`, because the default locale of whoever opens the
// cockpit is not a thing this panel should render differently: `30.477,56` and `30,477.56` are the
// same reading and only one of them can be asserted in a test.
export function usd(n) {
  if (n === null || n === undefined || Number.isNaN(Number(n))) return "—";
  const v = Number(n);
  const sign = v < 0 ? "-" : "";
  const [whole, cents] = Math.abs(v).toFixed(2).split(".");
  return `${sign}$${whole.replace(/\B(?=(\d{3})+(?!\d))/g, ",")}.${cents}`;
}

// Exact counts, grouped. Used where the count IS the point — an unpriced model's tokens, the
// number of transcripts read — and a reader who cannot tell 12,345 from 12.3K has lost the fact.
export function fmtExact(n) {
  if (n === null || n === undefined || Number.isNaN(Number(n))) return "—";
  return Math.round(Number(n)).toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

// Compact counts, for the ones nobody reads digit by digit. Two formatters on purpose, the same
// argument sizes.mjs makes: one that takes "a number" is one that eventually gets handed the wrong
// one, and 44,600,000,000 in a table cell is a number nobody reads at all.
export function fmtTok(n) {
  if (n === null || n === undefined || Number.isNaN(Number(n))) return "—";
  const v = Number(n);
  if (Math.abs(v) >= 1e9) return `${(v / 1e9).toFixed(1)}B`;
  if (Math.abs(v) >= 1e6) return `${(v / 1e6).toFixed(1)}M`;
  if (Math.abs(v) >= 1e3) return `${(v / 1e3).toFixed(1)}K`;
  return fmtExact(v);
}

// How long ago, in words rather than in the board's glyphs.
//
// Deliberately NOT `ago()` from ago.mjs, and the difference is the point rather than an oversight.
// That one labels a row in a dense list and must be four characters wide — `47m ago`. This one ends
// a sentence a person reads once, where "read 47m ago" reads like a machine and "read 47 minutes
// ago" reads like an answer. They format different things for different places; neither is derived
// from the other, so there is no number here that can disagree with one there.
//
// `null` for "we do not know", which is a different statement from "just now" and must never render
// as one — a panel that says a reading is current when it has no idea is the failure this whole
// staleness line exists to prevent.
export function usageAge(secs) {
  if (secs === null || secs === undefined || Number.isNaN(Number(secs))) return null;
  const s = Math.max(0, Math.floor(Number(secs)));
  if (s < 45) return "just now";
  if (s < 90) return "a minute ago";
  if (s < 3600) return `${Math.round(s / 60)} minutes ago`;
  if (s < 5400) return "an hour ago";
  if (s < 86400) return `${Math.round(s / 3600)} hours ago`;
  if (s < 172800) return "a day ago";
  return `${Math.round(s / 86400)} days ago`;
}

// What the panel says about its own freshness, from the two fields that carry it.
//
// **Both, not either.** `read_at` is when the reading was taken and `fresh` is the reader's own
// verdict on it, and they can disagree — a reader that failed halfway can produce a reading that is
// two minutes old and known bad. Taking only the clock would call that current; taking only the
// flag would leave a person with no idea how old "not fresh" is. So the age is always said, and the
// flag adds the sentence the age cannot carry.
export function usageRead(readAt, fresh, nowMs) {
  const t = Date.parse(readAt || "");
  if (Number.isNaN(t)) {
    return { secs: null, stale: true, text: "skein does not know when this reading was taken" };
  }
  const secs = Math.max(0, Math.floor((Number(nowMs) - t) / 1000));
  const old = secs >= USAGE_STALE_SECS;
  const base = `read ${usageAge(secs)}`;
  if (fresh === false) return { secs, stale: true, text: `${base} — and skein has marked it out of date` };
  return { secs, stale: old, text: old ? `${base} — over an hour old` : base };
}

// ── weeks (SKEIN-1237) ─────────────────────────────────────────────────────────────────────────
//
// The days are UTC dates (`utc_day` in src/usage.rs), so every week here is a UTC week too — Monday
// 00:00 UTC to Sunday 24:00 UTC — and the pane says so, because a person west of Greenwich sees
// their Sunday evening counted into Monday.

const MON = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DOW = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const DAY_MS = 86400000;
const dayMs = day => Date.parse(`${String(day).slice(0, 10)}T00:00:00Z`);
const dayOf = ms => new Date(ms).toISOString().slice(0, 10);

// The Monday that starts `day`'s ISO week, as `YYYY-MM-DD`. `null` for a day that does not parse,
// rather than a guess — a row filed under the wrong week is a wrong figure that looks right.
export function isoWeekStart(day) {
  const ms = dayMs(day);
  if (Number.isNaN(ms)) return null;
  const sinceMonday = (new Date(ms).getUTCDay() + 6) % 7;
  return dayOf(ms - sinceMonday * DAY_MS);
}

// "22–28 Sep", "29 Sep–5 Oct", and the year only where it is needed to tell two weeks apart: on a
// week that straddles New Year, or one in a year other than `year` (the reading's own).
export function weekLabel(start, year) {
  const a = new Date(dayMs(start));
  const b = new Date(dayMs(start) + 6 * DAY_MS);
  const [ay, by] = [a.getUTCFullYear(), b.getUTCFullYear()];
  const d = x => `${x.getUTCDate()} ${MON[x.getUTCMonth()]}`;
  if (ay !== by) return `${d(a)} ${ay}–${d(b)} ${by}`;
  const tail = year !== undefined && year !== null && Number(year) !== ay ? ` ${ay}` : "";
  if (a.getUTCMonth() === b.getUTCMonth()) return `${a.getUTCDate()}–${d(b)}${tail}`;
  return `${d(a)}–${d(b)}${tail}`;
}

// ── the cost page: one chosen period drives every figure (SKEIN-1623) ───────────────────────────
//
// The cost page's logic (src/web/next/cost.js draws it): a period is a day, a calendar week, a
// month or all time; the page asks `/api/usage?from=&to=` for it and every figure on the page is
// that answer's.
//
// **Which period is "now" is the owner's calendar; what a day holds is UTC.** The reader dates
// every turn by its UTC day (`utc_day` in src/usage.rs), so `from` and `to` are UTC days and the
// page says so. The day the picker opens on, and the latest one it can step to, is the owner's own
// local date (`costLocalDay`), because "this week" is the week on their wall, not Greenwich's.

const MONTH_NAMES = ["January", "February", "March", "April", "May", "June", "July", "August",
  "September", "October", "November", "December"];

/** The kinds of period the picker offers, in its order, with their words. */
export const COST_KINDS = [
  { kind: "day", label: "Day", one: "day" },
  { kind: "week", label: "Week", one: "week" },
  { kind: "month", label: "Month", one: "month" },
  { kind: "all", label: "All time", one: "" },
];

/** The owner's own date, `YYYY-MM-DD`, from the clock and their timezone offset in minutes
 *  (`Date#getTimezoneOffset`, positive west of Greenwich). */
export function costLocalDay(nowMs, offsetMin) {
  const ms = Number(nowMs) - (Number(offsetMin) || 0) * 60000;
  return Number.isFinite(ms) ? dayOf(ms) : null;
}

/** The period of `kind` that holds `day`: `{ kind, from, to }`, both ends inclusive UTC days, both
 *  `null` for all time. `null` for a day that does not parse or a kind that is not one. */
export function costPeriod(kind, day) {
  if (kind === "all") return { kind, from: null, to: null };
  const ms = dayMs(day);
  if (Number.isNaN(ms)) return null;
  const d = dayOf(ms);
  if (kind === "day") return { kind, from: d, to: d };
  if (kind === "week") {
    const from = isoWeekStart(d);
    return { kind, from, to: dayOf(dayMs(from) + 6 * DAY_MS) };
  }
  if (kind === "month") {
    const x = new Date(ms);
    const last = new Date(Date.UTC(x.getUTCFullYear(), x.getUTCMonth() + 1, 0));
    return { kind, from: `${d.slice(0, 7)}-01`, to: dayOf(last.getTime()) };
  }
  return null;
}

/** The period of the same kind just before (`dir < 0`) or just after `p`. All time has none. */
export function costStep(p, dir) {
  if (!p || p.kind === "all") return p;
  return costPeriod(p.kind, dir < 0 ? dayOf(dayMs(p.from) - DAY_MS) : dayOf(dayMs(p.to) + DAY_MS));
}

/** The query string that asks `/api/usage` for `p`: empty for all time, so it is the plain route. */
export function costQuery(p) {
  if (!p || p.kind === "all") return "";
  return `?from=${p.from}&to=${p.to}`;
}

/** `p` in words: "Wed 9 Dec", "7–13 Dec", "December 2026", "All time". The year is added to a day
 *  or a week only when it is not `year` (the owner's own). */
export function costLabel(p, year) {
  if (!p) return "";
  if (p.kind === "all") return "All time";
  const a = new Date(dayMs(p.from));
  const y = a.getUTCFullYear();
  const tail = year !== undefined && year !== null && Number(year) !== y ? ` ${y}` : "";
  if (p.kind === "day") return `${DOW[a.getUTCDay()]} ${a.getUTCDate()} ${MON[a.getUTCMonth()]}${tail}`;
  if (p.kind === "week") return weekLabel(p.from, year);
  return `${MONTH_NAMES[a.getUTCMonth()]} ${y}`;
}

/** Where `p` stands against `today`: `past`, `running` (it holds today) or `future`, and for a
 *  running one how many of its days have begun. All time is always running. */
export function costRunning(p, today) {
  if (!p || p.kind === "all") return { state: "running", daysIn: null, days: null };
  const days = Math.round((dayMs(p.to) - dayMs(p.from)) / DAY_MS) + 1;
  if (!today || today > p.to) return { state: "past", daysIn: days, days };
  if (today < p.from) return { state: "future", daysIn: 0, days };
  return { state: "running", daysIn: Math.round((dayMs(today) - dayMs(p.from)) / DAY_MS) + 1, days };
}

/** The period's cost by repo and box, from its cells: `[{ repo, cost, tokens, boxes: [{ box, cost,
 *  tokens }] }]`, the most expensive repo first and the most expensive box first in each. A box no
 *  repo claims is under "no repo". */
export function costTable(cur) {
  const repos = new Map();
  for (const c of cur && Array.isArray(cur.cells) ? cur.cells : []) {
    if (!c || !c.box) continue;
    const t = c.tokens || {};
    const cost = Number(c.cost) || 0;
    const tokens = [t.input, t.output, t.cache_read, t.cache_write].reduce((s, n) => s + (Number(n) || 0), 0);
    const repo = c.repo || "no repo";
    if (!repos.has(repo)) repos.set(repo, { repo, cost: 0, tokens: 0, boxes: new Map() });
    const r = repos.get(repo);
    if (!r.boxes.has(c.box)) r.boxes.set(c.box, { box: c.box, cost: 0, tokens: 0 });
    for (const row of [r, r.boxes.get(c.box)]) { row.cost += cost; row.tokens += tokens; }
  }
  const dearest = name => (a, b) => b.cost - a.cost || a[name].localeCompare(b[name]);
  return [...repos.values()].sort(dearest("repo"))
    .map(r => ({ ...r, boxes: [...r.boxes.values()].sort(dearest("box")) }));
}

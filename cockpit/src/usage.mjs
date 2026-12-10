// What the fleet costs, rendered — SKEIN-835's surface half.
//
// **The whole panel is a pure function of the payload.** `usageHtml` takes the reading, the clock
// and an escaper, and returns markup; the page's job is to fetch, to call this, and to bind one
// button. That is §13's law rather than a preference: the rendering is where every judgement in
// this panel lives — which caveat shows, whether a reading is called stale, what an empty list
// says — and none of it can be tested if it is spelled out inside an `innerHTML` in a 11,700-line
// page.
//
// `esc` is an argument because these modules are concatenated into one script and may not import
// (cockpit/build.mjs refuses one that does). The page's own `esc` (src/web/index.html:1889) is the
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

// A share, at the precision the share deserves. Fresh input in this fleet is 0.0017% of all tokens,
// and a fixed two decimals prints that as `0.00%` — which reads as "none" when the true statement
// is "seventeen ten-thousandths of a percent", a different and much more interesting fact.
export function usagePct(part, whole) {
  const w = Number(whole);
  if (!w || Number.isNaN(w) || part === null || part === undefined) return "—";
  const p = (Number(part) / w) * 100;
  if (!Number.isFinite(p)) return "—";
  return `${p >= 0.1 ? p.toFixed(2) : Number(p.toPrecision(2))}%`;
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

// ── skein's own reading (SKEIN-1074, SKEIN-1076) ───────────────────────────────────────────────────

// What each of skein's own call sites is called on the page, keyed by the code the payload carries
// (`crate::ai::Site::code`). The words are the owner's, approved under SKEIN-1075, and they are
// the only place these codes become text.
export const OWN_SITES = {
  S3: "reviewing a pull request",
  S1: "summarising a pull request",
  S2: "reading a pull request in detail",
  S4: "checking the review read every changed file",
  S5: "answering a check the repository asks for",
  S6: "answering your question about a pull request",
  S7: "drafting a review comment",
  S8: "writing a module note",
  S9: "summarising what a box just did",
  S10: "deciding whether a box's question can be continued",
  S11: "checking the model answers (doctor)",
};

const plural = (n, one, many) => `${fmtExact(n)} ${Number(n) === 1 ? one : many}`;

// The section, above "By box" where it cannot collide with a box that happens to be called skein.
//
// **The per-thing figures cover the same span as the headline total** (the owner's decision on
// SKEIN-1075): everything this reading counted.
export function ownHtml(own, esc) {
  const e = esc || (s => String(s));
  const o = own || {};
  const lines = [];
  const r = o.readings || {};
  if (Number(r.finished) > 0) {
    lines.push(`${usd(r.per_finished)} per completed pull-request reading · ${fmtTok(r.tokens_per_finished)} tokens`
      + `   (${plural(r.finished, "reading", "readings")}${
        Number(r.unfinished) > 0 ? `; ${fmtExact(r.unfinished)} that did not finish are counted in` : ""})`);
  } else if (Number(r.unfinished) > 0) {
    lines.push(`no reading finished in this span, so there is nothing to divide by — ${usd(r.cost)} went on ${fmtExact(r.unfinished)} that did not`);
  }
  // The dollars per completed tracker item return here, fleet-wide only, once SKEIN-1139 gives skein
  // a record of when a box held and finished an item. Until then the owner's decision (2026-09-24)
  // is that no tracker line of any kind is drawn — not a reason, not a placeholder.
  if (o.unlabelled_in_boxes) {
    lines.push("calls made before skein labelled its own are counted under the box they ran in");
  }
  const figures = lines.map(l => `<div class="note ug-per">${e(l)}</div>`).join("");

  const sites = (Array.isArray(o.sites) ? o.sites : []).slice().sort((a, b) => b.cost - a.cost);
  if (!Number(o.calls) && !sites.length) {
    return `<div class="note ug-empty">skein made no model calls of its own in this reading</div>` + figures;
  }
  const top = Math.max(...sites.map(x => x.cost), 0);
  const fig = x => `<b>${usd(x.cost)}</b> · ${fmtTok(x.tokens)} tokens · ${plural(x.calls, "call", "calls")}`;
  const row = `<div class="ug-row ug-own">
      <span class="ug-nm">skein's own reading</span>${bar(o.cost, o.cost)}
      <span class="ug-fig">${fig(o)}</span>
    </div>`;
  const breakdown = sites.map(x => `<div class="ug-row ug-site">
      <span class="ug-nm">${e(OWN_SITES[x.site] || x.site)}</span>${bar(x.cost, top)}
      <span class="ug-fig">${fig(x)}</span>
    </div>`).join("");
  return row + breakdown + figures;
}

// ── weeks, and which period is still running (SKEIN-1237) ────────────────────────────────────────
//
// **Weeks are derived here, from `daily`, and not served.** Each day in the payload already carries
// its cost and its boxes, so a week is a sum of seven of them and the payload needs no new field.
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

// The daily series folded into ISO weeks, oldest first: each week's Monday, its cost, and its
// spend per box summed across the days it has. A day that does not parse is left out of every week
// rather than filed under one.
export function usageWeeks(daily) {
  const weeks = new Map();
  for (const d of Array.isArray(daily) ? daily : []) {
    const start = isoWeekStart(d && d.day);
    if (!start) continue;
    const w = weeks.get(start) || { start, cost: 0, days: 0, by_box: {} };
    w.cost += Number(d.cost) || 0;
    w.days += 1;
    for (const [box, c] of Object.entries(d.by_box || {})) w.by_box[box] = (w.by_box[box] || 0) + (Number(c) || 0);
    weeks.set(start, w);
  }
  return [...weeks.values()].sort((a, b) => a.start.localeCompare(b.start));
}

// The day the reading was taken, which is what decides that a week or a month is still running:
// the reading can hold nothing after it, so the period it was taken in is only "so far". The
// reading's own `read_at` rather than the clock, because a reading taken last Sunday is a whole
// week however late it is looked at; the clock stands in only when `read_at` does not parse.
export function readingDay(readAt, nowMs) {
  const t = Date.parse(readAt || "");
  const ms = Number.isNaN(t) ? Number(nowMs) : t;
  return Number.isFinite(ms) ? dayOf(ms) : null;
}

// How many days the By day table lists, newest last, under the strip that shows all of them.
export const UG_DAY_ROWS = 14;

// The top three boxes of a `by_box` map, in words: `deep-box $871.25 · other-box $12.00`.
const topBoxes = (byBox, e) => Object.entries(byBox || {}).sort((x, y) => y[1] - x[1]).slice(0, 3)
  .map(([b, c]) => `${e(b)} ${usd(c)}`).join(" · ");

const SO_FAR = ` <span class="ug-part">· so far</span>`;

// ── the panel ─────────────────────────────────────────────────────────────────────────────────────

const bar = (v, max) =>
  `<span class="ug-bar"><i style="width:${max > 0 ? Math.max(1, Math.round((Math.min(1, v / max)) * 100)) : 0}%"></i></span>`;

const section = (title, rows, empty) =>
  `<div class="ug-h">${title}</div>` + (rows || `<div class="note ug-empty">${empty}</div>`);

/** The whole panel, as markup.
 *
 * `u` is the reading (`null` before there has ever been one). `nowMs` is the clock, passed in so
 * the staleness line is a function of its arguments and can be asserted at a chosen instant.
 * `note` is an optional line the page puts under the head — it is how a failed request is said,
 * and it is a parameter rather than a field on `u` because the payload's shape belongs to the
 * reader lane and this panel does not get to add to it.
 */
export function usageHtml(u, nowMs, esc, note) {
  const e = esc || (s => String(s));
  const refresh = `<button type="button" class="kbtn ug-refresh" id="ug-refresh">Refresh</button>`;
  const hint = note ? `<div class="ug-note">${e(note)}</div>` : "";

  if (!u || !u.totals) {
    // Never a zero. A fleet that has not been read and a fleet that cost nothing look identical the
    // moment this renders `$0.00`, and of the two the wrong one is the one a person would believe.
    return `<div class="ug-head"><span class="ug-cost">not read yet</span>
      <span class="ug-when">Refresh asks each box for its own transcripts — nothing is read on page load</span>
      ${refresh}</div>${hint}`;
  }

  const t = u.totals;
  const read = usageRead(u.read_at, u.fresh, nowMs);

  const head = `<div class="ug-head">
    <span class="ug-cost">${usd(t.cost)}</span>
    <span class="ug-when${read.stale ? " stale" : ""}">${e(read.text)}</span>
    ${refresh}
    <span class="ug-sub">${fmtTok(t.tokens)} tokens · ${fmtExact(u.boxes_read)} boxes · ${fmtExact(u.transcripts_read)} transcripts${
      u.prices_as_of ? ` · prices as of ${e(u.prices_as_of)}` : ""}</span>
  </div>`;

  // The caveat, always drawn — the empty case included.
  //
  // A model the price table did not know contributes tokens and no dollars, so its cost silently
  // reads as zero and the fleet total reads as a cheaper month than it was. That is a wrong answer
  // wearing the clothes of a right one, and the only defence is to say so on screen. The empty list
  // is drawn too, because "no unpriced models" and "this panel does not check" are indistinguishable
  // when the row is simply absent, and a reader cannot tell which silence they are looking at.
  const un = Array.isArray(u.unpriced) ? u.unpriced : [];
  const unpriced = un.length
    ? `<div class="ug-caveat bad"><span class="ug-mark">!</span><span class="ug-ctext">
         <b>${fmtExact(un.length)} model${un.length === 1 ? "" : "s"} had no price</b> — the tokens are
         counted, the dollars are not, so the total above is a floor rather than the bill:
         ${un.map(m => `${e(m.model)} (${fmtExact(m.tokens)} tokens)`).join(", ")}.
       </span></div>`
    : `<div class="ug-caveat ok"><span class="ug-mark">✓</span><span class="ug-ctext">
         every model in this reading had a price, so no tokens are counted at zero.
       </span></div>`;

  // The insight, on screen rather than in a `title`.
  //
  // Put in the open deliberately, and SKEIN-486's incident is the reason: every detail of the health
  // report used to live in a `title` attribute — uncopyable, invisible on a phone, gone on scroll —
  // and moving it into the pane is what made it readable. A panel that shows only dollars invites
  // exactly one conclusion, "write shorter prompts", and this line is the evidence that the
  // conclusion is wrong: almost the whole bill is context replayed on every turn.
  const insight = `<div class="ug-insight">
    <b>${usagePct(t.cache_read, t.tokens)}</b> of these tokens are cache reads — the conversation so
    far, re-sent on every turn — against ${usagePct(t.output, t.tokens)} written by the model and
    ${usagePct(t.input, t.tokens)} typed as fresh input. The bill follows how much context a turn
    carries and how many turns there are, not how much anyone types.
  </div>`;

  const boxes = (Array.isArray(u.boxes) ? u.boxes : []).slice().sort((a, b) => b.cost - a.cost);
  const topBox = Math.max(...boxes.map(b => b.cost), 0);
  const boxRows = boxes.map(b => {
    const mix = Object.entries(b.models || {}).sort((x, y) => y[1] - x[1])
      .map(([m, c]) => `${e(m)} ${usd(c)}`).join(" · ");
    return `<div class="ug-row">
      <span class="ug-nm">${e(b.box)}</span>${bar(b.cost, topBox)}
      <span class="ug-fig"><b>${usd(b.cost)}</b> · ${fmtTok(b.tokens)}${
        b.days ? ` · ${fmtExact(b.days)}d` : ""}${
        b.first && b.last ? ` · ${e(b.first)}→${e(b.last)}` : ""}</span>
      ${mix ? `<span class="ug-mix">${mix}</span>` : ""}
    </div>`;
  }).join("");

  const months = (Array.isArray(u.months) ? u.months : []).slice().sort((a, b) => String(a.month).localeCompare(String(b.month)));
  const topMonth = Math.max(...months.map(m => m.cost), 0);
  const today = readingDay(u.read_at, nowMs);
  const monthRows = months.map(m => `<div class="ug-row">
      <span class="ug-nm">${e(m.month)}${today && String(m.month) === today.slice(0, 7) ? SO_FAR : ""}</span>${bar(m.cost, topMonth)}
      <span class="ug-fig"><b>${usd(m.cost)}</b> · ${fmtTok(m.tokens)}${
        m.cache_read !== undefined && m.tokens ? ` · ${usagePct(m.cache_read, m.tokens)} cache` : ""}</span>
    </div>`).join("");

  const models = (Array.isArray(u.models) ? u.models : []).slice().sort((a, b) => b.cost - a.cost);
  const topModel = Math.max(...models.map(m => m.cost), 0);
  const modelRows = models.map(m => `<div class="ug-row">
      <span class="ug-nm">${e(m.model)}</span>${bar(m.cost, topModel)}
      <span class="ug-fig"><b>${usd(m.cost)}</b> · ${fmtTok(m.tokens)}</span>
    </div>`).join("");

  // Weeks, from the days (see `usageWeeks`). Each shows its cost, its share of the fleet total and
  // the boxes that drove it; the week the reading was taken in is marked as running.
  const weeks = usageWeeks(u.daily);
  const topWeek = Math.max(...weeks.map(w => w.cost), 0);
  const thisWeek = today ? isoWeekStart(today) : null;
  const year = today ? Number(today.slice(0, 4)) : undefined;
  const weekRows = weeks.map(w => {
    const mix = topBoxes(w.by_box, e);
    return `<div class="ug-row ug-week">
      <span class="ug-nm">${e(weekLabel(w.start, year))}${w.start === thisWeek ? SO_FAR : ""}</span>${bar(w.cost, topWeek)}
      <span class="ug-fig"><b>${usd(w.cost)}</b> · ${usagePct(w.cost, t.cost)} of the total</span>
      ${mix ? `<span class="ug-mix">${mix}</span>` : ""}
    </div>`;
  }).join("");
  const zone = weekRows
    ? `<div class="note ug-zone">Weeks run Monday to Sunday. Every day on this pane is a UTC date, so an evening turn west of Greenwich counts toward the next day.</div>`
    : "";

  // The daily series is the only thing here that shows a direction rather than a position, which is
  // why it gets a shape as well as a table. The hover carries the exact day; the busiest one is
  // named in words underneath, and the latest days are rows below that (SKEIN-1237), because a fact
  // that exists only in a `title` is a fact on a phone nobody has.
  const daily = (Array.isArray(u.daily) ? u.daily : []).slice().sort((a, b) => String(a.day).localeCompare(String(b.day)));
  const topDay = Math.max(...daily.map(d => d.cost), 0);
  const busiest = daily.slice().sort((a, b) => b.cost - a.cost)[0];
  const busiestBox = busiest && Object.entries(busiest.by_box || {}).sort((x, y) => y[1] - x[1])[0];
  const dayStrip = daily.length
    ? `<div class="ug-days">${daily.map(d =>
        `<span class="ug-day" title="${e(d.day)} · ${usd(d.cost)}"><i style="height:${
          topDay > 0 ? Math.max(2, Math.round((d.cost / topDay) * 100)) : 0}%"></i></span>`).join("")}</div>`
      + `<div class="ug-dfoot">${fmtExact(daily.length)} day${daily.length === 1 ? "" : "s"} of spend`
      + (busiest ? `, the heaviest ${e(busiest.day)} at ${usd(busiest.cost)}` : "")
      + (busiestBox ? ` — most of it ${e(busiestBox[0])}, ${usd(busiestBox[1])}` : "")
      + `.${daily.length > UG_DAY_ROWS ? ` The latest ${fmtExact(UG_DAY_ROWS)} are listed below.` : ""}</div>`
      + daily.slice(-UG_DAY_ROWS).map(d => {
        const mix = topBoxes(d.by_box, e);
        const dow = DOW[new Date(dayMs(d.day)).getUTCDay()];
        return `<div class="ug-row ug-dayrow">
      <span class="ug-nm">${dow ? `${dow} ` : ""}${e(d.day)}</span>${bar(d.cost, topDay)}
      <span class="ug-fig"><b>${usd(d.cost)}</b></span>
      ${mix ? `<span class="ug-mix">${mix}</span>` : ""}
    </div>`;
      }).join("")
    : "";

  return head + hint + unpriced + insight
    + `<div class="ug-h">skein's own reading</div>` + ownHtml(u.own, e)
    + section("By box", boxRows, "no box reported a reading")
    + section("By model", modelRows, "no model in this reading")
    + section("By month", monthRows, "no month in this reading")
    + section("By week", weekRows + zone, "no week in this reading")
    + section("By day", dayStrip, "no daily series in this reading");
}

// ── the cost page at /next: one chosen period drives every figure (SKEIN-1623) ───────────────────
//
// `usageHtml` above is the current cockpit's panel and stays as it is until the swap. What follows
// is the new page's logic (src/web/next/cost.js draws it): a period is a day, a calendar week, a
// month or all time; the page asks `/api/usage?from=&to=` for it and every figure on the page is
// that answer's. Two figures are not the period's own and say so: the chart of periods around it
// and the comparison with the period before, both summed from the all-time answer's `daily`.
//
// **Which period is "now" is the owner's calendar; what a day holds is UTC.** The reader dates
// every turn by its UTC day (`utc_day` in src/usage.rs), so `from` and `to` are UTC days and the
// page says so. The day the picker opens on, and the latest one it can step to, is the owner's own
// local date (`costLocalDay`), because "this week" is the week on their wall, not Greenwich's.

const MONTH_NAMES = ["January", "February", "March", "April", "May", "June", "July", "August",
  "September", "October", "November", "December"];
const DOW_LONG = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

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

// The cost of the days in `daily` from `from` to `to`, inclusive. Every day's `cost` already holds
// skein's own calls, so this is the whole bill for the span, as `totals.cost` is for a period.
const spanCost = (daily, from, to) => (Array.isArray(daily) ? daily : [])
  .filter(d => d && d.day >= from && d.day <= to).reduce((s, d) => s + (Number(d.cost) || 0), 0);

// How many bars the chart draws for each kind.
const BARS = { day: 14, week: 12, month: 12 };

/** The chart of periods, which is also the picker: the periods of the chosen kind around it, each
 *  with its cost from the all-time answer's `daily`, oldest first. It ends at the period that holds
 *  `today` unless the chosen one is further back than the chart reaches, when it ends at that one.
 *  For all time it is every month from the first with spend to today's, and a click picks a month. */
export function costBars(all, sel, today) {
  const daily = all && Array.isArray(all.daily) ? all.daily : [];
  if (!sel || !today) return [];
  const kind = sel.kind === "all" ? "month" : sel.kind;
  const now = costPeriod(kind, today);
  let periods = [];
  if (sel.kind === "all") {
    const first = daily.map(d => d.day).filter(Boolean).sort()[0];
    if (!first) return [];
    for (let p = costPeriod("month", first); p && p.from <= now.from; p = costStep(p, 1)) periods.push(p);
  } else {
    let end = now;
    let back = 0;
    for (let p = now; p && p.from > sel.from && back < BARS[kind]; p = costStep(p, -1)) back++;
    if (back >= BARS[kind]) end = sel;
    for (let i = 0, p = end; i < BARS[kind] && p; i++, p = costStep(p, -1)) periods.unshift(p);
  }
  const short = p => {
    const a = new Date(dayMs(p.from));
    return kind === "month" ? MON[a.getUTCMonth()] : `${a.getUTCDate()} ${MON[a.getUTCMonth()]}`;
  };
  return periods.map(p => ({
    kind, from: p.from, to: p.to, label: short(p), long: costLabel(p),
    cost: spanCost(daily, p.from, p.to),
    on: sel.kind !== "all" && p.from === sel.from,
    running: costRunning(p, today).state === "running",
  }));
}

/** The chosen period against the one before it, from the all-time answer's `daily`. While the
 *  chosen period is still running it is set against the same number of days of the one before, so
 *  a week three days in is not compared with a whole week. `null` for all time. */
export function costCompare(all, sel, today) {
  if (!sel || sel.kind === "all") return null;
  const daily = all && Array.isArray(all.daily) ? all.daily : [];
  const prev = costStep(sel, -1);
  const run = costRunning(sel, today);
  const one = COST_KINDS.find(k => k.kind === sel.kind).one;
  const before = sel.kind === "day" ? "the day before" : `last ${one}`;
  const Before = before[0].toUpperCase() + before.slice(1);
  const full = spanCost(daily, prev.from, prev.to);
  const partial = run.state === "running" && sel.kind !== "day" && run.daysIn < run.days;
  const cur = spanCost(daily, sel.from, partial ? dayOf(dayMs(sel.from) + (run.daysIn - 1) * DAY_MS) : sel.to);
  const base = partial ? spanCost(daily, prev.from, dayOf(dayMs(prev.from) + (run.daysIn - 1) * DAY_MS)) : full;
  const by = !partial ? "" : sel.kind === "week"
    ? ` by its ${DOW_LONG[new Date(dayMs(today)).getUTCDay()]}`
    : ` by day ${run.daysIn}`;
  const title = `Against ${before}`;
  if (!(base > 0)) {
    return { title, value: "—", note: `${Before} spent nothing${by}${partial && full > 0 ? `, ${usd(full)} in full` : ""}.` };
  }
  const pct = Math.round(((cur - base) / base) * 100);
  return {
    title,
    value: `${pct > 0 ? "+" : pct < 0 ? "−" : ""}${Math.abs(pct)}%`,
    note: partial ? `${Before} was ${usd(base)}${by}, ${usd(full)} in full.` : `${Before} was ${usd(full)}.`,
  };
}

/** The boxes that spent in the period, most expensive first: each with its repo (from the period's
 *  own cells), cost, share of the top box for the bar, tokens, the days it was active out of the
 *  period's days so far, and its models' costs in words. `idle` names the boxes the all-time
 *  answer knows that spent nothing in this period. */
export function costBoxes(cur, all, sel, today) {
  const boxes = (cur && Array.isArray(cur.boxes) ? cur.boxes : []).slice().sort((a, b) => b.cost - a.cost);
  const top = Math.max(0, ...boxes.map(b => Number(b.cost) || 0));
  const repoOf = {};
  for (const c of cur && Array.isArray(cur.cells) ? cur.cells : []) {
    if (c && c.box && c.repo && !repoOf[c.box]) repoOf[c.box] = c.repo;
  }
  const run = costRunning(sel, today);
  const rows = boxes.map(b => ({
    name: b.box,
    repo: repoOf[b.box] || "",
    cost: b.cost,
    pct: top > 0 ? Math.max(1, Math.round((b.cost / top) * 100)) : 0,
    tokens: b.tokens,
    active: sel && sel.kind !== "all" && run.daysIn
      ? `${fmtExact(b.days)} of ${fmtExact(run.daysIn)} day${run.daysIn === 1 ? "" : "s"}`
      : `${fmtExact(b.days)} day${Number(b.days) === 1 ? "" : "s"}${b.first && b.last ? `, ${b.first} to ${b.last}` : ""}`,
    mix: Object.entries(b.models || {}).sort((x, y) => y[1] - x[1]).map(([m, c]) => `${m} ${usd(c)}`).join(" · "),
  }));
  const here = new Set(rows.map(r => r.name));
  const idle = sel && sel.kind !== "all"
    ? (all && Array.isArray(all.boxes) ? all.boxes : []).map(b => b.box).filter(n => n && !here.has(n)).sort()
    : [];
  return { rows, idle };
}

/** The period's cost by repo, from its cells: a box's work is its repo's, skein's own calls are no
 *  repo's and are left out (they have their own section), and a box no repo claims is "no repo". */
export function costRepos(cur) {
  const by = new Map();
  for (const c of cur && Array.isArray(cur.cells) ? cur.cells : []) {
    if (!c || !c.box) continue;
    const k = c.repo || "";
    by.set(k, (by.get(k) || 0) + (Number(c.cost) || 0));
  }
  const total = cur && cur.totals ? Number(cur.totals.cost) || 0 : 0;
  const rows = [...by.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  const top = Math.max(0, ...rows.map(r => r[1]));
  return rows.map(([repo, cost]) => ({
    repo: repo || "no repo", cost, share: usagePct(cost, total),
    pct: top > 0 ? Math.max(1, Math.round((cost / top) * 100)) : 0,
  }));
}

/** The period's models, most expensive first, each with whether it had a price. */
export function costModels(cur) {
  const ms = (cur && Array.isArray(cur.models) ? cur.models : []).slice().sort((a, b) => b.cost - a.cost);
  const top = Math.max(0, ...ms.map(m => Number(m.cost) || 0));
  return ms.map(m => ({
    model: m.model, cost: m.cost, tokens: m.tokens, priced: m.priced !== false,
    pct: top > 0 ? Math.max(m.cost > 0 ? 1 : 0, Math.round((m.cost / top) * 100)) : 0,
  }));
}

/** The four kinds of token in the period, as shares of all of them, largest first. */
export function costTokenMix(cur) {
  const t = cur && cur.totals ? cur.totals : {};
  const all = Number(t.tokens) || 0;
  return [
    { key: "cache_read", label: "cache reads", n: t.cache_read },
    { key: "cache_write", label: "written to the cache", n: t.cache_write },
    { key: "output", label: "written by the model", n: t.output },
    { key: "input", label: "new input", n: t.input },
  ].map(x => ({ ...x, n: Number(x.n) || 0, share: usagePct(x.n, all), width: all > 0 ? ((Number(x.n) || 0) / all) * 100 : 0 }));
}

/** skein's own calls in the period: each call site in the owner's words with its cost and calls,
 *  and what the pull-request readings cost.
 *
 *  **The readings are history.** skein no longer reads pull requests (the review engine left in
 *  3b7a5c4f), so a per-reading figure describes readings made before that, and the page says so
 *  with the day of the last one — taken from the all-time answer's `reading_days`, since a period
 *  may hold none. While some readings carry no date a period cannot count its own, and the server
 *  gives no figure (`per_finished: null`); the page says why rather than show nothing. */
export function costOwn(cur, all, sel) {
  const o = cur && cur.own ? cur.own : {};
  const sites = (Array.isArray(o.sites) ? o.sites : []).slice().sort((a, b) => b.cost - a.cost);
  const top = Math.max(0, ...sites.map(s => Number(s.cost) || 0));
  const rows = sites.map(s => ({
    site: s.site, words: OWN_SITES[s.site] || s.site, cost: s.cost, calls: s.calls, tokens: s.tokens,
    pct: top > 0 ? Math.max(1, Math.round((s.cost / top) * 100)) : 0,
  }));
  const r = o.readings || {};
  const ever = all && all.own && all.own.readings ? all.own.readings : r;
  const anyEver = Number(ever.finished) + Number(ever.unfinished) > 0;
  const dated = (all && Array.isArray(all.reading_days) ? all.reading_days : []).map(d => d && d.day).filter(Boolean).sort();
  const last = dated[dated.length - 1];
  const lines = [];
  if (anyEver) {
    const span = sel && sel.kind !== "all";
    if (r.per_finished !== null && r.per_finished !== undefined && Number(r.finished) > 0) {
      lines.push(`${usd(r.per_finished)} per completed pull-request reading · ${fmtTok(r.tokens_per_finished)} tokens (${plural(r.finished, "reading", "readings")}${
        Number(r.unfinished) > 0 ? `; ${fmtExact(r.unfinished)} that did not finish are counted in` : ""}).`);
    } else if (span && Number(r.undated) > 0) {
      lines.push(`skein cannot say what a pull-request reading cost in this period: ${plural(r.undated, "reading has", "readings have")} no date, so the period's own count is not known.`);
    } else if (Number(r.finished) === 0 && Number(r.unfinished) > 0) {
      lines.push(`No pull-request reading finished${span ? " in this period" : ""}, so there is nothing to divide by: ${usd(r.cost)} went on ${fmtExact(r.unfinished)} that did not.`);
    } else if (span) {
      lines.push("No pull-request reading ended in this period.");
    }
    lines.push(`skein no longer reads pull requests, so this is about readings it made before that${last ? `, the last on ${last}` : ""}. It is not a current cost.`);
  }
  if (o.unlabelled_in_boxes) lines.push("Calls made before skein labelled its own are counted under the box they ran in.");
  return { cost: Number(o.cost) || 0, calls: Number(o.calls) || 0, rows, lines };
}

/** The days of a week or a month, each with its cost and the boxes that drove it, from the
 *  period's own `daily`. A day with no spend is listed at $0.00 rather than left out, up to the
 *  last day that has begun; `ahead` counts the days that have not. Nothing for a day or all time. */
export function costDays(cur, sel, today) {
  if (!sel || sel.kind === "day" || sel.kind === "all") return { rows: [], ahead: 0 };
  const run = costRunning(sel, today);
  const by = new Map((cur && Array.isArray(cur.daily) ? cur.daily : []).map(d => [d.day, d]));
  const rows = [];
  for (let i = 0; i < run.daysIn; i++) {
    const day = dayOf(dayMs(sel.from) + i * DAY_MS);
    const d = by.get(day) || { day, cost: 0, by_box: {} };
    rows.push({ day, label: costLabel(costPeriod("day", day)), cost: Number(d.cost) || 0, mix: topBoxes(d.by_box, s => s) });
  }
  const top = Math.max(0, ...rows.map(r => r.cost));
  for (const r of rows) r.pct = top > 0 && r.cost > 0 ? Math.max(1, Math.round((r.cost / top) * 100)) : 0;
  return { rows, ahead: run.days - run.daysIn };
}

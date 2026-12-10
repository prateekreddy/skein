// Settings → Cost at /next (SKEIN-1623), in a real browser against a real `skein-server`.
//
// The answers to `/api/usage` are made here, per period, in the BROWSER: what is under test is
// what the page asks for and what it draws from the answer, and a fixture fleet's real reading
// would give every period the same empty answer, which no check about a period could fail on. The
// shape is the server's (`UsageReport` after SKEIN-1622 and SKEIN-1630); its sums are the Rust
// tests' (tests/server/usage.rs), and what each figure says is cockpit/test/usage.test.mjs's. One
// request is let through to the real server, to hold that it accepts the period the page sends.
//
// The clock is Monday 14 Dec 2026, 03:00 UTC, and the browser is in Los Angeles, where it is still
// Sunday 13 Dec: the owner's week is 7–13 Dec, and Greenwich's has already moved on.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt, and the suite run; the check named went red:
//
// - `renderCost` asking whatever place is on screen: "nothing is asked for before Settings is opened".
// - `coToday` taking the UTC date: "it opens on the owner's own week, which has not ended for them".
// - `drawCost` drawing the spent figure from the all-time answer: "the figures are the chosen
//   period's answer".
// - `costStep` ignoring its direction: "Earlier asks for the week before, and Later stops at today's".
// - the chart's click reading `data-kind` as "day": "a bar of the chart is a period, and clicking it shows that period".
// - the days list not switching kind: "a day of the week shows that day alone".
// - `loadCost` keeping an answer whose ticket is old: "an answer for a period no longer chosen is not drawn".
// - `costOwn` drawing `own.readings.per_finished` as the old panel did: "no per-reading figure is drawn".
// - Refresh not sending `refresh=1`: "Refresh asks for a new reading".
// - the error left undrawn: "a failed answer is said, not drawn as no spend".
//
//   node tests/ui/next-cost.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "c".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-next-cost-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({}));
fs.writeFileSync(path.join(home, "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), "[]");
fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_REGISTRY: path.join(root, "sandboxes.json"),
    SKEIN_LS_CMD: "echo []",
    SKEIN_SELF: "",
  },
});

// The fleet's days: two boxes in two repos, and a call of skein's own. Each period's answer is
// summed from these, as `UsageReport::within` sums its cells.
const REPO = { "alpha-main": "alpha", "beta-docs": "beta" };
const DAYS = {
  "2026-09-20": { "alpha-main": 5 },
  "2026-11-30": { "alpha-main": 50, "beta-docs": 10 },
  "2026-12-02": { "beta-docs": 40 },
  "2026-12-07": { "alpha-main": 61.25 },
  "2026-12-09": { "alpha-main": 12, "beta-docs": 30 },
  "2026-12-13": { "beta-docs": 7 },
};
const OWN = { "2026-12-09": 0.75 };
function answer(from, to) {
  const inside = d => (!from || d >= from) && (!to || d <= to);
  const cells = [];
  for (const [day, boxes] of Object.entries(DAYS)) {
    if (!inside(day)) continue;
    for (const [box, cost] of Object.entries(boxes)) {
      cells.push({ day, box, site: null, repo: REPO[box], model: "opus-5", cost, turns: 1, calls: 0,
        tokens: { input: 1, output: 9, cache_read: 980, cache_write: 10, cache_write_5m: 10, cache_write_1h: 0 } });
    }
  }
  for (const [day, cost] of Object.entries(OWN)) {
    if (inside(day)) cells.push({ day, box: null, site: "S9", repo: null, model: "haiku-5", cost, turns: 1, calls: 1,
      tokens: { input: 1, output: 9, cache_read: 980, cache_write: 10, cache_write_5m: 10, cache_write_1h: 0 } });
  }
  const sum = f => cells.reduce((s, c) => s + f(c), 0);
  const daily = {};
  const boxes = {};
  for (const c of cells) {
    const d = daily[c.day] ||= { day: c.day, cost: 0, by_box: {}, box_tokens: {} };
    d.cost += c.cost;
    if (!c.box) continue;
    d.by_box[c.box] = (d.by_box[c.box] || 0) + c.cost;
    const b = boxes[c.box] ||= { box: c.box, cost: 0, tokens: 0, days: new Set(), models: {} };
    b.cost += c.cost; b.tokens += 1000; b.days.add(c.day); b.models[c.model] = (b.models[c.model] || 0) + c.cost;
  }
  const own = cells.filter(c => c.site);
  // The retired per-reading fields, as a report stored before SKEIN-1652 still has them: the page
  // must not draw them, and with them here a page that did would fail "no per-reading figure".
  const readingDays = [{ day: "2026-09-20", finished: 2, unfinished: 0 }].filter(d => inside(d.day));
  const finished = readingDays.reduce((s, d) => s + d.finished, 0);
  return {
    prices_as_of: "2026-11-30", read_at: "2026-12-14T02:40:00Z", fresh: true, age_secs: 1200,
    boxes_read: 2, transcripts_read: 9, bytes_read: 1,
    totals: { cost: sum(c => c.cost), tokens: cells.length * 1000, input: cells.length, output: cells.length * 9,
      cache_read: cells.length * 980, cache_write: cells.length * 10, cache_write_5m: cells.length * 10, cache_write_1h: 0 },
    unpriced: [],
    boxes: Object.values(boxes).map(b => {
      const ds = [...b.days].sort();
      return { ...b, days: ds.length, first: ds[0], last: ds[ds.length - 1] };
    }).sort((a, b) => b.cost - a.cost),
    months: [],
    daily: Object.values(daily).sort((a, b) => a.day.localeCompare(b.day)),
    models: [...new Set(cells.map(c => c.model))].map(m => ({ model: m, cost: sum(c => c.model === m ? c.cost : 0), tokens: 1000, priced: true })),
    notes: {},
    own: { cost: own.reduce((s, c) => s + c.cost, 0), tokens: own.length * 1000, calls: own.length,
      sites: own.length ? [{ site: "S9", cost: own.reduce((s, c) => s + c.cost, 0), tokens: 1000, calls: own.length }] : [],
      readings: { finished, unfinished: 0, cost: finished ? 10 : 0, tokens: 0, undated: 0,
        per_finished: finished ? 10 / finished : null, tokens_per_finished: finished ? 500 : null },
      unlabelled_in_boxes: false },
    from: from || null, to: to || null, cells, reading_days: readingDays,
  };
}

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1440, height: 1000 }, timezoneId: "America/Los_Angeles" });
const page = await context.newPage();
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
await page.clock.setFixedTime(new Date("2026-12-14T03:00:00Z"));
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

const asks = [];               // every /api/usage query the page sent, as `from..to` (`all`, `refresh`)
const real = [];               // the real server's status for each request let through
let hold = null;               // a query whose answer is held back until `release` is called
let release = () => {};
let fail = null;               // which queries are answered with a 500
await page.route(/\/api\/usage(\?|$)/, async route => {
  const u = new URL(route.request().url());
  const from = u.searchParams.get("from"), to = u.searchParams.get("to");
  const key = u.searchParams.get("refresh") ? "refresh" : from || to ? `${from}..${to}` : "all";
  asks.push(key);
  if (from && !real.length) real.push((await route.fetch()).status());
  if (fail && fail(key)) return route.fulfill({ status: 500, contentType: "text/plain", body: "the reader fell over" });
  if (key === hold) await new Promise(res => { release = res; });
  route.fulfill(json(answer(from, to)));
});

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 6000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(80); }
  return !!(await f());
};
const text = sel => page.locator(sel).innerText();
const stat = key => text(`#cost [data-stat="${key}"]`);
const settle = async () => {
  if (!(await until(async () => !(await page.locator("#cost .cpending").count()) && await page.locator("#cost [data-stat]").count()))) {
    throw new Error(`the page did not settle: ${JSON.stringify(await text("#cost"))}`);
  }
};
const lastAsk = () => asks.filter(a => a !== "all").pop();
const want = (got, w, what) => { if (!got.includes(w)) throw new Error(`${what} has no ${JSON.stringify(w)}: ${JSON.stringify(got)}`); };

await page.goto(`${base}/next?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#nav-settings").count()) > 0);

console.log("\nthe cost page");
await check("nothing is asked for before Settings is opened", async () => {
  await page.waitForTimeout(500);
  if (asks.length) throw new Error(`/api/usage was asked ${JSON.stringify(asks)} on page load`);
  await page.locator("#nav-settings").click();
  if (!(await until(() => asks.length >= 2))) throw new Error(`opening Settings asked ${JSON.stringify(asks)}`);
});
await check("it opens on the owner's own week, which has not ended for them", async () => {
  await settle();
  if (!asks.includes("2026-12-07..2026-12-13")) throw new Error(`asked ${JSON.stringify(asks)}, not the week of 7 Dec`);
  want(await text("#costperiod"), "7–13 Dec", "the picker");
  want(await text("#cost .cpick"), "so far, 7 days in", "the picker");
  want(await text("#costfor"), "Everything below is for this week. Weeks run Monday to Sunday. Days are counted in UTC.", "the picker's note");
  if (!(await page.locator("#costlater").isDisabled())) throw new Error("Later can step past today's week");
});
await check("the figures are the chosen period's answer", async () => {
  // 61.25 + 12 + 30 + 7 + 0.75 — not all time's 216.
  want(await stat("spent"), "$111.00", "Spent this week");
  want(await stat("spent"), "Spent this week", "the spent figure");
  // Last week, by its Sunday, is all of it: 50 + 10 + 40.
  want(await stat("against"), "+11%", "the comparison");
  want(await stat("against"), "Last week was $100.00.", "the comparison");
  want(await stat("busiest"), "alpha-main", "Busiest");
  const box = await text('#costboxes [data-box="alpha-main"]');
  for (const w of ["alpha", "$73.25", "Active 2 of 7 days", "opus-5 $73.25"]) want(box, w, "alpha-main's row");
  want(await text("#costrepos"), "alpha", "By repo");
  want(await text("#costown"), "summarising what a box just did", "skein's own calls");
  want(await text("#costprice"), "Every model used this week had a price", "the price check");
  const days = await page.locator("#costdays [data-day]").count();
  if (days !== 7) throw new Error(`${days} days listed for the week, want 7`);
});
await check("no per-reading figure is drawn (SKEIN-1652)", async () => {
  const own = await text("#costown");
  if (/pull-request reading|nothing to divide by/.test(own)) throw new Error(`the retired figure is on the page: ${JSON.stringify(own)}`);
});
await check("Earlier asks for the week before, and Later stops at today's", async () => {
  await page.locator("#costearlier").click();
  if (!(await until(() => lastAsk() === "2026-11-30..2026-12-06"))) throw new Error(`asked ${JSON.stringify(asks)}`);
  await settle();
  want(await text("#costperiod"), "30 Nov–6 Dec", "the picker");
  want(await stat("spent"), "$100.00", "the spent figure");
  want(await text("#costfor"), "Everything below is for 30 Nov–6 Dec.", "the picker's note");
  if (await page.locator("#costlater").isDisabled()) throw new Error("Later is disabled a week before today's");
  await page.locator("#costlater").click();
  if (!(await until(() => lastAsk() === "2026-12-07..2026-12-13"))) throw new Error(`asked ${JSON.stringify(asks)}`);
  await settle();
});
await check("a bar of the chart is a period, and clicking it shows that period", async () => {
  const bars = page.locator("#costchart [data-from]");
  if (await bars.count() !== 12) throw new Error(`${await bars.count()} bars, want 12`);
  if (await page.locator("#costchart .cb.on").getAttribute("data-from") !== "2026-12-07") throw new Error("the lit bar is not this week");
  await page.locator('#costchart [data-from="2026-11-30"]').click();
  if (!(await until(() => lastAsk() === "2026-11-30..2026-12-06"))) throw new Error(`asked ${JSON.stringify(asks)}`);
  await settle();
  want(await text("#costperiod"), "30 Nov–6 Dec", "the picker");
});
await check("a day of the week shows that day alone", async () => {
  await page.locator('#costdays [data-day="2026-12-02"]').click();
  if (!(await until(() => lastAsk() === "2026-12-02..2026-12-02"))) throw new Error(`asked ${JSON.stringify(asks)}`);
  await settle();
  want(await text("#costperiod"), "Wed 2 Dec", "the picker");
  if (await page.locator('#costkind [data-kind="day"]').getAttribute("aria-pressed") !== "true") throw new Error("Day is not the chosen kind");
  want(await stat("spent"), "$40.00", "the spent figure");
  want(await text("#costidle"), "alpha-main spent nothing on Wed 2 Dec.", "the idle line");
});
await check("Month asks for the month the chosen day is in, and All time is the all-time answer", async () => {
  await page.locator('#costkind [data-kind="month"]').click();
  if (!(await until(() => lastAsk() === "2026-12-01..2026-12-31"))) throw new Error(`asked ${JSON.stringify(asks)}`);
  await settle();
  want(await text("#costperiod"), "December 2026", "the picker");
  want(await stat("spent"), "$151.00", "the spent figure");
  await page.locator('#costkind [data-kind="all"]').click();
  // The all-time answer the page already holds is the answer for all time: no second ask.
  if (!(await until(async () => (await text("#costperiod")) === "All time"))) throw new Error(`the picker says ${await text("#costperiod")}`);
  await settle();
  want(await stat("spent"), "$216.00", "the spent figure");
  want(await stat("spent"), "Spent in all", "the spent figure");
  if (await page.locator("#costearlier").count()) throw new Error("All time has an Earlier");
});
await check("a new kind keeps the place: Week after the 1st of December is the week holding it", async () => {
  await page.locator('#costkind [data-kind="week"]').click();
  if (!(await until(() => lastAsk() === "2026-11-30..2026-12-06"))) throw new Error(`asked ${JSON.stringify(asks)}`);
  await settle();
  want(await text("#costperiod"), "30 Nov–6 Dec", "the picker");
});
await check("an answer for a period no longer chosen is not drawn", async () => {
  hold = "2026-11-23..2026-11-29";
  await page.locator("#costearlier").click();
  if (!(await until(() => lastAsk() === hold))) throw new Error(`asked ${JSON.stringify(asks)}`);
  if (!(await until(async () => (await page.locator("#costpending").count()) === 1))) throw new Error("no line says the figures are still the week shown");
  want(await text("#costpending"), "Asking for 23–29 Nov. Below is still 30 Nov–6 Dec.", "the pending line");
  hold = null;
  await page.locator("#costlater").click();
  if (!(await until(() => asks.filter(a => a === "2026-11-30..2026-12-06").length >= 3))) throw new Error(`asked ${JSON.stringify(asks)}`);
  await settle();
  release();
  await page.waitForTimeout(400);
  // Drawn again from what the page now holds, so a late answer that was kept shows here even if
  // nothing redrew when it landed.
  await page.evaluate(() => drawCost());
  want(await text("#costperiod"), "30 Nov–6 Dec", "the picker");
  want(await stat("spent"), "$100.00", "the spent figure, after the late answer for the week before");
});
await check("Refresh asks for a new reading", async () => {
  await page.locator("#costrefresh").click();
  if (!(await until(() => asks.includes("refresh")))) throw new Error(`asked ${JSON.stringify(asks)}`);
  await settle();
  want(await text("#costread"), "Read 20 minutes ago, from each box's own transcripts.", "the head");
});
await check("a failed answer is said, not drawn as no spend", async () => {
  fail = key => key.includes("..");
  await page.locator('#costkind [data-kind="month"]').click();
  if (!(await until(async () => (await page.locator("#costerr").count()) === 1))) throw new Error(`no error on the page: ${JSON.stringify(await text("#cost"))}`);
  want(await text("#costerr"), "skein could not read the fleet's usage: the reader fell over", "the error");
  // The figures left up are said to be the week's, not the month's.
  want(await text("#costpending"), "Below is still 30 Nov–6 Dec.", "the line over the old figures");
  fail = null;
});
await check("the real server accepts the period the page sends", async () => {
  if (real[0] !== 200) throw new Error(`the real /api/usage answered ${JSON.stringify(real)}`);
});
await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});
if (process.env.SKEIN_NEXT_SHOT) {
  await page.locator('#costkind [data-kind="week"]').click();
  await settle();
  await page.screenshot({ path: process.env.SKEIN_NEXT_SHOT, fullPage: true });
  console.log(`screenshot: ${process.env.SKEIN_NEXT_SHOT}`);
}

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-cost-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

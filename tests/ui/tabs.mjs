// Do your open tabs survive a reload — including a reload that lands while the fleet is slow?
//
// The way it can fail loses them for good rather than for one page load: the server serves the
// last good fleet list, or none, while `sbx ls` is slow or failing, so a restore filtered against
// the first fleet list a reload gets drops every tab, and the next save writes `tabs: []` over the
// only record that those tabs existed. The page keeps them: `loadView` (src/web/next/state.js)
// takes the saved tab names as they are, and a fleet list closes a tab only once it names boxes and
// not that one (`goneTabs`, cockpit/src/gonetabs.mjs, whose own tests hold that rule).
//
// Driven: the real page from a real server, tabs opened by clicking the rail, reloads, the fleet's
// list stalled at the route and on the stream, and a browser whose storage refuses.
//
// # How each check is made to fail
//
// - `goneTabs` taking an empty fleet list as evidence (its `!boxes.length` guard dropped):
//   "a reload while the fleet lists no box keeps every tab".
// - `loadView` keeping only the tabs whose box is in `NX.boxes`, which is empty when it runs: every
//   check that reloads with tabs saved.
// - `saveView` leaving `tabs` out of what it writes: "a save keeps the tabs, in strip order", and the
//   checks that reload it.
// - the `typeof t === "string"` filter dropped: "a saved entry that is not a box name is left out".
// - `loadView` taking any `place`: "a place the page does not have is not taken".
// - `saveView`'s or `loadView`'s try/catch removed: "a browser that refuses storage still gets a
//   page".
//
//   node tests/ui/tabs.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "t".repeat(64);
const SAVED = "skein.next.view";
const root = freshFixture(fixtureRoot(), "skein-tabs-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify(["web", "api"].map(id => ({
  id, source: `/src/${id}`, work: path.join(root, "work", id), store: path.join(root, "store", id),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}))));

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({ door, token: API_TOKEN, env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet } });
const base = `http://127.0.0.1:${door.port}`;

const browser = await chromium.launch();
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
const BOXES = [
  { name: "web-main", repo: "web", state: "working", branch: "main" },
  { name: "api", repo: "api", state: "working", branch: "main" },
];

// A page of its own context, so its storage is its own. `stalled` is the fleet's list while
// `sbx ls` is stuck: none. `refuse` is a browser that throws on every storage call.
async function opened({ refuse = false } = {}) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  if (refuse) {
    await context.addInitScript(() => {
      for (const m of ["getItem", "setItem", "removeItem"]) {
        Storage.prototype[m] = () => { throw new DOMException("refused", "SecurityError"); };
      }
    });
  }
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
  const fleetNow = { boxes: BOXES };
  await page.route("**/api/boxes", route => (route.request().method() === "GET" ? route.fulfill(json(fleetNow.boxes)) : route.continue()));
  await streamFromRoutes(page);
  await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  return { context, page, fleetNow };
}
const until = async (page, f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const strip = page => page.locator("#tabs [data-tab]").evaluateAll(els => els.map(e => e.dataset.tab));
const saved = page => page.evaluate(k => JSON.parse(localStorage.getItem(k) || "null"), SAVED);
const placeOn = page => page.evaluate(() => (document.querySelector("[id^=place-].on") || {}).id || "");
const stripIs = async (page, want) => {
  if (!(await until(page, async () => JSON.stringify(await strip(page)) === JSON.stringify(want)))) {
    throw new Error(`tabs: got ${JSON.stringify(await strip(page))}, want ${JSON.stringify(want)}`);
  }
};
// A repo with nothing open is one folded line on the rail, its chevron unfolds it, and its box is a
// click under it.
const openFromRail = async (page, name) => {
  const repo = BOXES.find(b => b.name === name).repo;
  const line = page.locator(`#railbody .rrepo[data-repo="${repo}"]`);
  if (!(await until(page, async () => (await line.count()) === 1))) throw new Error(`${repo} is not on the rail: ${await page.locator("#railbody").innerText()}`);
  if ((await line.getAttribute("aria-expanded")) === "false") await line.locator(".chev").click();
  const row = page.locator(`#railbody .rbox[data-box="${name}"]`);
  if (!(await until(page, async () => (await row.count()) === 1))) throw new Error(`${name} is not on the rail: ${await page.locator("#railbody").innerText()}`);
  await row.click();
};
const pages = [];

console.log("\nreloads");
const A = await opened();
pages.push(A);
await check("a save keeps the tabs, in strip order", async () => {
  await openFromRail(A.page, "web-main");
  await openFromRail(A.page, "api");
  await stripIs(A.page, ["web-main", "api"]);
  const v = await saved(A.page);
  if (JSON.stringify(v && v.tabs) !== JSON.stringify(["web-main", "api"])) throw new Error(`saved: ${JSON.stringify(v)}`);
});
await check("a reload reopens what was open, in the saved order, on the box you were on", async () => {
  await A.page.reload({ waitUntil: "domcontentloaded" });
  await stripIs(A.page, ["web-main", "api"]);
  const on = await A.page.locator("#tabs .tab.on").getAttribute("data-tab").catch(() => "");
  if (on !== "api") throw new Error(`the tab on is ${JSON.stringify(on)}, want "api"`);
});

console.log("\nthe fleet stalled");
await check("a reload while the fleet lists no box keeps every tab", async () => {
  A.fleetNow.boxes = [];
  await A.page.reload({ waitUntil: "domcontentloaded" });
  await stripIs(A.page, ["web-main", "api"]);
  // Held a while, past the stream's next opening, so a filter that ran on any later list would show.
  await A.page.waitForTimeout(2500);
  await stripIs(A.page, ["web-main", "api"]);
});
await check("and a save then does not erase them", async () => {
  await A.page.locator("#nav-inbox").click();
  if (!(await until(A.page, async () => (await placeOn(A.page)) === "place-inbox"))) throw new Error(`the place is ${await placeOn(A.page)}`);
  const v = await saved(A.page);
  if (JSON.stringify(v && v.tabs) !== JSON.stringify(["web-main", "api"])) throw new Error(`saved: ${JSON.stringify(v)}`);
});

console.log("\nwhat is not taken from storage");
await check("a saved entry that is not a box name is left out, and a place the page does not have is not taken", async () => {
  A.fleetNow.boxes = BOXES;
  await A.page.evaluate(k => localStorage.setItem(k, JSON.stringify({ tabs: ["web-main", 7, null, { box: "x" }], place: "review", box: "web-main" })), SAVED);
  await A.page.reload({ waitUntil: "domcontentloaded" });
  await stripIs(A.page, ["web-main"]);
  if (!(await until(A.page, async () => (await placeOn(A.page)) === "place-inbox"))) throw new Error(`the place is ${await placeOn(A.page)}, want the Inbox`);
});
await check("a first visit opens nothing and starts on the Inbox", async () => {
  await A.page.evaluate(() => localStorage.clear());
  await A.page.reload({ waitUntil: "domcontentloaded" });
  if (!(await until(A.page, async () => (await placeOn(A.page)) === "place-inbox"))) throw new Error(`the place is ${await placeOn(A.page)}`);
  await stripIs(A.page, []);
});

console.log("\nstorage refused");
const R = await opened({ refuse: true });
pages.push(R);
await check("a browser that refuses storage still gets a page, and its tabs work for the visit", async () => {
  await openFromRail(R.page, "api");
  await stripIs(R.page, ["api"]);
  if (!(await until(R.page, async () => (await placeOn(R.page)) === "place-box"))) throw new Error(`the place is ${await placeOn(R.page)}`);
});

await check("the pages raised no errors", () => {
  const errors = pages.flatMap(({ page }) => { page.seen.sayBlips(); return page.seen.errors; });
  if (errors.length) throw new Error(errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  for (const [i, { page }] of pages.entries()) {
    const shot = path.join(root, `tabs-failure-${i}.png`);
    await page.screenshot({ path: shot }).catch(() => {});
  }
  console.log(`fixture kept for inspection: ${root}`);
}
await browser.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

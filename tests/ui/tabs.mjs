// Do your open tabs survive a reload — including a reload that lands while the fleet is slow?
//
// The way it can fail loses them for good rather than for one page load: the server serves the
// last good fleet list, or none, while `sbx ls` is slow or failing, so a restore filtered against
// the first fleet list a reload gets drops every tab, and the next save writes `tabs: []` over the
// only record that those tabs existed. The page keeps them: `loadView` (src/web/next/state.js)
// takes the saved tab names as they are, and a fleet list closes a tab only once it names boxes and
// not that one (`goneTabs`, cockpit/src/gonetabs.mjs, whose own tests hold that rule).
//
// And is the order the person gives them kept (SKEIN-1992)? A tab dragged with the pointer lands
// where it is let go, with a mark showing where while it is held, Escape or a release off the strip
// moves nothing, ⌥⇧[ / ⌥⇧] move the open tab, a reload comes back in the new order, and in a
// narrow strip the open tab stays shown after it is moved.
//
// Driven: the real page from a real server, tabs opened by clicking the rail, reloads, the fleet's
// list stalled at the route and on the stream, a browser whose storage refuses, and drags made of
// real pointer presses, moves and releases.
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
// - `tabsMoved` (cockpit/src/taborder.mjs) not counting the slot its own tab leaves: "a tab dragged
//   to the front lands there" and "dragged to the end".
// - `putTabs` (tabs.js) not saving: "the dragged order survives a reload".
// - `markTabDrop` drawing nothing: "while held, a mark shows where it will land".
// - `endTabDrag` not drawing the strip afresh when the order is unchanged, so the release over the
//   tab the press was on is a click on it: "and a drag is not a click". The same check, on CI: the
//   drag not telling redraw.js its press is no click, which then keeps the tab under the release.
// - `endTabDrag` taking a cancelled drag: "Escape mid-drag moves nothing", "let go off the strip".
// - `tab-move-left`/`-right` not in boot.js's NX_KEY_ACTS: "⌥⇧] and ⌥⇧[ move the open tab".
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
  // Never opened from the rail: tabs for these are restored from a saved view, for the drag and
  // for a narrow strip that cannot show every tab.
  ...["web-docs", "web-a-long-feature-branch", "web-another-long-branch", "web-third-long-branch"]
    .map(name => ({ name, repo: "web", state: "working", branch: name })),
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

console.log("\ndragging a tab");
const D = await opened();
pages.push(D);
const center = async (page, name) => {
  const b = await page.locator(`#tabs .tab[data-tab="${name}"]`).boundingBox();
  if (!b) throw new Error(`no tab ${name} on the strip`);
  return { x: b.x + b.width / 2, y: b.y + b.height / 2, left: b.x, right: b.x + b.width };
};
// A press on `name`, moves in steps (so the page sees a drag, not a jump) to the point `to` gives,
// `then` while still held, and the release. `to` is asked after the press, from the strip as it is
// drawn then: the rail beside the strip settles its width after a load, which moves every tab.
const drag = async (page, name, to, then) => {
  await settled(page);
  const from = await center(page, name);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  try {
    const { x, y } = await to();
    await page.mouse.move(x, y, { steps: 12 });
    if (then) await then();
  } finally {
    await page.mouse.up();
  }
};
// The strip has stopped moving: its tabs where they were a beat ago.
const settled = async page => {
  const at = () => page.locator("#tabs .tab").evaluateAll(els => els.map(e => e.getBoundingClientRect().left).join());
  let was = await at();
  for (let i = 0; i < 20; i++) {
    await page.waitForTimeout(100);
    const now = await at();
    if (now === was) return;
    was = now;
  }
};
const edge = (page, name, side, dy = 0) => async () => {
  const t = await center(page, name);
  return { x: side === "left" ? t.left + 4 : t.right - 3, y: t.y + dy };
};
const onTab = page => page.locator("#tabs .tab.on").getAttribute("data-tab").catch(() => "");
const seed = async (page, tabs, box) => {
  await page.evaluate(([k, v]) => localStorage.setItem(k, JSON.stringify(v)), [SAVED, { tabs, place: "box", box }]);
  await page.reload({ waitUntil: "domcontentloaded" });
  await stripIs(page, tabs);
};
await check("a tab dragged to the front lands there, and while held a mark shows where it will land", async () => {
  await seed(D.page, ["web-main", "api", "web-docs"], "web-main");
  await drag(D.page, "web-docs", edge(D.page, "web-main", "left"), async () => {
    const mark = await D.page.locator("#tabs .tab.dropbefore").evaluateAll(els => els.map(e => e.dataset.tab));
    if (JSON.stringify(mark) !== JSON.stringify(["web-main"])) throw new Error(`the mark is before ${JSON.stringify(mark)}, want web-main`);
  });
  await stripIs(D.page, ["web-docs", "web-main", "api"]);
});
// Let go over the tab it started on, a release that is a click on that tab unless the page drops it.
await check("and a drag is not a click: one let go over its own tab leaves the open tab open", async () => {
  if ((await onTab(D.page)) !== "web-main") throw new Error(`the tab on is ${await onTab(D.page)}, want "web-main"`);
  await drag(D.page, "api", edge(D.page, "api", "right"));
  await D.page.waitForTimeout(300);
  await stripIs(D.page, ["web-docs", "web-main", "api"]);
  const on = await onTab(D.page);
  if (on !== "web-main") throw new Error(`the tab on is ${JSON.stringify(on)}, want "web-main"`);
});
await check("a tab dragged to the end lands there, with the mark after the last tab", async () => {
  await drag(D.page, "web-docs", edge(D.page, "api", "right"), async () => {
    const mark = await D.page.locator("#tabs .tab.dropafter").evaluateAll(els => els.map(e => e.dataset.tab));
    if (JSON.stringify(mark) !== JSON.stringify(["api"])) throw new Error(`the mark is after ${JSON.stringify(mark)}, want api`);
  });
  await stripIs(D.page, ["web-main", "api", "web-docs"]);
});
await check("the dragged order survives a reload", async () => {
  await drag(D.page, "api", edge(D.page, "web-main", "left"));
  await stripIs(D.page, ["api", "web-main", "web-docs"]);
  await D.page.reload({ waitUntil: "domcontentloaded" });
  await stripIs(D.page, ["api", "web-main", "web-docs"]);
  const v = await saved(D.page);
  if (JSON.stringify(v && v.tabs) !== JSON.stringify(["api", "web-main", "web-docs"])) throw new Error(`saved: ${JSON.stringify(v)}`);
});
await check("Escape mid-drag moves nothing, and nor does letting go off the strip", async () => {
  await drag(D.page, "web-docs", edge(D.page, "api", "left"), () => D.page.keyboard.press("Escape"));
  await D.page.waitForTimeout(200);
  await stripIs(D.page, ["api", "web-main", "web-docs"]);
  if (await D.page.locator("#tabs .dropbefore, #tabs .dropafter, #tabs .dragging").count()) throw new Error("a mark is left on the strip");
  await drag(D.page, "web-docs", edge(D.page, "api", "left", 300));
  await D.page.waitForTimeout(200);
  await stripIs(D.page, ["api", "web-main", "web-docs"]);
});
await check("⌥⇧] and ⌥⇧[ move the open tab without switching, and ⌥1 still switches", async () => {
  await D.page.locator("#tabs .tab[data-tab='web-main']").click();
  await D.page.keyboard.press("Alt+Shift+BracketRight");
  await stripIs(D.page, ["api", "web-docs", "web-main"]);
  await D.page.keyboard.press("Alt+Shift+BracketLeft");
  await D.page.keyboard.press("Alt+Shift+BracketLeft");
  await stripIs(D.page, ["web-main", "api", "web-docs"]);
  if ((await onTab(D.page)) !== "web-main") throw new Error(`the tab on is ${await onTab(D.page)}`);
  await D.page.keyboard.press("Alt+Digit2");
  if (!(await until(D.page, async () => (await onTab(D.page)) === "api"))) throw new Error(`⌥2 left ${await onTab(D.page)} on`);
});
await check("in a narrow strip, the open tab moved to the end is still shown", async () => {
  const all = BOXES.map(b => b.name);
  await D.page.setViewportSize({ width: 820, height: 900 });
  await seed(D.page, all, all[0]);
  if (!(await until(D.page, async () => (await D.page.locator("#tabmore").count()) === 1))) throw new Error("the narrow strip shows every tab, so nothing here is hidden");
  for (let i = 0; i < all.length; i++) await D.page.keyboard.press("Alt+Shift+BracketRight");
  await stripIs(D.page, [...all.slice(1), all[0]]);
  const shown = await D.page.locator(`#tabs .tab[data-tab="${all[0]}"]`).isVisible();
  if (!shown) throw new Error(`${all[0]} is open and hidden behind ${await D.page.locator("#tabmore").innerText()}`);
  await D.page.reload({ waitUntil: "domcontentloaded" });
  await stripIs(D.page, [...all.slice(1), all[0]]);
  if (!(await D.page.locator(`#tabs .tab[data-tab="${all[0]}"]`).isVisible())) throw new Error(`${all[0]} is hidden after a reload`);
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

// The cockpit (/) at the three widths people use it at — a phone (390px), a laptop (1280px)
// and a desktop (1600px) — measured in a real browser against a real `skein-server` (SKEIN-1789).
//
// Every claim is a measurement of a page a person could be looking at: a rectangle, what a click at
// a point would land on, how wide the page scrolls. "On screen" means hittable: the element is what
// `elementFromPoint` finds at its own centre, inside the window, not merely present in the DOM.
//
// What it measures:
// - at 390, the rail and the tab strip with no sideways scroll on the page, on the Inbox, on a box
//   and with the box's settings open;
// - at 1280 and 1600, a box's header with Restart beside it, and its settings with Stop and Delete;
// - the narrow window SKEIN-1597 built (screen 16): an Inbox item opens as a panel over the list
//   rather than beside it. `next-inbox.mjs` drives that panel's keys at 820px; this measures it at a
//   phone's width and checks the wide window still puts the item beside the list.
//
// Restart asking when the agent is working is `next-box.mjs`'s, and is not repeated here.
//
// # The fixture
//
// One repo, `alpha`, with three placed boxes, one of them with a name long enough to crowd a tab
// strip, all three open as tabs; and one question waiting from `alpha-main`, so the Inbox has an
// item. Settings is faked in the BROWSER, as in `next-box.mjs`: what it reads lives inside a box.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - `.tab`'s `min-height` taken out, so a wrapped strip shares its 34px among its rows: "every
//   open box's tab is on screen, a full row tall" at 390 (the tabs were 14px).
// - the 720px media query's `#app { flex-direction:column }` taken out, so the 236px rail squeezes
//   the work area to 154px: "the rail is above the work area, the full width" at 390.
// - `.tab .tn` given a 600px min-width: "the page does not scroll sideways" at 390.
// - `.bsend`'s `position:sticky` taken out: "Settings has Stop and Delete on screen" at 1280.
// - the 900px media query's `.idetail { position:absolute }` taken out: "an Inbox item opens as a
//   panel over the list" at 390.
//
//   node tests/ui/next-layout.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "y".repeat(64);
const FLEET = "skein-next-layout";
const BOXES = ["alpha-main", "alpha-feat-session-token-storage-rework", "alpha-spike"];

const root = freshFixture(fixtureRoot(), "skein-next-layout");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "/src/alpha", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
const bin = path.join(root, "bin");
fs.mkdirSync(bin);
const sbx = path.join(bin, "sbx");
writeExecutable(sbx, "#!/bin/bash\ncase \"$1\" in\n  ls) echo '[]'; exit 0 ;;\nesac\nexit 0\n");
const listeners = [];
for (const name of BOXES) {
  fs.writeFileSync(path.join(home, "places", `${name}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  fs.mkdirSync(path.join(fleet, name), { recursive: true });
  const srv = net.createServer(c => c.destroy());
  await new Promise(res => srv.listen(path.join(fleet, name, "session.sock"), res));
  listeners.push(srv);
}
const asked = path.join(fleet, ".skein", "asks", "requests", BOXES[0]);
fs.mkdirSync(asked, { recursive: true });
fs.writeFileSync(path.join(asked, "q-00000001.json"), JSON.stringify({
  id: "q-00000001", box: BOXES[0], question: "Should the enclave tests run against staging or the local stub?",
  options: ["Staging", "Local stub"], asked: new Date(Date.now() - 10 * 60000).toISOString(),
}));

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_REGISTRY: path.join(root, "sandboxes.json"),
    SKEIN_LS_CMD: `${sbx} ls --json`,
    SKEIN_ATTACH_CMD: "exec cat",
    SKEIN_SHELL_CMD: "exec cat",
    PATH: `${bin}:${process.env.PATH}`,
    // Set and empty, so a server started inside a box does not add that box to the fixture's fleet.
    SKEIN_SELF: "",
  },
});
const base = `http://127.0.0.1:${door.port}`;
const browser = await chromium.launch();
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

/** `sel`'s rectangle, rounded, or null when it is not in the page. */
const rect = (page, sel) => page.evaluate(s => {
  const e = document.querySelector(s);
  if (!e) return null;
  const r = e.getBoundingClientRect();
  return { left: Math.round(r.left), right: Math.round(r.right), top: Math.round(r.top), bottom: Math.round(r.bottom),
    width: Math.round(r.width), height: Math.round(r.height) };
}, sel);
/** "yes" when a click at the centre of `sel` would land on it: on screen and uncovered. Otherwise
 *  what is wrong, in words. */
const hittable = (page, sel) => page.evaluate(s => {
  const e = document.querySelector(s);
  if (!e) return "absent";
  const r = e.getBoundingClientRect();
  if (!r.width || !r.height) return "no box";
  const x = r.left + r.width / 2, y = r.top + r.height / 2;
  if (x < 0 || y < 0 || x > innerWidth || y > innerHeight) return `off screen at ${Math.round(x)},${Math.round(y)}`;
  const at = document.elementFromPoint(x, y);
  return at && (at === e || e.contains(at)) ? "yes" : `covered by ${at ? at.id || at.className || at.tagName : "nothing"}`;
}, sel);
/** How far the page itself scrolls sideways: 0 when it does not. */
const sideways = page => page.evaluate(() => Math.max(document.documentElement.scrollWidth, document.body.scrollWidth) - innerWidth);
const hitAll = async (page, sels) => {
  const bad = [];
  for (const s of sels) { const h = await hittable(page, s); if (h !== "yes") bad.push(`${s}: ${h}`); }
  if (bad.length) throw new Error(bad.join("; "));
};

/** A page on the cockpit at `w`×`h`, with every box open in a tab and the last one on screen. */
async function cockpit(w, h) {
  const page = await browser.newPage({ viewport: { width: w, height: h } });
  page.setDefaultTimeout(8000);
  page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
  await page.route("**/api/boxes/*/settings", route => {
    const name = decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]);
    route.fulfill(json({
      name, repo: "alpha", connection: "", has_tracking_override: false, own_git_name: "", own_git_email: "",
      privileged: false, exposure: "covered", own_disk: "", effective_connection: "", effective_git_name: "A Dev",
      effective_git_email: "dev@example.com", effective_disk_mb: 10240, wired: false, agent: "claude", repo_connection: "",
    }));
  });
  await page.route("**/api/sync", route => route.fulfill(json({ connections: [], ready: true })));
  await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page.waitForFunction(n => document.querySelectorAll("#railbody .rbox").length + document.querySelectorAll("#railbody .rrepo.folded").length >= 1
    && Array.isArray(NX.boxes) && NX.boxes.length >= n, BOXES.length, { timeout: 15000 });
  for (const name of BOXES) await page.evaluate(n => openBox(n), name);
  await page.waitForFunction(n => document.querySelectorAll("#tabs .tab").length === n, BOXES.length);
  return page;
}
const tabs = BOXES.map(n => `#tabs .tab[data-tab="${n}"]`);
/** The box's settings, opened, with its Stop and Delete drawn. */
async function openSettings(page) {
  if (!(await page.locator("#boxset").isVisible())) await page.locator("#boxsetbtn").click();
  await page.locator("#bsstop").waitFor();
  await page.locator("#bsdel").waitFor();
}
async function closeSettings(page) {
  if (await page.locator("#boxset").isVisible()) await page.locator("#boxsetbtn").click();
}

try {
  // ---------- a phone: 390 ----------
  console.log("\nat 390px");
  {
    const page = await cockpit(390, 844);
    await check("the rail is above the work area, the full width, with Inbox, Fleet and Settings on screen", async () => {
      const rail = await rect(page, "#rail"), main = await rect(page, "#main");
      if (rail.width !== 390 || main.width !== 390) throw new Error(`the rail is ${rail.width}px wide and the work area ${main.width}px`);
      if (main.top < rail.bottom) throw new Error(`the work area starts at ${main.top}, inside the rail (ends ${rail.bottom})`);
      await hitAll(page, ["#nav-inbox", "#nav-fleet"]);
      await page.locator("#nav-settings").scrollIntoViewIfNeeded();
      await hitAll(page, ["#nav-settings"]);
    });
    await check("every open box's tab is on screen, a full row tall, inside the window", async () => {
      await page.locator("#tabs").scrollIntoViewIfNeeded();
      await hitAll(page, [...tabs, ...tabs.map(t => `${t} .tx`), "#tabs .tabadd"]);
      for (const t of tabs) {
        const r = await rect(page, t);
        if (r.height < 28) throw new Error(`${t} is ${r.height}px tall`);
        if (r.left < 0 || r.right > 390) throw new Error(`${t} runs from ${r.left} to ${r.right}`);
      }
    });
    await check("on a box, the page does not scroll sideways", async () => {
      const over = await sideways(page);
      if (over > 0) throw new Error(`the page scrolls ${over}px sideways`);
    });
    await check("the box's header has Restart and Settings on screen", async () => {
      await page.locator("#boxhead").scrollIntoViewIfNeeded();
      await hitAll(page, ["#boxrestartbtn", "#boxsetbtn"]);
    });
    await check("its settings open over the box inside the window, with Stop and Delete reachable, and no sideways scroll", async () => {
      await openSettings(page);
      const set = await rect(page, "#boxset");
      if (set.left < 0 || set.right > 390) throw new Error(`the settings run from ${set.left} to ${set.right}`);
      for (const s of ["#bsstop", "#bsdel"]) {
        await page.locator(s).scrollIntoViewIfNeeded();
        await hitAll(page, [s]);
      }
      const over = await sideways(page);
      if (over > 0) throw new Error(`the page scrolls ${over}px sideways`);
      await closeSettings(page);
    });
    await page.evaluate(() => go("inbox"));
    await check("on the Inbox, the page does not scroll sideways and the item is not beside the list", async () => {
      await page.locator("#inboxlist .qrow").first().waitFor();
      if (await page.locator("#inboxdetail").isVisible()) throw new Error("the item is drawn beside a phone-wide list");
      const over = await sideways(page);
      if (over > 0) throw new Error(`the page scrolls ${over}px sideways`);
    });
    await check("an Inbox item opens as a panel over the list, inside the window, its answers on screen", async () => {
      await page.locator("#inboxlist .qrow").first().click();
      await page.locator("#inboxdetail .opt").first().waitFor();
      const how = await page.evaluate(() => getComputedStyle(document.getElementById("inboxdetail")).position);
      if (how !== "absolute") throw new Error(`the item is ${how}, not over the list`);
      const d = await rect(page, "#inboxdetail");
      if (d.left < 0 || d.right > 390) throw new Error(`the panel runs from ${d.left} to ${d.right}`);
      await page.locator("#inboxdetail .opt").first().scrollIntoViewIfNeeded();
      await hitAll(page, ["#inboxdetail .opt"]);
      const over = await sideways(page);
      if (over > 0) throw new Error(`the page scrolls ${over}px sideways with the panel open`);
      await page.keyboard.press("Escape");
      await page.locator("#inboxdetail").waitFor({ state: "hidden" });
    });
    await check("the page raised no errors at 390", () => {
      page.seen.sayBlips();
      if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
    });
    await page.close();
  }

  // ---------- a laptop and a desktop: 1280, 1600 ----------
  for (const [w, h] of [[1280, 800], [1600, 1000]]) {
    console.log(`\nat ${w}px`);
    const page = await cockpit(w, h);
    await check(`the rail is beside the work area, and the tab strip is one row with every tab on screen (${w})`, async () => {
      const rail = await rect(page, "#rail"), main = await rect(page, "#main"), strip = await rect(page, "#tabs");
      if (rail.right !== main.left || main.right !== w) throw new Error(`rail ${JSON.stringify(rail)}, work area ${JSON.stringify(main)}`);
      if (strip.height > 40) throw new Error(`the strip is ${strip.height}px tall: it wrapped`);
      await hitAll(page, [...tabs, ...tabs.map(t => `${t} .tx`), "#tabs .tabadd"]);
    });
    await check(`a box's header has Attach, Restart and Settings on screen, in one row (${w})`, async () => {
      await hitAll(page, ["#boxattachbtn", "#boxrestartbtn", "#boxsetbtn"]);
      const tops = await Promise.all(["#boxattachbtn", "#boxrestartbtn", "#boxsetbtn"].map(async s => (await rect(page, s)).top));
      if (new Set(tops).size !== 1) throw new Error(`the buttons' tops are ${tops}`);
    });
    await check(`its settings have Stop and Delete on screen without a scroll, beside the box (${w})`, async () => {
      await openSettings(page);
      await hitAll(page, ["#bsstop", "#bsdel", "#boxrestartbtn"]);
      const set = await rect(page, "#boxset"), panes = await rect(page, ".bpanes");
      if (set.left < panes.right) throw new Error(`the settings (${set.left}) cover the box (to ${panes.right})`);
      await closeSettings(page);
    });
    await check(`the page does not scroll either way (${w})`, async () => {
      const r = await page.evaluate(() => [document.documentElement.scrollWidth - innerWidth, document.documentElement.scrollHeight - innerHeight]);
      if (r[0] > 0 || r[1] > 0) throw new Error(`it scrolls ${r[0]}px sideways and ${r[1]}px down`);
    });
    await page.evaluate(() => go("inbox"));
    await check(`the Inbox item is beside the list, not over it (${w})`, async () => {
      await page.locator("#inboxdetail .opt").first().waitFor();
      const how = await page.evaluate(() => getComputedStyle(document.getElementById("inboxdetail")).position);
      if (how === "absolute") throw new Error("the item is a panel over the list in a wide window");
      const list = await rect(page, ".ilist"), d = await rect(page, "#inboxdetail");
      if (d.left < list.right) throw new Error(`the item (${d.left}) overlaps the list (to ${list.right})`);
      await hitAll(page, ["#inboxlist .qrow", "#inboxdetail .opt"]);
    });
    await check(`the page raised no errors at ${w}`, () => {
      page.seen.sayBlips();
      if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
    });
    await page.close();
  }
} catch (e) {
  await check("the suite ran to the end", () => { throw e; });
}

const failed = report({ log });
if (failed.length) console.log(`fixture kept for inspection: ${root}`);
await browser.close();
for (const srv of listeners) srv.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

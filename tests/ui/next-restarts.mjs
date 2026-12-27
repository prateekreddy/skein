// "Restart them all" and Archive's question in the cockpit (SKEIN-1428), in a real browser.
//
// The server is real and has no box; the boxes on the old build, what each runs and the run are
// stubbed in the BROWSER, so nothing is restarted. What the run does is `fleet::restarts`' tests and
// what it says is cockpit/test/restarts.test.mjs. What is under test is what the PAGE asks, sends
// and shows, and where.
//
// # What would make each check fail
//
// - rstUpdateHtml not drawn, or its press posting at once: "asks first, naming each box".
// - restarts.js posting other names than those shown, or not drawing the answer: "goes for the boxes
//   it named".
// - `rstTick` not running, or the Inbox's line not drawn: "counts down there and on the Inbox".
// - Restart now sending nothing, or its answer not taken: "Restart now sends the restart".
// - Cancel posting elsewhere, or the line left on the Inbox once the run is over: "Cancel ends it".
// - `pressArchive` archiving without `repoArchiveAsk`: "Archive names the box with work running".
//
//   node tests/ui/next-restarts.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "r".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-next-restarts-ui");
const home = path.join(root, "home");
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.mkdirSync(path.join(root, "fleet"), { recursive: true });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "skein-next-restarts" }));
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "acme", source: "https://github.com/acme/acme.git", store: path.join(home, "repos", "acme", "store", "data"),
  check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({ door, token: API_TOKEN, env: {
  SKEIN_HOME: home, SKEIN_FLEET_ROOT: path.join(root, "fleet"), SKEIN_ATTACH_CMD: "exec cat", SKEIN_SHELL_CMD: "exec cat",
  GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1",
} });
const browser = await chromium.launch();
const page = await (await browser.newContext({ viewport: { width: 1440, height: 900 } })).newPage();
page.setDefaultTimeout(6000);
const seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
await page.route("**/api/repos/*/kinds", r => r.fulfill({ json: { chosen: null, detected: [], unread: null, known: [] } }));

const old = { cover: "older", stale: ["launcher"], repo: "acme", branch: "main" };
await page.route("**/api/boxes", r => r.request().method() === "GET"
  ? r.fulfill({ json: [{ ...old, name: "acme-api", state: "working" }, { ...old, name: "acme-web", state: "waiting" }] }) : r.continue());
await page.route("**/api/restarts/old", r => r.fulfill({ json: { boxes: [
  { name: "acme-api", work: ["a turn"], hears: false }, { name: "acme-web", work: [], hears: true },
] } }));
const posts = [];
// `quiet`: the server stops answering, so what still moves is the page's own count.
let run = null, due = 0, quiet = false, refuseNow = false;
await page.route(/\/api\/restarts(\/now|\/cancel)?$/, r => {
  const q = r.request();
  if (q.method() === "POST") {
    posts.push([new URL(q.url()).pathname, q.postDataJSON()]);
    const over = q.url().endsWith("/cancel");
    if (q.url().endsWith("/now")) {
      if (refuseNow) return r.fulfill({ status: 409, json: { error: "nothing is waiting" } });
      run = { ...run, boxes: run.boxes.map(b => ({ ...b, state: b.state === "waiting" ? "restarting" : b.state })) };
      return r.fulfill({ json: { run } });
    }
    due = Date.now() + 100_000;
    run = { standing: !over, cancelled: over, boxes: [
      over ? { name: "acme-api", state: "cancelled", worked: true } : { name: "acme-api", state: "waiting", worked: true },
      { name: "acme-web", state: "restarted", worked: false },
    ] };
  }
  if (quiet) return r.abort();
  const left = Math.round((due - Date.now()) / 1000);
  return r.fulfill({ json: { run: run && { ...run, boxes: run.boxes.map(b => (b.state === "waiting" ? { ...b, left } : b)) } } });
});
const archives = [];
await page.route("**/api/repos/acme/archive", r => { archives.push(r.request().postDataJSON()); return r.fulfill({ json: { stopped: ["acme-api"], warnings: [] } }); });

const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const text = sel => page.locator(sel).innerText();
const visible = sel => page.locator(sel).isVisible();
const inbox = () => page.locator("#nav-inbox").click();
const update = async () => { await page.evaluate(() => { go("settings"); showSetting("update"); }); };

await streamFromRoutes(page);
// While `quiet` the stream is held as a real one is, open with nothing to say: each reopening of the
// stubbed one draws Update again.
await page.route("**/api/events", async r => { while (quiet) await new Promise(ok => setTimeout(ok, 50)); return r.fallback(); });
await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await text("#railbody")).includes("acme"));

await check("Restart them all asks first, naming each box, what it runs, and which may not hear", async () => {
  await update();
  if (!(await until(() => visible("#updrestartall")))) throw new Error(`no button: ${await text("#update")}`);
  await page.locator("#updrestartall").click();
  if (!(await until(() => visible('#updrestartask [data-rst="go"]')))) throw new Error("nothing was asked");
  if (!(await text("#updrestarttext")).startsWith("This restarts 2 boxes: 1 is idle")) throw new Error(await text("#updrestarttext"));
  const api = await text('#updrestartask [data-box="acme-api"]');
  if (!api.includes("a turn") || !api.includes("may not hear")) throw new Error(`acme-api reads ${JSON.stringify(api)}`);
  if (posts.length) throw new Error("it was sent before it was confirmed");
});
await check("the confirmed press goes for the boxes it named, and the run is shown", async () => {
  await page.locator('#updrestartask [data-rst="go"]').click();
  if (!(await until(() => visible("#updrestarts")))) throw new Error("no run shown");
  if (JSON.stringify(posts) !== JSON.stringify([["/api/restarts", { names: ["acme-api", "acme-web"] }]])) throw new Error(JSON.stringify(posts));
  if (await page.locator("#updrestartall").count()) throw new Error("Restart them all is offered during a run");
});
await check("the time counts down there and at the top of the Inbox", async () => {
  const secs = async sel => { const m = /acme-api in (\d+):(\d\d)/.exec(await text(sel)); return m ? Number(m[1]) * 60 + Number(m[2]) : null; };
  quiet = true;
  await page.waitForTimeout(1500);
  const was = await secs("#updrestarts");
  if (was === null) throw new Error(await text("#updrestarts"));
  const fell = await until(async () => { const now = await secs("#updrestarts"); return now !== null && now < was - 1; });
  quiet = false;
  if (!fell) throw new Error(`it stays at ${was}`);
  await inbox();
  if (!(await until(() => visible("#inboxrestarts")))) throw new Error("the Inbox says nothing");
  if ((await secs("#inboxrestarts")) === null) throw new Error(await text("#inboxrestarts"));
});
await check("Cancel ends it: the Inbox lets it go, and Update says what had restarted", async () => {
  await page.locator('#inboxrestarts [data-rst="cancel"]').click();
  if (!(await until(async () => !(await visible("#inboxrestarts"))))) throw new Error("the Inbox still shows it");
  if (posts.at(-1)[0] !== "/api/restarts/cancel") throw new Error(JSON.stringify(posts.at(-1)));
  await update();
  if (!(await until(async () => (await text("#updrestarts")) === "Cancelled. 1 box had already restarted."))) throw new Error(await text("#updrestarts"));
});
await check("Restart now sends the restart, says a refusal, and then has nothing left to press", async () => {
  await page.locator("#updrestartall").click();
  await page.locator('#updrestartask [data-rst="go"]').click();
  const now = page.locator('#updrestarts [data-rst="now"]');
  await now.waitFor();
  refuseNow = true;
  await now.click();
  if (!(await until(() => visible("#updrestartsno")))) throw new Error("a refusal says nothing");
  if (!(await text("#updrestartsno")).includes("nothing is waiting")) throw new Error(await text("#updrestartsno"));
  if (posts.at(-1)[0] !== "/api/restarts/now") throw new Error(JSON.stringify(posts.at(-1)));
  refuseNow = false;
  await now.click();
  if (!(await until(async () => (await now.count()) === 0))) throw new Error(`still offered: ${await text("#updrestarts")}`);
  if (posts.filter(p => p[0] === "/api/restarts/now").length !== 2) throw new Error(JSON.stringify(posts));
});
await check("Archive names the box with work running, and stops nothing until it is confirmed", async () => {
  await page.evaluate(() => openRepo("acme"));
  await page.locator("#rparchive").click();
  if (!(await until(() => visible("#rparchiveask")))) throw new Error("nothing was asked");
  const says = await text("#rparchiveask");
  if (!says.startsWith("acme-api has work running.") || says.includes("acme-web")) throw new Error(says);
  await page.locator("#rparchivekeep").click();
  if (!(await until(async () => !(await page.locator("#rparchiveask").count())))) throw new Error("Not now left the question up");
  if (archives.length) throw new Error("it was archived before it was confirmed");
  await page.locator("#rparchive").click();
  await page.locator("#rparchivego").click();
  if (!(await until(() => archives.length === 1)) || archives[0].archived !== true) throw new Error(JSON.stringify(archives));
});
await check("the page raised no errors", () => {
  seen.sayBlips();
  if (seen.errors.length) throw new Error(seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) await page.screenshot({ path: path.join(root, "next-restarts-failure.png") }).catch(() => {});
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

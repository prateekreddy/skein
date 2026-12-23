// The two values a browser opens the cockpit with, in a real browser (src/apiauth.rs): a cookie,
// which a browser sends to every port of the host, and the page's key, which stays in the storage
// of the one address it was given at.
//
// One server on 127.0.0.1, and a second plain one on another port that keeps the cookies it is
// sent. Each visitor is a browser context of its own, so nothing one keeps helps another. "In" is
// the rail naming the fixture's repo and no wall; "walled" is the wall on the page.
//
// # How each check was made to fail
//
// - `session_cookie` answering the token (src/apiauth.rs): "another port is sent a cookie that is
//   not the token".
// - `history.replaceState` taken out of noauth.js: "the link leaves no key in the address".
// - `keepKey` taken out: "a reload, a second tab, a bookmark, back and forward all stay in", and the
//   made-up key check.
// - the made-up key written over the kept one at once: "a made-up key in the address does not sign
//   this browser out".
// - `cookie_from_before` answering false, the 401 back on `/api/repos`: "a page open since before
//   there was a key loads itself again and is in".
//
//   node tests/ui/pagekey.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "t".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-pagekey-ui");
const home = path.join(root, "home");
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.mkdirSync(path.join(root, "fleet"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "skein-pagekey-fleet" }));
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "/src/alpha", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });

const { check, results, report } = ledger();
const door = await openDoor();
const server = await startServer({ door, token: API_TOKEN, env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: path.join(root, "fleet") } });
const base = `http://127.0.0.1:${door.port}`;
const link = `${base}/?t=${API_TOKEN}`;

const sent = [];
const other = http.createServer((req, res) => { sent.push(req.headers.cookie || ""); res.end("other"); });
await new Promise(up => other.listen(0, "127.0.0.1", up));

const browser = await chromium.launch();
const visitor = async setup => {
  const ctx = await browser.newContext();
  if (setup) await ctx.addInitScript(setup);
  const page = await ctx.newPage();
  page.setDefaultTimeout(10000);
  return { ctx, page };
};
const isIn = page => page.waitForFunction(() => !document.getElementById("noauth")
  && document.getElementById("railbody")?.innerText.includes("alpha"), null, { timeout: 10000 });
const isWalled = page => page.waitForSelector("#noauth", { state: "visible" });
// How many times a page has loaded, counted while it is left alone for three of the wall's asks.
const loadsWhileLeft = async page => {
  let loads = 0;
  const count = () => { loads++; };
  page.on("load", count);
  const until = await page.evaluate(() => Date.now() + 6500);
  await page.waitForFunction(t => Date.now() > t, until);
  page.off("load", count);
  return loads;
};

try {
  const one = await visitor();
  await check("the link lets the browser in, and leaves no key in the address", async () => {
    await one.page.goto(link);
    await isIn(one.page);
    if (one.page.url() !== `${base}/`) throw new Error(`the address is ${one.page.url()}`);
  });
  await check("the board's stream opens with the key", async () => {
    await one.page.waitForFunction(() => document.getElementById("live")?.classList.contains("on"));
  });
  await check("another port is sent a cookie that is not the token, and holds no key", async () => {
    const tab = await one.ctx.newPage();
    await tab.goto(`http://127.0.0.1:${other.address().port}/`);
    const held = await tab.evaluate(() => localStorage.length);
    await tab.close();
    if (!sent[0]?.includes("skein_api=")) throw new Error(`no cookie arrived, so this shows nothing: ${JSON.stringify(sent)}`);
    if (sent.some(c => c.includes(API_TOKEN))) throw new Error("the token was sent to another server");
    if (held) throw new Error("the key is in the other server's storage too");
  });
  await check("a reload, a second tab, a bookmark, back and forward all stay in", async () => {
    await one.page.reload();
    await isIn(one.page);
    const second = await one.ctx.newPage();
    await second.goto(link);
    await isIn(second);
    await second.goto(`${base}/`);
    await isIn(second);
    await second.goto(`http://127.0.0.1:${other.address().port}/`);
    await second.goBack();
    await isIn(second);
    await second.reload();
    await isIn(second);
    await second.goForward();
    await second.goBack();
    await isIn(second);
    await second.close();
    await one.page.reload();
    await isIn(one.page);
  });
  await check("a made-up key in the address does not sign this browser out", async () => {
    const tab = await one.ctx.newPage();
    await tab.goto(`${base}/#k=${"0".repeat(64)}`);
    await isIn(tab); // walled, then loaded again by the wall's first ask with the kept key
    await tab.close();
    await one.page.reload();
    await isIn(one.page);
  });
  await one.ctx.close();

  const before = await visitor();
  await check("a browser whose cookie is still the token moves over by itself", async () => {
    await before.ctx.addCookies([{ name: "skein_api", value: API_TOKEN, url: base }]);
    await before.page.goto(`${base}/`);
    await isIn(before.page);
    const [cookie] = await before.ctx.cookies(base);
    if (cookie.value === API_TOKEN) throw new Error("the cookie is still the token");
  });
  await check("a page open since before there was a key loads itself again and is in", async () => {
    // That page: no key, and the token in its cookie, put back under a page that is already open.
    await before.page.evaluate(() => { localStorage.clear(); });
    await before.ctx.addCookies([{ name: "skein_api", value: API_TOKEN, url: base }]);
    const again = before.page.waitForEvent("load");
    await before.page.evaluate(() => { fetch("/api/boxes"); });
    await again;
    await isIn(before.page);
  });
  await before.ctx.close();

  const cookieOnly = await visitor();
  await check("a browser that lost its key is walled, told what to do, and let in by the link in another tab", async () => {
    await cookieOnly.page.goto(link);
    await isIn(cookieOnly.page);
    await cookieOnly.page.evaluate(() => localStorage.clear());
    await cookieOnly.page.reload();
    await isWalled(cookieOnly.page);
    const said = await cookieOnly.page.locator("#noauth").innerText();
    for (const w of [`${base}/?t=`, "once at this one, and again if the browser has dropped it"]) {
      if (!said.includes(w)) throw new Error(`the wall does not say ${JSON.stringify(w)}: ${said}`);
    }
    const loads = await loadsWhileLeft(cookieOnly.page);
    if (loads) throw new Error(`the walled page loaded itself ${loads} times`);
    const tab = await cookieOnly.ctx.newPage();
    await tab.goto(link);
    await isIn(cookieOnly.page);
  });
  await cookieOnly.ctx.close();

  const blocked = await visitor(() => {
    for (const does of ["getItem", "setItem"]) Storage.prototype[does] = () => { throw new DOMException("no", "SecurityError"); };
  });
  await check("with storage blocked the tab works and says what a reload will need, and then does not loop", async () => {
    await blocked.page.goto(link);
    await isIn(blocked.page);
    const said = await blocked.page.locator("#notices .notice .ntext").allTextContents();
    if (said.length !== 1 || !said[0].includes("needs the link with the token again")) throw new Error(`the notices are ${JSON.stringify(said)}`);
    await blocked.page.reload();
    await isWalled(blocked.page);
    const loads = await loadsWhileLeft(blocked.page);
    if (loads) throw new Error(`the walled page loaded itself ${loads} times`);
  });
  await blocked.ctx.close();

  await check("a new token walls an open page, and the new link lets it back in", async () => {
    const last = await visitor();
    await last.page.goto(link);
    await isIn(last.page);
    fs.rmSync(path.join(home, "private", "api-token"));
    await last.page.evaluate(() => { fetch("/api/boxes"); });
    await isWalled(last.page);
    const minted = fs.readFileSync(path.join(home, "private", "api-token"), "utf8").trim();
    if (minted === API_TOKEN) throw new Error("the token is the old one");
    const tab = await last.ctx.newPage();
    await tab.goto(`${base}/?t=${minted}`);
    await isIn(tab);
    await isIn(last.page);
    await last.ctx.close();
  });
} catch (e) {
  await check("the page key suite could run at all", () => { throw e; });
}

const failed = report({ log: () => server.log() });
if (failed.length) console.log(`fixture kept for inspection: ${root}`);
await browser.close();
other.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || results.length === 0 || leftRunning.length ? 1 : 0);

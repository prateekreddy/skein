// What a late answer does to a place already on screen (SKEIN-2030), in a real browser against a
// real `skein-server`.
//
// Each place is opened with every answer the page asks for after that moment, and every stream
// event, held back in the page: a `GET` the page sends resolves only when let through, and a
// stream event's handler runs only when let through. The place is drawn from what it already has,
// its scrollers are scrolled half way, and then the held answers are let through one at a time,
// oldest first. After each one the controls that were on screen are looked at again:
//
// - **moved**: the same control (by id, or tag, data attributes and words) is somewhere else on
//   screen;
// - **press lands elsewhere**: a press where it was would now land on another control, or on none;
// - **scroll lost**: a scroller is no longer scrolled where it was.
//
// A control that is gone is not counted: a place that draws a note while it asks and its controls
// once it knows draws controls that were not there to move. What appears below the last control is
// not counted either: nothing was there to press.
//
// What still moves, and why it is left, is `LEFT` below. `SKEIN_STEADY_REPORT=1` prints every
// finding rather than failing on them, and `SKEIN_STEADY_SHOTS=<dir>` keeps a screenshot of each
// place before its answers and, where something moved, after them.
//
// # How each check was made to fail
//
// - next.css's `.psub` rule gone: "Memory holds still …" and "Settings: cost holds still …" at 390
//   (Check again and Refresh pushed onto a row of their own, the cost page's period picker down).
//
// The scroll half has not been seen to fail here: with redraw.js not putting a scroller back
// (`n.scrollTop = top` gone) every check here still passed, because in this fixture no place's
// scroller is drawn again while its answers arrive. next-layout's "Move stays where it was first
// drawn …" is the check that fails on it.
//
//   node tests/ui/next-steady.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "s".repeat(64);
const FLEET = "skein-next-steady";
const BOXES = ["alpha-main", "alpha-spike"];
const REPORT = !!process.env.SKEIN_STEADY_REPORT;

const root = freshFixture(fixtureRoot(), "skein-next-steady");
const home = path.join(root, "home");
const fleet = path.join(root, "f");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "/src/alpha", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
const memory = path.join(root, "store", "alpha", "memory");
fs.mkdirSync(memory, { recursive: true });
fs.writeFileSync(path.join(memory, "MEMORY.md"), "- [gates](gates.md)\n");
fs.writeFileSync(path.join(memory, "gates.md"), "Run the gates.\n".repeat(80));
const listeners = [];
for (const name of BOXES) {
  fs.writeFileSync(path.join(home, "places", `${name}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  fs.mkdirSync(path.join(fleet, name), { recursive: true });
  const srv = net.createServer(c => c.destroy());
  await new Promise(res => srv.listen(path.join(fleet, name, "session.sock"), res));
  listeners.push(srv);
}
const outbox = path.join(fleet, ".skein", "outbox", BOXES[0]);
fs.mkdirSync(outbox, { recursive: true });
for (let i = 1; i <= 3; i++) {
  fs.writeFileSync(path.join(outbox, `q-0000000${i}.json`), JSON.stringify({
    schema: 1, id: `q-0000000${i}`, kind: "question", at: new Date(Date.now() - (20 - i) * 60000).toISOString(),
    body: { question: `Question ${i}: should the enclave tests run against staging or the local stub?`, options: ["Staging", "Local stub"] },
  }));
}

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet, SKEIN_ATTACH_CMD: "exec cat", SKEIN_SHELL_CMD: "exec cat" },
});
const base = `http://127.0.0.1:${door.port}`;
const browser = await chromium.launch();
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

// The page's side: answers and stream events held while `__hold` is set, the controls on screen,
// and the scrollers. Installed before the page's own scripts, so its `fetch` and `EventSource` are
// these from the start.
const IN_PAGE = () => {
  window.__hold = false;
  window.__held = [];
  const realFetch = window.fetch.bind(window);
  window.fetch = (input, init) => {
    const answer = realFetch(input, init);
    const method = ((init && init.method) || (input && input.method) || "GET").toUpperCase();
    if (!window.__hold || method !== "GET") return answer;
    const url = String(typeof input === "string" ? input : input.url).replace(location.origin, "").split("?")[0];
    return new Promise((resolve, reject) => window.__held.push({ what: `GET ${url}`, go: () => answer.then(resolve, reject) }));
  };
  const add = EventSource.prototype.addEventListener;
  EventSource.prototype.addEventListener = function (type, fn, ...rest) {
    return add.call(this, type, function (e) {
      if (window.__hold) window.__held.push({ what: `stream ${type}`, go: () => fn.call(this, e) });
      else fn.call(this, e);
    }, ...rest);
  };
  const CONTROL = "button, input, select, textarea, a[href], [role=switch], [role=tab]";
  const keyOf = e => {
    if (e.id) return `#${e.id}`;
    const data = [...e.attributes].filter(a => a.name.startsWith("data-")).map(a => `${a.name}=${a.value}`).sort().join(",");
    return `${e.tagName.toLowerCase()}[${data}]${(e.textContent || e.value || "").trim().slice(0, 24)}`;
  };
  const onScreen = r => r.width > 0 && r.height > 0 && r.bottom > 0 && r.right > 0 && r.top < innerHeight && r.left < innerWidth;
  const pathOf = n => { const p = []; for (; n && n !== document.body; n = n.parentElement) p.unshift(`${[...n.parentElement.children].indexOf(n)}${n.tagName}.${n.className}`); return p.join("/"); };
  window.__controls = () => {
    const seen = new Map();
    const out = [];
    for (const e of document.querySelectorAll(CONTROL)) {
      const r = e.getBoundingClientRect();
      if (!onScreen(r) || getComputedStyle(e).visibility === "hidden") continue;
      const k = keyOf(e);
      const n = seen.get(k) || 0;
      seen.set(k, n + 1);
      out.push({ key: n ? `${k}~${n}` : k, x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height) });
    }
    return out;
  };
  window.__at = (x, y) => {
    const hit = document.elementFromPoint(x, y);
    const c = hit && hit.closest(CONTROL);
    if (!c) return "";
    const all = [...document.querySelectorAll(CONTROL)].filter(e => keyOf(e) === keyOf(c));
    const n = all.indexOf(c);
    return n > 0 ? `${keyOf(c)}~${n}` : keyOf(c);
  };
  window.__scrollers = () => [...document.querySelectorAll("*")]
    .filter(e => e.scrollHeight > e.clientHeight + 20 && /(auto|scroll)/.test(getComputedStyle(e).overflowY) && e.getBoundingClientRect().height > 0)
    .map(e => ({ path: pathOf(e), name: e.id ? `#${e.id}` : `.${String(e.className).split(" ")[0]}`, top: Math.round(e.scrollTop), el: e }));
  window.__scrollHalf = () => { for (const s of window.__scrollers()) s.el.scrollTop = (s.el.scrollHeight - s.el.clientHeight) / 2; };
  window.__scrollTops = () => window.__scrollers().map(({ path, name, top }) => ({ path, name, top }));
};

async function cockpit(w, h) {
  const page = await browser.newPage({ viewport: { width: w, height: h } });
  page.setDefaultTimeout(8000);
  page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
  await page.addInitScript(IN_PAGE);
  await page.route("**/api/boxes/*/settings", route => {
    const name = decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]);
    route.fulfill(json({
      name, repo: "alpha", connection: "", has_tracking_override: false, own_git_name: "", own_git_email: "",
      privileged: false, exposure: "covered", own_disk: "", effective_connection: "", effective_git_name: "A Dev",
      effective_git_email: "dev@example.com", effective_disk_mb: 10240, wired: false, agent: "claude", repo_connection: "",
    }));
  });
  const part = (bytes, size) => ({ bytes, size });
  await page.route("**/api/repos/alpha/move-plan", route => route.fulfill(json({
    id: "alpha", boxes: BOXES.map(key => ({ key, bytes: 1288490188, size: "1.2 GB" })), boxes_total: part(2576980376, "2.4 GB"),
    shared: part(524288000, "500 MB"), memories: part(204800, "200 KB"), caches: part(2147483648, "2 GB"),
    total: part(3101000000, "2.9 GB"), total_with_caches: part(5248483648, "4.9 GB"), free: part(53687091200, "50 GB"),
    never_sent: "Never sent: tokens and logins.", not_moved: "Not moved: Docker's volumes.",
  })));
  await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page.waitForFunction(n => Array.isArray(NX.boxes) && NX.boxes.length >= n, BOXES.length, { timeout: 15000 });
  await page.waitForTimeout(1500);
  return page;
}

const settle = page => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));

/** Opens a place with everything after the opening held, then lets each held answer through and
 *  says what moved. `open` runs in the test, `ready` is a selector drawn when the place is up. */
async function watch(page, { open, ready, shots = "", allow = 0 }) {
  // What was asked before this place: let through and no longer held.
  await page.evaluate(() => { window.__hold = true; });
  await open();
  // What the place needs before it has anything to press is let through first, oldest first, and
  // not watched: until `ready` is drawn there was nothing there to move.
  for (let n = 0; n < 40 && !(await page.locator(ready).count()); n++) {
    await page.evaluate(() => { const h = window.__held.shift(); if (h) h.go(); });
    await page.waitForTimeout(60);
  }
  await page.locator(ready).first().waitFor({ timeout: 8000 });
  await page.evaluate(() => window.__scrollHalf());
  await settle(page);
  // Only what a press would reach now: a control under a dialog's backdrop is not one.
  const before = await page.evaluate(() => window.__controls().filter(c => window.__at(c.x + c.w / 2, c.y + c.h / 2) === c.key));
  if (shots) await page.screenshot({ path: `${shots}-before.png` });
  const scrolls = await page.evaluate(() => window.__scrollTops());
  const found = [];
  const said = new Set();
  const say = s => { if (!said.has(s)) { said.add(s); found.push(s); } };
  const started = Date.now();
  for (let n = 0; n < 60 && Date.now() - started < 12000; n++) {
    const what = await page.evaluate(() => { const h = window.__held.shift(); if (!h) return ""; h.go(); return h.what; });
    if (!what) {
      // Nothing held now: one more look for what a timer or an answer asks next, then done.
      await page.waitForTimeout(150);
      if (!(await page.evaluate(() => window.__held.length))) break;
      continue;
    }
    await page.waitForTimeout(60);
    await settle(page);
    const now = new Map((await page.evaluate(() => window.__controls())).map(c => [c.key, c]));
    for (const b of before) {
      const c = now.get(b.key);
      const far = c ? Math.max(Math.abs(c.x - b.x), Math.abs(c.y - b.y)) : 0;
      if (far > Math.max(1, allow)) say(`${what}: ${b.key} moved ${c.x - b.x},${c.y - b.y}`);
      const at = await page.evaluate(([x, y]) => window.__at(x, y), [b.x + b.w / 2, b.y + b.h / 2]);
      if (c && at !== b.key && (far <= 1 || far > allow)) say(`${what}: a press on ${b.key} lands on ${at || "nothing"}`);
    }
    const tops = new Map((await page.evaluate(() => window.__scrollTops())).map(s => [s.path, s]));
    for (const s of scrolls) {
      const t = tops.get(s.path);
      if (t && Math.abs(t.top - s.top) > 1) say(`${what}: ${s.name} scrolled from ${s.top} to ${t.top}`);
    }
  }
  await page.evaluate(() => { window.__hold = false; for (const h of window.__held.splice(0)) h.go(); });
  if (shots && found.length) await page.screenshot({ path: `${shots}-after.png` });
  return found;
}

// Each place is opened the way the page's own controls open it, called directly: how a person
// reaches a place at each width is next-layout's, and this is about what happens once it is open.
const PLACES = [
  ["Fleet", { open: p => p.evaluate(() => go("fleet")), ready: "#fleetlist .fpage" }],
  ["a box's page", { open: p => p.evaluate(n => { openBox(n); }, BOXES[0]), ready: "#boxsetbtn" }],
  ["a box's settings", { open: p => p.locator("#boxsetbtn").click(), ready: "#bsstop" }],
  ["the Inbox", { open: p => p.evaluate(() => go("inbox")), ready: "#inboxlist .qrow" }],
  ["an Inbox item", { open: p => p.locator("#inboxlist .qrow").nth(1).click(), ready: "#inboxreply" }],
  ["the repo page", { open: p => p.evaluate(() => { RP.id = ""; openRepo("alpha"); }), ready: "#rpmove" }],
  ["Remove", { open: p => p.locator("#rprm").click(), ready: "#rptyped" }],
  ["Move", { open: async p => { await p.keyboard.press("Escape"); await p.locator("#rpmove").click(); }, ready: "#rpmovebox .mvcard" }],
  ["Add a repo", { open: async p => { await p.keyboard.press("Escape"); await p.evaluate(() => { openAddRepo(); }); }, ready: "#addrepo .rpcard" }],
  ["Memory", { open: async p => { await p.keyboard.press("Escape"); await p.evaluate(() => { openMemories("alpha"); }); }, ready: "#mempage .phead" }],
  ...["cost", "identities", "update", "fleet", "machines", "tracking", "import", "keys"].map(k => [`Settings: ${k}`, {
    open: p => p.evaluate(k => { go("settings"); showSetting(k); }, k),
    ready: ".setpage .setbody:not([hidden])",
  }]),
];

// What is left moving, each with how far it may and why. Anything past that, or anywhere else, fails.
const LEFT = [
  // The move dialog draws its rows while the repo is measured (repo-move.js), but in a window this
  // narrow the measured sizes and the paired machines' line wrap onto more lines than the stand-ins
  // did: its checkboxes move down up to 34px, and Cancel and Move up to 50px, once, when the
  // measurement arrives. Keeping Cancel and Move still would take a footer that stays at the bottom
  // of the screen, which is the owner's to choose.
  { width: 390, place: "Move", upTo: 60 },
];

const all = [];
for (const [w, h] of [[1280, 800], [820, 1000], [390, 844]]) {
  console.log(`\nat ${w}px`);
  const page = await cockpit(w, h);
  for (const [name, how] of PLACES) {
    let found;
    try {
      const shots = process.env.SKEIN_STEADY_SHOTS ? path.join(process.env.SKEIN_STEADY_SHOTS, `${w}-${name.replace(/\W+/g, "_")}`) : "";
      const left = LEFT.find(l => l.width === w && l.place === name);
      found = await watch(page, { open: () => how.open(page), ready: how.ready, shots, allow: left ? left.upTo : 0 });
    } catch (e) {
      found = [`could not be opened: ${e.message.split("\n")[0]}`];
      await page.evaluate(() => { window.__hold = false; for (const h of window.__held.splice(0)) h.go(); }).catch(() => {});
    }
    for (const f of found) all.push(`${w} ${name}: ${f}`);
    if (REPORT) { console.log(`  ${name}: ${found.length ? "" : "steady"}`); for (const f of found) console.log(`    ${f}`); continue; }
    await check(`${name} holds still while its answers arrive (${w})`, () => {
      if (found.length) throw new Error(found.slice(0, 6).join("; ") + (found.length > 6 ? `; and ${found.length - 6} more` : ""));
    });
  }
  await check(`the page raised no errors (${w})`, () => {
    page.seen.sayBlips();
    if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
  });
  await page.close();
}

const failed = report({ log });
await closeBrowser(browser);
for (const l of listeners) l.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

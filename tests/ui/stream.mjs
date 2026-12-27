// Does the page draw from the event stream itself, and ask for nothing on a timer while it does?
//
// The stream carries the board and the Inbox, the rail's gauges and the loops skein runs, and names
// a route whose answer changed (`stale`), so the page asks that one route. What is held here is the
// page's half (`follow`, `takeBoxes`, `takeQueue`, `takeGauges`, `takeReconcilers` and `NX_STALE` in
// src/web/next/boot.js; `boardAfter` and `streamRetryIn` in cockpit/src/stream.mjs):
//
// - a `snapshot` and a `changed` redraw the board from what they carry, with no read; a row the
//   change did not carry keeps ageing, and a `changed` with no board to apply it to asks for one;
// - a `queue` redraws the Inbox from what it carries; its headline, the tab title and the palette's
//   Inbox are the standing it carries, never a count of its rows (`ibHeadline`, SKEIN-1961;
//   `palCommands`, SKEIN-1943);
// - a `gauges` redraws the rail's gauges, and a `reconcilers` the Fleet page's list of the loops
//   skein runs, each in its own words;
// - a `stale` asks the route it names and nothing else, a route the page does not show nothing, and
//   `/api/mailbox` only while its reader is open;
// - the heartbeat asks for nothing, nor does a minute of the clock; `behind` asks everything the
//   stream would have said;
// - the pip says live on open and reconnecting on an error, and the stream is opened again on a
//   backoff that an open resets;
// - a stream opened again after an error asks each `NX_STALE` route once, since a `stale` sent
//   while it was down is not sent again; a retry that failed asks none (`nxStreamLost`, SKEIN-1945);
// - a dialog waiting on an act (repo-add.js's `arActEnded`, `nxStaleWait`; SKEIN-1938) asks its act
//   when the stream names it, on `behind` and on an open after a drop, never on a timer.
//
// `pty-freed` reopening a terminal refused for the cap is recovery.mjs's, against a real cap.
//
// Driven: the real page from a real server, through a front that passes every request to that
// server except `/api/events`, which the test holds open and writes to — a real stream into the
// page's real EventSource, dropped and refused as the test says. Every read is the browser's own
// request, and a minute of the clock is `page.clock`'s.
//
// # How each check is made to fail
//
// - the `changed` listener put back to `loadBoxes`: "a change is drawn from what it carries".
// - the `queue` listener calling `loadQueue()`: "the Inbox is drawn from the event, with no read,
//   and says the standing it carries".
// - `ibHeadline` counting `NX.queue`: "the headline is calm when the standing is, over a quiet box's
//   row"; `palCommands` counting it: "the palette's Inbox says the standing, not the rows".
// - the `gauges` listener left out of `follow`: "the gauges are drawn from the event".
// - the `reconcilers` listener left out: "the loops skein runs are drawn from the event, each with
//   how its last pass went in its own words".
// - the `/api/mailbox` entry gone from `NX_STALE`: "a stale mailbox is read again while its reader
//   is open"; reading whether or not it is open: "… and not while it is closed".
// - `loadBoxes` taking its answer without `boardOver`, or without the ticket: "a list asked for before
//   a change and answered after it leaves the change standing".
// - `boardAfter` not ageing a held row: "a row the change did not carry keeps ageing".
// - `loadMachine` left out of `behind`: "ticks missed: everything the stream carries or names is
//   asked again".
// - `onopen` not resetting `nxFollowTries`: "an open stream starts the backoff over".
// - `onerror` not setting `nxStreamLost`: "an error says reconnecting, and the stream is opened
//   again after a second, asking each route it names once", and "a retry that fails asks none of
//   them, and a second failure in a row waits longer".
// - `sayLost` not called, or `#lost` inside the rail (off screen on a phone): "it says so with the
//   time, at every width, and calls neither a box nor a repo gone"; the header and `loadRepoPage`
//   as they were before SKEIN-2084 fail it at their own lines.
// - `follow`'s `onerror` not asking for the boxes and the Inbox, or either page drawing "Reading…" over
//   the reason: "a first read that fails says why in the server's words, and Try again reads it".
// - the routes asked in `onerror` rather than at the open: "a retry that fails asks none of them, and
//   a second failure in a row waits longer".
//
// - `tabDotOf` or `renderBoxHead` drawing "stop" for a box in no list, `fleetSummary` counting an
//   unread list, or `renderFleet` listing jobs of boxes it has not read: "before the boxes are read,
//   none is called stopped, missing or absent".
// - `/api/repos` gone from `NX_STALE`: "a repo list that moved is read again" and "a repo added
//   elsewhere is listed, and New box offers it, with no reload"; `readJson` not
//   calling `missedWhileStarting`: "what a starting skein refused is asked again, with no reload".
// - `takeBoxes` not calling `askRepoLosses` on the first list, or `renderRepo` counting an unread one:
//   "a repo's page opened before the boxes are read asks what they would lose once they are".
// - `FL.machineAsked` left set after a refusal: "a machine's name that could not be read is asked for
//   again when Fleet is next opened".
//
//   node tests/ui/stream.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "s".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-stream-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({ door, token: API_TOKEN, env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet } });

// The front. `opens` is when each `/api/events` was asked for and whether it was let open; `refuse`
// is how many of the next ones get a 503.
// `away` is a server that has gone: every connection is cut.
const stream = { conns: [], opens: [], refuse: 0, away: false };
const front = http.createServer((req, res) => {
  if (stream.away) { req.socket.destroy(); return; }
  if (new URL(req.url, "http://127.0.0.1").pathname === "/api/events") {
    if (stream.refuse > 0) {
      stream.refuse--;
      stream.opens.push({ at: Date.now(), ok: false });
      res.writeHead(503, { "content-type": "text/plain" });
      res.end("refused by the test");
      return;
    }
    stream.opens.push({ at: Date.now(), ok: true });
    res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
    res.write(": open\n\n");
    stream.conns.push(res);
    return;
  }
  const up = http.request({ host: "127.0.0.1", port: door.port, method: req.method, path: req.url,
    headers: { ...req.headers, host: `127.0.0.1:${door.port}` } }, r => { res.writeHead(r.statusCode, r.headers); r.pipe(res); });
  up.on("error", () => { if (!res.headersSent) res.writeHead(502); res.end(); });
  req.pipe(up);
});
await new Promise(res => front.listen(0, "127.0.0.1", res));
const base = `http://127.0.0.1:${front.address().port}`;
// Write one event to the newest stream, as the server's producer does.
const send = (name, data) => stream.conns.at(-1).write(`event: ${name}\ndata: ${data === undefined ? "" : JSON.stringify(data)}\n\n`);
// End the newest stream, as a server that went away does.
const drop = () => stream.conns.at(-1).end();

const browser = await chromium.launch();
const pages = [];
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
async function opened({ boxesRefused = false } = {}) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(6000);
  page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
  // Every read of an /api route the page makes, in order, but the stream's own.
  page.reads = [];
  page.on("request", r => {
    const u = new URL(r.url());
    if (u.pathname.startsWith("/api/") && u.pathname !== "/api/events") page.reads.push(`${r.method()} ${u.pathname}`);
  });
  if (boxesRefused) await page.route("**/api/boxes", route => route.fulfill({ status: 503, body: "" }));
  await page.clock.install();
  const opens = stream.opens.length;
  await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  if (!(await until(page, async () => stream.opens.length > opens && (await page.locator("#livetext").innerText()) === "live"))) throw new Error("the page never opened its stream");
  await page.waitForLoadState("networkidle").catch(() => {});
  pages.push(page);
  return page;
}
const until = async (page, f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
// The reads since `mark`, of the routes named, or every one.
const readsSince = (page, mark, routes) => page.reads.slice(mark).filter(r => !routes || routes.some(x => r === `GET ${x}`));
const counted = (page, mark, route) => readsSince(page, mark, [route]).length;
const STREAMED = ["/api/boxes", "/api/queue", "/api/fleet/resources", "/api/fleet/claude-limits", "/api/reconcilers"];
const box = (name, state, age) => ({ name, state, age_secs: age, repo: "" });

console.log("\nthe board, from the stream");
const page = await opened();
const board = () => page.evaluate(() => NX.boxes.map(b => `${b.name}:${b.state}`));   // state.js
let mark = page.reads.length;
await check("before the boxes are read, none is called stopped, missing or absent", async () => {
  const said = await page.evaluate(() => {
    NX.tabs.push("a");
    NX.jobs = { jobs: [{ box: "a", id: "1", repo: "", state: "granted", cores: 1, short: "make" }] };
    go("fleet");
    renderAll();
    const seen = { fleet: document.getElementById("place-fleet").innerText, sub: document.getElementById("fleetsub").textContent,
      tab: document.querySelector('[data-tab="a"] .dot').className };
    go("box", "a");
    seen.head = document.querySelector("#boxhead .dot").className;
    closeBox("a");
    NX.jobs = null;
    go("inbox");
    return seen;
  });
  if (!said.fleet.includes("Reading the fleet…")) throw new Error(`Fleet says ${said.fleet}`);
  if (/not one of this machine|No boxes/.test(said.fleet) || /\bbox/.test(said.sub)) throw new Error(`Fleet says ${JSON.stringify(said)}`);
  if (said.tab !== "dot quiet" || said.head !== "dot quiet") throw new Error(`the dots: ${JSON.stringify(said)}`);
});
mark = page.reads.length;
await check("a snapshot is drawn from what it carries, without the visiting box, with no read", async () => {
  send("snapshot", { event: "snapshot", boxes: [box("a", "live", 5), box("b", "live", 50), box("visiting-v", "live", 1)] });
  if (!(await until(page, async () => JSON.stringify(await board()) === JSON.stringify(["a:live", "b:live"])))) throw new Error(`board: ${JSON.stringify(await board())}`);
  await page.evaluate(() => { window.SNAP_AT = NX.boxesAt; });
  if (readsSince(page, mark, STREAMED).length) throw new Error(`it read ${readsSince(page, mark, STREAMED)}`);
});
await check("a change is drawn from what it carries", async () => {
  await page.clock.runFor(10_000);
  send("changed", { event: "changed", boxes: [box("a", "waiting", 0), box("c", "live", 2)], gone: ["visiting-v"] });
  const want = ["a:waiting", "b:live", "c:live"];
  if (!(await until(page, async () => JSON.stringify(await board()) === JSON.stringify(want)))) throw new Error(`board: ${JSON.stringify(await board())}`);
  if (readsSince(page, mark, STREAMED).length) throw new Error(`it read ${readsSince(page, mark, STREAMED)}`);
});
await check("a row the change did not carry keeps ageing", async () => {
  // 50 when the snapshot came, and as many seconds on as the page's clock moved before the change.
  const { age, want } = await page.evaluate(() => ({ age: NX.boxes.find(b => b.name === "b").age_secs, want: 50 + (NX.boxesAt - SNAP_AT) / 1000 }));
  if (!(want >= 60) || Math.abs(age - want) > 0.01) throw new Error(`b's age is ${age}, want ${want}`);
});
await check("a list asked for before a change and answered after it leaves the change standing", async () => {
  // The answer is what the server had when it was asked: a down, and b moved with no change sent.
  const asked = [];
  await page.route("**/api/boxes", route => { asked.push(route); });
  try {
    await page.evaluate(() => { loadBoxes(); });   // boot.js
    if (!(await until(page, async () => asked.length === 1))) throw new Error("the list was not asked for");
    send("changed", { event: "changed", boxes: [box("a", "live", 0)], gone: ["c"] });
    if (!(await until(page, async () => (await board()).includes("a:live")))) throw new Error(`board: ${JSON.stringify(await board())}`);
    await asked[0].fulfill(json([box("a", "stale", 9), box("b", "waiting", 1), box("c", "live", 3)]));
    if (!(await until(page, async () => (await board()).includes("b:waiting")))) throw new Error(`the answer was not drawn: ${JSON.stringify(await board())}`);
    if (JSON.stringify(await board()) !== JSON.stringify(["a:live", "b:waiting"])) throw new Error(`board: ${JSON.stringify(await board())}`);
    // And an answer older than one already drawn changes nothing.
    await page.evaluate(() => { loadBoxes(); });
    await until(page, async () => asked.length === 2);
    await page.evaluate(() => { loadBoxes(); });
    if (!(await until(page, async () => asked.length === 3))) throw new Error("the list was not asked for again");
    await asked[2].fulfill(json([box("a", "live", 0), box("b", "live", 0)]));
    if (!(await until(page, async () => (await board()).includes("b:live")))) throw new Error(`board: ${JSON.stringify(await board())}`);
    await asked[1].fulfill(json([box("a", "stale", 0), box("b", "stale", 0)]));
    await page.waitForTimeout(300);
    if (JSON.stringify(await board()) !== JSON.stringify(["a:live", "b:live"])) throw new Error(`the older answer was drawn: ${JSON.stringify(await board())}`);
  } finally { await page.unroute("**/api/boxes"); }
});

console.log("\nthe Inbox, from the stream");
const asking = { source: "box", need: "you", name: "a", state: "needs-input", headline: "Bash: git push", repo: "" };
const over = { source: "box", need: "quiet", name: "q", state: "ended", headline: "", repo: "" };
const turnEnded = { source: "box", need: "your-attention", name: "t", state: "waiting", headline: "", repo: "" };
const working = { source: "box", need: "machine", name: "w", state: "working", headline: "", repo: "" };
const headline = async () => [await page.locator("#inboxsub").innerText(), await page.title()];
const palInbox = async () => {
  await page.keyboard.press("Control+k");
  if (!(await until(page, async () => page.locator("#pal.open").isVisible()))) throw new Error("the palette did not open");
  const meta = await page.locator(".pal-item", { has: page.locator(".lbl", { hasText: /^Inbox$/ }) }).locator(".meta").innerText();
  await page.keyboard.press("Escape");
  return meta;
};
await check("the Inbox is drawn from the event, with no read, and says the standing it carries", async () => {
  await page.locator("#nav-inbox").click();
  mark = page.reads.length;
  send("queue", { event: "queue", standing: { standing: "needs-you", rows: 1 }, waiting: [asking, over] });
  if (!(await until(page, async () => JSON.stringify(await headline()) === JSON.stringify(["1 needs you", "(1) skein"])))) throw new Error(`headline: ${JSON.stringify(await headline())}`);
  if (counted(page, mark, "/api/queue")) throw new Error("it read /api/queue");
});
await check("the headline is calm when the standing is, over a quiet box's row", async () => {
  send("queue", { event: "queue", standing: { standing: "calm" }, waiting: [over] });
  if (!(await until(page, async () => JSON.stringify(await headline()) === JSON.stringify(["nothing waiting", "skein"])))) throw new Error(`headline: ${JSON.stringify(await headline())}`);
});
await check("the palette's Inbox says the standing, not the rows", async () => {
  send("queue", { event: "queue", standing: { standing: "calm" }, waiting: [turnEnded, working, over] });
  await page.waitForTimeout(300);
  const calm = await palInbox();
  send("queue", { event: "queue", standing: { standing: "needs-you", rows: 1 }, waiting: [asking, turnEnded, working] });
  await page.waitForTimeout(300);
  const one = await palInbox();
  if (calm !== "nothing waiting" || one !== "1 needs you") throw new Error(`the palette said ${JSON.stringify([calm, one])}`);
});

console.log("\nthe gauges and the loops");
const gauge = key => page.locator("#gauges .gauge", { has: page.locator(".gk", { hasText: new RegExp(`^${key}$`) }) }).locator(".gv").innerText();
await check("the gauges are drawn from the event", async () => {
  mark = page.reads.length;
  send("gauges", { event: "gauges", resources: { cpus: 8, cpu_busy: 2.5, mem_total: 16384, mem_used: 4096 }, limits: null });
  if (!(await until(page, async () => (await gauge("Mem")) === "4.0/16.0 GB"))) throw new Error(`Mem: ${await gauge("Mem")}`);
  send("gauges", { event: "gauges", resources: null, limits: null });
  if (!(await until(page, async () => (await gauge("Mem")) === "no reading"))) throw new Error(`a sandbox that stopped answering: Mem ${await gauge("Mem")}`);
  if (readsSince(page, mark, STREAMED).length) throw new Error(`it read ${readsSince(page, mark, STREAMED)}`);
});
await check("the loops skein runs are drawn from the event, each with how its last pass went in its own words", async () => {
  await page.locator("#nav-fleet").click();
  mark = page.reads.length;
  const ended = new Date(Date.now() - 5 * 60e3).toISOString();
  send("reconcilers", { event: "reconcilers", reconcilers: [
    { name: "logins", keeps: "a login everywhere", last: "ok", last_ended: ended },
    { name: "pairs", keeps: "granted", last: "failed", failures: 2, error: "no <token>", last_ended: ended },
  ] });
  const rows = page.locator("[data-reconciler]");
  if (!(await until(page, async () => (await rows.count()) === 2))) throw new Error(`${await rows.count()} loops drawn`);
  const said = await page.locator('[data-reconciler="pairs"]').innerText();
  if (!said.includes("failed (2 times in a row): no <token>") || !said.includes("last ran")) throw new Error(`pairs says: ${said}`);
  if (!(await page.locator('[data-reconciler="logins"]').innerText()).includes("a login everywhere")) throw new Error("logins does not say what it keeps");
  send("reconcilers", { event: "reconcilers", reconcilers: [] });
  if (!(await until(page, async () => (await rows.count()) === 0))) throw new Error("the loops stayed after none were sent");
  if (counted(page, mark, "/api/reconcilers")) throw new Error("it read /api/reconcilers");
});

console.log("\nwhat a stale route asks");
// Off Fleet, which asks the jobs on a timer of its own while it is on screen (fleet.js's `loadFleet`).
await page.locator("#nav-inbox").click();
await check("a stale mailbox is read again while its reader is open", async () => {
  await page.keyboard.press("Control+k");
  await page.keyboard.type("Read the mailbox");
  await page.keyboard.press("Enter");
  if (!(await until(page, async () => page.locator("#mailbox [role=dialog]").isVisible()))) throw new Error("the mailbox reader did not open");
  await page.waitForLoadState("networkidle").catch(() => {});
  mark = page.reads.length;
  send("stale", { event: "stale", route: "/api/mailbox" });
  if (!(await until(page, async () => counted(page, mark, "/api/mailbox") === 1))) throw new Error(`read ${counted(page, mark, "/api/mailbox")} times`);
});
await check("… and not while it is closed", async () => {
  await page.keyboard.press("Escape");
  if (!(await until(page, async () => !(await page.locator("#mailbox [role=dialog]").isVisible())))) throw new Error("the reader stayed open");
  mark = page.reads.length;
  send("stale", { event: "stale", route: "/api/mailbox" });
  await page.waitForTimeout(800);
  if (counted(page, mark, "/api/mailbox")) throw new Error("the mailbox was read with its reader closed");
});
await check("a stale route is asked again, and only a route the page shows", async () => {
  mark = page.reads.length;
  send("stale", { event: "stale", route: "/api/fleet/jobs" });
  send("stale", { event: "stale", route: "/api/nothing-shown" });
  if (!(await until(page, async () => counted(page, mark, "/api/fleet/jobs") === 1))) throw new Error("the jobs were not read");
  await page.waitForTimeout(500);
  const rest = readsSince(page, mark).filter(r => r !== "GET /api/fleet/jobs");
  if (rest.length) throw new Error(`it also read ${rest}`);
});
await check("a repo list that moved is read again", async () => {
  mark = page.reads.length;
  send("stale", { event: "stale", route: "/api/repos" });
  if (!(await until(page, async () => counted(page, mark, "/api/repos") === 1))) throw new Error("the repos were not read");
});
await check("a repo added elsewhere is listed, and New box offers it, with no reload", async () => {
  await page.route("**/api/repos", route => route.fulfill(json([{ id: "notes" }, { id: "papers" }])));
  try {
    send("stale", { event: "stale", route: "/api/repos" });
    if (!(await until(page, async () => (await page.locator("#railbody").innerText()).includes("notes")))) throw new Error("the rail does not list it");
    await page.evaluate(() => openPalette("new-box"));   // palette.js
    if (!(await until(page, async () => /notes/.test(await page.locator("#pal").innerText())))) throw new Error("New box does not offer it");
    await page.keyboard.press("Escape");
  } finally { await page.unroute("**/api/repos"); }
});
const conns = stream.conns.length;
const early = await browser.newPage();
await check("what a starting skein refused is asked again, with no reload", async () => {
  let refused = 0;
  await early.route("**/api/repos", route => (refused++ ? route.fulfill(json([{ id: "late-repo" }]))
    : route.fulfill({ status: 503, contentType: "application/json", body: JSON.stringify({ error: "skein is starting.", starting: true }) })));
  await early.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  const listed = await until(early, async () => (await early.locator("#railbody").innerText()).includes("late-repo"));
  if (!listed) throw new Error(`the repos were asked for ${refused} time(s) and are not listed`);
});
await check("a repo's page opened before the boxes are read asks what they would lose once they are", async () => {
  const asked = [];
  await early.route("**/api/boxes/*/unpushed", route => { asked.push(new URL(route.request().url()).pathname); route.fulfill(json({ known: true, commits: 0 })); });
  await early.evaluate(async () => { openRepo("late-repo"); await loadRepoPage("late-repo"); });   // repo.js, opened and read
  if (!(await until(early, () => early.evaluate(() => !!RP.rec && !NX.boxesAt)))) throw new Error("the repo's page is not open before the list");
  const says = await early.locator("#place-repo").innerText();
  if (/\b0 boxes/.test(says)) throw new Error(`it says ${says}`);
  send("snapshot", { event: "snapshot", boxes: [{ ...box("late", "live", 1), repo: "late-repo" }] });
  if (!(await until(early, async () => asked.length > 0))) throw new Error("no box was asked what it would lose");
});
await check("a machine's name that could not be read is asked for again when Fleet is next opened", async () => {
  let asks = 0;
  await early.route("**/api/fleet/machine", route => { asks++; route.fulfill({ status: 503, contentType: "application/json", body: "{}" }); });
  for (const want of [1, 2]) {
    await early.evaluate(() => { go("inbox"); go("fleet"); });
    if (!(await until(early, async () => asks >= want))) throw new Error(`asked ${asks} time(s), opened ${want}`);
    await early.waitForTimeout(200);
  }
});
await early.close();
stream.conns.length = conns;   // `send` writes to the newest, which is the first page's again
await check("the heartbeat asks for nothing, nor does a minute of the clock", async () => {
  await page.waitForLoadState("networkidle").catch(() => {});
  mark = page.reads.length;
  for (let i = 0; i < 6; i++) send("alive");
  await page.clock.runFor(60_000);
  await page.waitForTimeout(800);
  const asked = readsSince(page, mark, [...STREAMED, "/api/fleet/jobs", "/api/mailbox", "/api/update"]);
  if (asked.length) throw new Error(`it read ${asked}`);
});
await check("ticks missed: everything the stream carries or names is asked again", async () => {
  mark = page.reads.length;
  send("behind");
  const want = [...STREAMED, "/api/fleet/jobs"];
  if (!(await until(page, async () => want.every(r => counted(page, mark, r) >= 1)))) {
    throw new Error(`asked: ${readsSince(page, mark)}; not: ${want.filter(r => !counted(page, mark, r))}`);
  }
});

console.log("\na dialog waiting on an act");
const acts = { asks: [], state: "running" };
await page.route("**/api/acts/*", route => {
  acts.asks.push(new URL(route.request().url()).pathname);
  route.fulfill(json(acts.state === "ended" ? { id: "x", state: "ended", code: 0, output: "ready", started_at: "" } : { id: "x", state: "running", output: "cloning", started_at: "" }));
});
await check("the add dialog's wait asks its act once, and not again on a timer while it runs", async () => {
  await page.locator("#addrepobtn").click();
  // repo-add.js: what the dialog runs once its create is accepted, waiting on the create's act.
  await page.evaluate(() => { window.__ended = null; arActEnded("create-web-x").then(look => { window.__ended = look; }); });
  if (!(await until(page, async () => acts.asks.length === 1))) throw new Error(`asked ${acts.asks.length} times`);
  await page.clock.runFor(60_000);
  await page.waitForTimeout(500);
  if (acts.asks.length !== 1) throw new Error(`asked ${acts.asks.length} times`);
});
await check("another act, or another route, named stale is not its act; its own is, and so is behind", async () => {
  send("stale", { event: "stale", route: "/api/acts/create-web-other" });
  send("stale", { event: "stale", route: "/api/fleet/jobs" });
  await page.waitForTimeout(500);
  if (acts.asks.length !== 1) throw new Error(`asked ${acts.asks.length} times after another act`);
  send("stale", { event: "stale", route: "/api/acts/create-web-x" });
  if (!(await until(page, async () => acts.asks.length === 2))) throw new Error(`asked ${acts.asks.length} times after its own`);
  send("behind");
  if (!(await until(page, async () => acts.asks.length === 3))) throw new Error(`asked ${acts.asks.length} times after behind`);
});
await check("a stream opened again asks it again, and the end it finds is the answer", async () => {
  acts.state = "ended";
  drop();
  if (!(await until(page, async () => acts.asks.length === 4 && (await page.evaluate(() => window.__ended && window.__ended.code)) === 0))) {
    throw new Error(`asked ${acts.asks.length} times; ended ${JSON.stringify(await page.evaluate(() => window.__ended))}`);
  }
  // The page itself always waits to ask which build answers (`updWatchBuild`); the dialog's wait is over.
  const left = await page.evaluate(() => [...NX_WAITS.keys()].filter(route => route !== "/api/health"));
  if (left.length) throw new Error(`a wait is left: ${left}`);
  await page.keyboard.press("Escape");
});

console.log("\nthe pip, the backoff, and what an open asks");
const live = async () => [await page.locator("#livetext").innerText(), await page.locator("#live").evaluate(e => e.classList.contains("on"))];
const opensNow = () => stream.opens.length;
const nextOpen = async (from, ms = 8000) => { if (!(await until(page, async () => stream.opens.length > from, ms))) throw new Error("the stream was not opened again"); return stream.opens[from]; };
await check("an error says reconnecting, and the stream is opened again after a second, asking each route it names once", async () => {
  await until(page, async () => (await live())[0] === "live");
  await page.waitForLoadState("networkidle").catch(() => {});
  mark = page.reads.length;
  const n = opensNow(), at = Date.now();
  drop();
  if (!(await until(page, async () => JSON.stringify(await live()) === JSON.stringify(["reconnecting", false]), 900))) throw new Error(`the pip: ${JSON.stringify(await live())}`);
  const again = await nextOpen(n);
  if (again.at - at < 800) throw new Error(`opened again after ${again.at - at}ms`);
  if (!(await until(page, async () => (await live())[0] === "live"))) throw new Error("not live after the open");
  if (!(await until(page, async () => counted(page, mark, "/api/fleet/jobs") === 1))) throw new Error(`jobs read ${counted(page, mark, "/api/fleet/jobs")} times`);
  if (counted(page, mark, "/api/boxes") || counted(page, mark, "/api/queue")) throw new Error("it read the board or the Inbox, which the new stream carries");
});
await check("a retry that fails asks none of them, and a second failure in a row waits longer", async () => {
  await page.waitForLoadState("networkidle").catch(() => {});
  mark = page.reads.length;
  stream.refuse = 1;
  const n = opensNow();
  drop();
  const refused = await nextOpen(n);
  if (refused.ok) throw new Error("the refusal was not the next open");
  await page.waitForTimeout(300);
  if (counted(page, mark, "/api/fleet/jobs")) throw new Error("a failed retry asked the jobs");
  const again = await nextOpen(n + 1);
  if (again.at - refused.at < 1800) throw new Error(`the second retry came ${again.at - refused.at}ms after the first failed, want two seconds`);
  if (!(await until(page, async () => counted(page, mark, "/api/fleet/jobs") === 1))) throw new Error(`jobs read ${counted(page, mark, "/api/fleet/jobs")} times, want once however many retries failed`);
});
await check("an open stream starts the backoff over", async () => {
  await until(page, async () => (await live())[0] === "live");
  const n = opensNow(), at = Date.now();
  drop();
  const again = await nextOpen(n);
  if (again.at - at > 1800) throw new Error(`opened again after ${again.at - at}ms, want a second`);
});

console.log("\na server that does not answer");
const lost = page.locator("#lost");
await check("it says so with the time, at every width, and calls neither a box nor a repo gone", async () => {
  await until(page, async () => (await live())[0] === "live");
  send("snapshot", { event: "snapshot", boxes: [box("a", "live", 5)] });
  if (!(await until(page, async () => (await board()).length === 1))) throw new Error(`board: ${JSON.stringify(await board())}`);
  await page.evaluate(() => { NX.tabs.push("not-listed"); go("box", "not-listed"); });
  const head = () => page.locator("#boxhead .bstate").innerText();
  if ((await head()) !== "not in the fleet") throw new Error(`with skein answering the header says ${await head()}`);
  stream.away = true;
  const at = await page.evaluate(() => { const d = new Date(); return [d, new Date(+d + 60000)].map(x => localStamp(x, true)); });
  drop();
  if (!(await until(page, async () => (await head()) === "skein is not answering"))) throw new Error(`the header says ${await head()}`);
  await page.clock.runFor(2000);
  if (await lost.isVisible()) throw new Error("it is said for a drop of two seconds");
  await page.clock.runFor(4000);
  if (!(await until(page, () => lost.isVisible()))) throw new Error("nothing says skein does not answer");
  const said = await lost.innerText();
  if (!at.some(t => said === `Not connected to skein since ${t}. What is shown is from before that. It is trying again by itself.`)) throw new Error(`it says ${JSON.stringify(said)}, at ${at}`);
  for (const width of [1440, 800, 390]) {
    await page.setViewportSize({ width, height: 800 });
    // The browser tells the terminal its new width when it next draws, and the terminal takes it on
    // a frame of its own, which this stopped clock holds: both are given the time.
    await until(page, async () => { await page.clock.runFor(50); return page.evaluate(w => document.documentElement.scrollWidth <= w, width); });
    // Down the page as well: at a phone's width the page itself scrolls.
    await page.evaluate(() => scrollTo(0, document.documentElement.scrollHeight));
    const seen = await lost.evaluate(el => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return { top: r.top, right: r.right, hit: hit === el, wide: document.documentElement.scrollWidth, tall: document.documentElement.scrollHeight };
    });
    if (!seen.hit || seen.top < 0 || seen.right > width || seen.wide > width) throw new Error(`at ${width}px: ${JSON.stringify(seen)}`);
    if (seen.tall > 800) throw new Error(`at ${width}px the page grew to ${seen.tall}px`);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  // A repo not in hand.
  await page.evaluate(() => { openRepo("some-repo"); });
  if (!(await until(page, async () => (await page.locator("#repopage").innerText()).includes("skein could not read this repo: skein did not answer")))) throw new Error(`the repo's page says ${await page.locator("#repopage").innerText()}`);
  if ((await page.locator("#repopage").innerText()).includes("any more")) throw new Error("the repo is called gone");
});
await check("and once it answers the line goes, and the repo is read again", async () => {
  stream.away = false;
  await page.clock.runFor(31_000);
  if (!(await until(page, async () => (await live())[0] === "live"))) throw new Error("not live");
  if (await lost.isVisible()) throw new Error("the line stayed");
  if (!(await until(page, async () => (await page.locator("#repopage").innerText()).includes("skein has no repo called some-repo any more")))) throw new Error(`the repo's page says ${await page.locator("#repopage").innerText()}`);
});

console.log("\na change with no board");
await check("a change with no board to apply it to asks for the board", async () => {
  const fresh = await opened({ boxesRefused: true });
  const m = fresh.reads.length;
  send("changed", { event: "changed", boxes: [box("a", "live", 1)], gone: [] });
  if (!(await until(fresh, async () => counted(fresh, m, "/api/boxes") === 1))) throw new Error(`/api/boxes read ${counted(fresh, m, "/api/boxes")} times`);
});

console.log("\na first read that fails");
await check("a first read that fails says why in the server's words, and Try again reads it", async () => {
  const p = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  p.seen = erring(p, { say: (kind, what) => `${kind}: ${what}` });
  p.setDefaultTimeout(6000);
  pages.push(p);
  let why = "the census could not be read";
  for (const [route, body] of [["**/api/boxes", [box("a", "live", 5)]], ["**/api/queue", { waiting: [], standing: { standing: "calm" } }]]) {
    await p.route(route, r => r.fulfill(why ? { status: 500, contentType: "text/plain", body: why } : json(body)));
  }
  stream.refuse = 1000;
  try {
    await p.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
    await p.locator("#nav-inbox").click();
    const inbox = () => p.locator("#inboxlist").innerText();
    if (!(await until(p, async () => (await inbox()).includes("skein could not read what needs you: the census could not be read")))) throw new Error(`the Inbox says ${JSON.stringify(await inbox())}`);
    await p.locator("#nav-fleet").click();
    const list = () => p.locator("#fleetlist").innerText();
    if (!(await until(p, async () => (await list()).includes("skein could not read the boxes: the census could not be read")))) throw new Error(`Fleet says ${JSON.stringify(await list())}`);
    why = "and still not";
    await p.locator("#fleetlist [data-readagain]").click();
    if (!(await until(p, async () => (await list()).includes("skein could not read the boxes: and still not")))) throw new Error(`Fleet says ${JSON.stringify(await list())}`);
    // The rail's list is the same read (SKEIN-2127), and on a phone it is the only one on its screen.
    const rail = () => p.locator("#railbody").innerText();
    if (!(await rail()).includes("skein could not read the boxes: and still not")) throw new Error(`the rail says ${JSON.stringify(await rail())}`);
    why = "";
    await p.locator("#railbody [data-readagain]").click();
    if (!(await until(p, async () => (await p.locator('#fleetlist [data-row="a"]').count()) === 1))) throw new Error(`Fleet says ${JSON.stringify(await list())}`);
    if ((await rail()).includes("could not read")) throw new Error(`the rail says ${JSON.stringify(await rail())}`);
    await p.locator("#nav-inbox").click();
    if ((await inbox()).includes("could not read")) throw new Error(`the Inbox says ${JSON.stringify(await inbox())}`);
  } finally { stream.refuse = 0; }
});

await check("the pages raised no errors", () => {
  const errors = pages.flatMap(p => { p.seen.sayBlips(); return p.seen.errors; });
  if (errors.length) throw new Error(errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  for (const [i, p] of pages.entries()) await p.screenshot({ path: path.join(root, `stream-failure-${i}.png`) }).catch(() => {});
  console.log(`fixture kept for inspection: ${root}`);
}
await closeBrowser(browser);
for (const c of stream.conns) c.end();
front.closeAllConnections();
await new Promise(res => front.close(res));
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

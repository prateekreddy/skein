// What the page says when something it asked for goes wrong, or takes a while — on /next.
//
// Reports from the 2026-10-22 sweep, each about feedback rather than about the thing done, moved to
// the new cockpit with the features they are about (SKEIN-1732):
//
// * **A refusal's reason** (SKEIN-1299). A 500 once read "couldn't save: Internal Server Error"
//   while its body said "Read-only file system", and an answer in Questions or Package requests
//   said only "could not record that decision". On /next a refused Fleet setting says the server's
//   words on its own row (`fsSave`, fleetset.js, through `fleetSaveRefused`), and a refused Inbox
//   answer says them on the item (`ibSend`, inbox.js). Files says it is asking the box while it
//   waits (`showFiles`, box-files.js).
// * **Where an error is said** (SKEIN-1265). A failure went into a toast that hid after 3.5 seconds.
//   On /next what outlives its view is a notice (notice.js), which stays until its Close is pressed.
// * **A second click** (SKEIN-1296). An answer stayed live while its request was in flight, and a
//   double click sent it twice; an approval installs fleet-wide. The Inbox holds one answer in
//   flight (`IB.sending`) and draws every answer of that item disabled until it lands; Stop is
//   drawn disabled while its request is out (`renderBoxEnd`).
// * **A refusal taken for success** (SKEIN-1266). New box launched with defaults when the server
//   refused a choice, and Box settings said nothing about which of its writes had failed. /next's
//   New box (the repo page) opens nothing when the create is refused and says why; a box's settings
//   save one at a time, each row saying whether it saved or the server's reason it did not.
//
// **What the old suite checked that /next does not have, and why it is not here**: the Diff pane's
// refusal (Diff was dropped, B4), the New box dialog's agent, tracker and committer choices (A2,
// A5), a box's caches and Clean (owner's answer 6), Continue (A6) and the review queue's move-aside
// (dropped before the review); the board row's "stopping…"/"destroying…" pill (the rail has no state
// word, and Stop and Delete say so on their own buttons).
//
// **A reason's line breaks** (SKEIN-1245, 1775). The server's reasons are often several lines, and a
// notice or a row that runs them into one hides where one ends. `brokenLines` below measures it on
// screen: each line after a break in the text must start a line box of its own, at the left edge.
// It fails with `white-space:pre-line` taken off `.notice .ntext` (notice.css), `.bssaid` (next.css)
// or `.idsaid` (identities.css).
//
// Every request whose answer matters is a stubbed route, so the test decides what the server says
// and when; every write under `/api/fleet/` and `/api/boxes/` is answered by a stand-in rather than
// the server (SKEIN-1290). The fleet, the queue and the box's settings are the browser's too: the
// fixture has no box, and a box is what most of these are about.
//
//   node tests/ui/feedback.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const BOX = "feedback-box";
const API_TOKEN = "f".repeat(64);

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "skein-feedback-ui");
  const home = path.join(root, "home");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(path.join(root, "fleet"), { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), "{}");
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.mkdirSync(path.join(root, "work"));
  fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([
    { id: "acme", source: "https://github.com/acme/thing.git", source_tree: path.join(root, "work"), read_prs: false,
      store: path.join(root, "store"), agent: "claude", plane_project: "", sync_connection: "" },
  ]));
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  writeExecutable(path.join(bin, "gh"), "#!/bin/sh\nexit 1\n");
  return { root, home, bin };
}

const { check, report } = ledger();

const fx = makeFixture();
const door = await openDoor();
const origin = `http://127.0.0.1:${door.port}`;
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    PATH: `${fx.bin}:${process.env.PATH}`,
    GH_TOKEN: "",
    SKEIN_GITHUB_API: "http://127.0.0.1:9",
  },
});

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1400, height: 900 } });
const page = await context.newPage();
page.setDefaultTimeout(5000);
const noise = [];
page.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));
// No terminal reaches a server from here: a box's socket is stood in for.
await page.routeWebSocket(/\/api\/boxes\/[^/]+\/terminal/, () => {});
// Every write under the fleet and the boxes is a stand-in's unless a check routes it itself.
await page.route(/\/api\/(fleet|boxes)\//, r => r.request().method() === "GET" ? r.fallback() : r.fulfill({ json: {} }));

// The one box, running, as `/api/boxes` would list it.
const ROW = { name: BOX, repo: "acme", branch: "main", state: "working", agent: "claude" };
await page.route(/\/api\/boxes(\?[^/]*)?$/, r => r.request().method() === "GET" ? r.fulfill({ json: [ROW] }) : r.fallback());
// A question and a package request waiting, as the queue and their lists spell them, each with the
// ref its answer is sent by (`POST /api/queue/:ref`, SKEIN-1563).
const asked = "2026-10-22T10:00:00Z";
const QUEUE = [
  { source: "question", name: BOX, repo: "acme", id: "q-1", ref: "q2rfx", headline: "Which port?", asked, waiting_secs: 60 },
  { source: "package", name: BOX, repo: "acme", id: "p-1", ref: "p2rfx", headline: "apt: libnss3", asked, waiting_secs: 60 },
];
// Where each one's answer goes.
const QUESTION_ANSWER = /\/api\/queue\/q2rfx$/;
const PACKAGE_ANSWER = /\/api\/queue\/p2rfx$/;
await page.route("**/api/queue", r => r.fulfill({ json: { waiting: QUEUE } }));
await page.route("**/api/fleet/asks", r => r.fulfill({ json: [{ id: "q-1", box: BOX, question: "Which port?", options: [], asked, state: "waiting" }] }));
await page.route("**/api/fleet/substrate", r => r.request().method() === "GET"
  ? r.fulfill({ json: [{ id: "p-1", box: BOX, kind: "apt", packages: ["libnss3"], asked, state: "pending" }] }) : r.fallback());

// The routes this suite stubs, through the event stream the page draws them from (lift.mjs).
await streamFromRoutes(page);
await page.goto(`${origin}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await page.waitForFunction(() => typeof go === "function" && typeof NX !== "undefined" && NX.boxes.length === 1);

const until = (fn, arg, ms = 3000) => page.waitForFunction(fn, arg, { timeout: ms });
const text = sel => page.evaluate(s => document.querySelector(s)?.textContent ?? null, sel);
/** Whether every line break in the text of `sel` is a line break on screen: the character after
 * each one starts a new line box at the element's left edge. Null when it holds, else what was seen. */
const brokenLines = sel => page.evaluate(s => {
  const el = document.querySelector(s);
  if (!el) return `${s} is not on the page`;
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  const left = el.getBoundingClientRect().left + parseFloat(getComputedStyle(el).paddingLeft || "0");
  let breaks = 0, prevTop = -Infinity;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const t = node.textContent;
    for (let i = t.indexOf("\n"); i >= 0; i = t.indexOf("\n", i + 1)) {
      if (i + 1 >= t.length) continue;
      breaks++;
      const r = document.createRange();
      r.setStart(node, i + 1); r.setEnd(node, i + 2);
      const box = r.getClientRects()[0];
      if (!box) return `the line after break ${breaks} is not drawn`;
      if (Math.abs(box.left - left) > 2 || box.top <= prevTop) return `the line after break ${breaks} runs on (it starts ${Math.round(box.left - left)}px in): ${JSON.stringify(el.innerText)}`;
      prevTop = box.top;
    }
  }
  return breaks ? null : `no line break in ${JSON.stringify(el.textContent)}`;
}, sel);
/** The notices on screen, as text. */
const notices = () => page.evaluate(() => [...document.querySelectorAll("#notices .notice .ntext")].map(n => n.textContent));
/** Hold every POST to `pattern` for `ms`, counting them, answering with `answer`. */
const holdPosts = async (pattern, answer = { json: {} }, ms = 1000) => {
  const posts = [];
  await page.route(pattern, async r => {
    if (r.request().method() !== "POST") return r.fallback();
    posts.push(r.request().postDataJSON());
    await new Promise(res => setTimeout(res, ms));
    return r.fulfill(answer);
  });
  return posts;
};
/** Select the Inbox item whose text is `words`, and wait for its detail. */
const inboxItem = async words => {
  await page.evaluate(() => go("inbox"));
  await page.locator("#inboxlist .qrow", { hasText: words }).click();
  await until(w => document.querySelector("#inboxdetail .idask")?.textContent === w, words);
};
/** Open the box with its settings beside it, and wait until the settings this opening reads are
 * drawn (SKEIN-1860).
 *
 * Opening a box whose panel is already open reads its settings again (`showBox` calls
 * `loadBoxSettings`), and while that read is out the panel keeps the rows it last drew; when the
 * read lands, `renderBoxSettings` draws every row afresh. A check that acted on the old rows raced
 * that redraw. `/api/sync` is the real server's, so on a slow server (CI's coverage build) the
 * redraw could land between `fill` and `Enter`: Enter went to a new, empty field, nothing was saved,
 * and the check timed out waiting for a row that was never written. So the rows already drawn are
 * marked, and this waits for rows without the mark, however long the read takes. */
const boxSettings = async () => {
  await page.evaluate(n => {
    document.querySelector("#boxset .bsrows")?.setAttribute("data-before", "");
    openBox(n);
    if (!boxSetOpen) toggleBoxSettings();
  }, BOX);
  await page.locator("#boxset .bsrows:not([data-before])").waitFor({ timeout: 30000 });
  await page.locator("#bsstop").waitFor();
};

// ---------- a refusal's reason (SKEIN-1299) ----------
console.log("\na refusal says why");

// Fails if `fsSave` says its own sentence in place of the body (or `r.statusText`, "Internal
// Server Error"), or if `fleetSaveRefused` cuts the reason to its first line.
await check("a refused Fleet setting says the server's whole reason on its row, a line to each of its lines", async () => {
  const posts = [];
  await page.route("**/api/settings", r => r.request().method() === "POST"
    ? (posts.push(r.request().postData()), r.fulfill({ status: 500, body: "the config could not be written\nRead-only file system\nfree some space and save again" }))
    : r.fallback());
  try {
    await page.evaluate(() => go("settings"));
    await page.locator('.setnav [data-setting="fleet"]').click();
    const field = page.locator('#fleetset [data-fs="fleet_memory"]');
    await field.waitFor();
    // A value it does not hold already, or there is no change to save.
    await field.fill((await field.inputValue()) === "24g" ? "25g" : "24g");
    await field.press("Enter");
    await until(() => (document.querySelector('[data-fssaid="fleet_memory"]')?.textContent || "").includes("free some space"))
      .catch(async () => { throw new Error(`the row said ${JSON.stringify(await text('[data-fssaid="fleet_memory"]'))} after ${JSON.stringify(posts)}; Fleet: ${JSON.stringify((await text("#fleetset"))?.slice(0, 200))}`); });
    const said = await text('[data-fssaid="fleet_memory"]');
    if (!said.includes("Read-only file system") || /Internal Server Error/.test(said)) throw new Error(JSON.stringify(said));
    const lines = await brokenLines('[data-fssaid="fleet_memory"]');
    if (lines) throw new Error(lines);
  } finally { await page.unroute("**/api/settings"); }
});

// Fails if `ibSend` drops the refusal's body for its own words ("Not recorded (HTTP 500)"), or
// leaves `IB.said` undrawn: the item looks as if nothing was pressed.
await check("a refused answer to a question says the server's reason on the item, its lines kept", async () => {
  await page.route(QUESTION_ANSWER, r => r.fulfill({ status: 500, body: "the box's drop-box is full\nempty it and answer again" }));
  try {
    await inboxItem("Which port?");
    await page.locator("#inboxreply").fill("8080");
    await page.locator("#inboxdetail [data-reply]").click();
    await until(() => (document.querySelector("#inboxdetail .idsaid")?.textContent || "").includes("the box's drop-box is full"));
    const lines = await brokenLines("#inboxdetail .idsaid");
    if (lines) throw new Error(lines);
  } finally { await page.unroute(QUESTION_ANSWER); }
});

// The same reader, on the other kind of request.
await check("a refused package approval says the server's reason on the item", async () => {
  await page.route(PACKAGE_ANSWER, r => r.fulfill({ status: 409, body: "apt is busy in the sandbox" }));
  try {
    await inboxItem("apt: libnss3");
    await page.locator("#inboxdetail button.opt", { hasText: "Approve" }).first().click();
    await until(() => (document.querySelector("#inboxdetail .idsaid")?.textContent || "").includes("apt is busy in the sandbox"));
  } finally { await page.unroute(PACKAGE_ANSWER); }
});

// Fails if `showFiles` leaves the pane as it was while it asks: blank, or the last box's.
await check("Files says it is asking the box while it waits", async () => {
  let release;
  const held = new Promise(res => { release = res; });
  await page.route(`**/api/boxes/${BOX}/files*`, async r => { await held; return r.fulfill({ json: { path: "", entries: [], places: [] } }); });
  try {
    await page.evaluate(n => openBox(n), BOX);
    await page.locator('#boxtabs [data-pane="files"]').click();
    await until(() => (document.getElementById("bp-files")?.textContent || "").includes("asking the box"), null, 1500);
  } finally {
    release();
    await page.unroute(`**/api/boxes/${BOX}/files*`);
    await page.locator('#boxtabs [data-pane="agent"]').click();
  }
});

// ---------- a second click (SKEIN-1296) ----------
console.log("\na decision is sent once");

/** The selected item's answers while one is in flight: every button disabled, and "Sending…". */
const inFlight = () => page.evaluate(() => {
  const d = document.getElementById("inboxdetail");
  const buttons = [...d.querySelectorAll("button.opt, [data-reply], [data-dismiss]")];
  return { buttons: buttons.length, live: buttons.filter(b => !b.disabled).length, sending: d.textContent.includes("Sending…") };
});

// Fails if `ibSend` loses its `IB.sending` guard and the buttons stay live (two POSTs), or if the
// detail is not drawn from it (the redraw in the middle brings Send back live).
await check("a double click on Send sends one answer, and the item says sending until it lands", async () => {
  const posts = await holdPosts(QUESTION_ANSWER);
  try {
    await inboxItem("Which port?");
    await page.locator("#inboxreply").fill("8080");
    await page.locator("#inboxdetail [data-reply]").dblclick();
    await page.evaluate(() => loadQueue());
    await page.waitForTimeout(300);
    const during = await inFlight();
    await page.waitForTimeout(1200);
    if (posts.length !== 1) throw new Error(`${posts.length} answers sent`);
    if (!during.buttons || during.live || !during.sending) throw new Error(`while sending: ${JSON.stringify(during)}`);
  } finally { await page.unroute(QUESTION_ANSWER); }
});

// The same guard on an approval, which installs fleet-wide.
await check("a double click on Approve sends one approval, and the item says sending", async () => {
  const posts = await holdPosts(PACKAGE_ANSWER);
  try {
    await inboxItem("apt: libnss3");
    await page.locator("#inboxdetail button.opt", { hasText: "Approve" }).first().dblclick();
    await page.waitForTimeout(300);
    const during = await inFlight();
    await page.waitForTimeout(1200);
    if (posts.length !== 1) throw new Error(`${posts.length} approvals sent`);
    if (!during.buttons || during.live || !during.sending) throw new Error(`while sending: ${JSON.stringify(during)}`);
  } finally { await page.unroute(PACKAGE_ANSWER); }
});

// ---------- a refusal is not a success (SKEIN-1266) ----------
console.log("\na refused create opens nothing, and a box's settings save alone");

// Fails if `newBoxFromRepo` reads any answer as made (the box is opened in a tab though nothing was
// created), or says nothing. The second half is the way back: accepted, it opens the box.
await check("New box refused opens nothing and says why, and opens the box once it is accepted", async () => {
  const name = "acme-skein-test-refused";
  let refuse = true, go;
  const held = new Promise(r => { go = r; });
  await page.route("**/api/repos/acme/box-name", r => r.fulfill({ json: { box: name } }));
  await page.route(`**/api/boxes/${name}/create`, async r => {
    if (refuse) return r.fulfill({ status: 409, json: { error: "the repo's store is not cloned yet" } });
    await held;
    return r.fulfill({ status: 202, json: {} });
  });
  try {
    await page.evaluate(() => openRepo("acme"));
    await page.locator("#rpnew").click();
    await until(() => (document.getElementById("rpnewsaid")?.textContent || "").length > 0);
    const after = await page.evaluate(n => ({ said: document.getElementById("rpnewsaid").textContent, tab: NX.tabs.includes(n), place: NX.place }), name);
    if (after.said !== "No box was made: the repo's store is not cloned yet" || after.tab || after.place !== "repo") throw new Error(JSON.stringify(after));
    refuse = false;
    await page.locator("#rpnew").click();
    // The next try is on its way, so the last one's refusal is not said of it.
    await until(() => document.getElementById("rpnew").disabled && !document.getElementById("rpnewsaid"));
    go();
    await until(n => NX.place === "box" && NX.box === n, name);
    await page.evaluate(n => closeBox(n), name);
  } finally {
    go();
    await page.unroute("**/api/repos/acme/box-name");
    await page.unroute(`**/api/boxes/${name}/create`);
  }
});

// Fails if a repo whose remote is somewhere else is said to act as the identity its record names,
// which reaches nothing there, or its page sends you to choose one where none can be chosen.
await check("a repo that is not on GitHub says so, and that it needs no GitHub identity", async () => {
  await page.evaluate(() => openRepo("acme"));
  await until(() => RP.id === "acme" && RP.rec);
  const said = await page.evaluate(() => {
    const was = RP.rec;
    RP.rec = { ...was, slug: null, machine_only: false, source: "https://git.example.org/acme.git", identity: "personal" };
    renderRepo();
    const at = { sub: document.getElementById("rpsub").textContent, row: document.querySelector('#repopage [data-row="identity"]').textContent };
    RP.rec = was;
    renderRepo();
    return at;
  });
  if (!said.sub.endsWith("not on GitHub") || !said.row.includes("Not needed") || /Identity column|personal/.test(said.row)) throw new Error(JSON.stringify(said));
});

// Fails if `loadBoxSettings` waits for its reads before drawing anything: the panel is empty, or
// shows the last box's settings, while they are held.
await check("a box's settings say they are asking while the box's settings are read", async () => {
  let release;
  const held = new Promise(res => { release = res; });
  const hold = async r => { if (r.request().method() === "GET") await held; return r.fallback(); };
  await page.route(`**/api/boxes/${BOX}/settings`, hold);
  try {
    await page.evaluate(n => { openBox(n); if (!boxSetOpen) toggleBoxSettings(); }, BOX);
    await page.waitForTimeout(300);
    const during = await page.evaluate(() => ({ shown: !document.getElementById("boxset").hidden, said: document.getElementById("boxset").textContent }));
    release();
    await page.locator("#bsstop").waitFor();
    if (!during.shown || !during.said.includes("asking for this box's settings")) throw new Error(JSON.stringify(during));
  } finally { release(); await page.unroute(`**/api/boxes/${BOX}/settings`, hold); }
});

// Fails if `saveBoxSetting` goes back to sending every setting at once, or says one line for all
// of them: the refused row must say why, and no other row may have been written or say anything.
await check("a refused box setting says why on its own row, and nothing else was written", async () => {
  const writes = [];
  const save = async r => {
    if (r.request().method() === "GET") return r.fallback();
    writes.push(r.request().postDataJSON().setting);
    await r.fulfill({ status: 400, json: { error: "not a size: lots" } });
  };
  await page.route(`**/api/boxes/${BOX}/settings`, save);
  try {
    await boxSettings();
    const disk = page.locator('#boxset input[data-set="disk"]');
    await disk.fill("lots");
    await disk.press("Enter");
    await disk.blur();
    await until(() => (document.querySelector('[data-said="disk"]')?.textContent || "").startsWith("Not saved"));
    const rows = await page.evaluate(() => Object.fromEntries([...document.querySelectorAll("#boxset [data-said]")].map(e => [e.dataset.said, e.textContent])));
    if (rows.disk !== "Not saved: not a size: lots") throw new Error(`disk said ${JSON.stringify(rows.disk)}`);
    if (Object.entries(rows).some(([k, v]) => k !== "disk" && v)) throw new Error(`other rows said ${JSON.stringify(rows)}`);
    if (JSON.stringify(writes) !== JSON.stringify(["disk"])) throw new Error(`written: ${JSON.stringify(writes)}`);
  } finally { await page.unroute(`**/api/boxes/${BOX}/settings`, save); }
});

// SKEIN-1333, save and warn: a tracking change whose old token could not be revoked goes through
// and answers 200 with a `warning`. Fails if `saveBoxSetting` goes back to ignoring the body (the
// row says only "Saved."), or reads the warning as a refusal ("Not saved").
await check("a tracking change that saved with a warning says it saved, and the warning, on its row", async () => {
  const warning = `${BOX}'s work tracking is changed, but the token old gave it could not be revoked (the gateway could not be reached). skein will try again when that tracker answers; to be sure now, revoke the agent ${BOX} there by hand.`;
  const save = r => r.request().method() === "GET" ? r.fallback() : r.fulfill({ status: 200, json: { warning } });
  await page.route(`**/api/boxes/${BOX}/settings`, save);
  try {
    await boxSettings();
    await page.locator('#boxset select[data-set="tracking"]').selectOption("none");
    // A saved change reads the settings again before its row says so (`saveBoxSetting`), and that
    // read asks the real server, so the wait has the room an instrumented server
    // needs rather than 3s (SKEIN-1860).
    await until(() => (document.querySelector('[data-said="tracking"]')?.textContent || "").startsWith("Saved"), undefined, 30000);
    const said = await text('[data-said="tracking"]');
    if (said !== `Saved, but ${warning}`) throw new Error(JSON.stringify(said));
  } finally { await page.unroute(`**/api/boxes/${BOX}/settings`, save); }
});

// ---------- an error stays (SKEIN-1265) ----------
console.log("\nan error stays until it is closed");

// Fails if `pressUpdateSkein` draws a refused start into the pane's own line that the next reading
// replaces, or drops the server's reason; and if the notice goes by itself, or its Close does not
// close it.
await check("a refused Update skein says why in a notice that stays until it is closed, its lines kept", async () => {
  await page.route("**/api/update/start", r => r.fulfill({ status: 409, json: { error: "an update is already running\nwait for it to finish" } }));
  try {
    await page.evaluate(() => { NX.setting = "update"; go("settings"); });
    await page.evaluate(() => pressUpdateSkein());
    await page.waitForTimeout(4000);
    const shown = await notices();
    if (!shown.some(t => t.startsWith("Could not start the update:") && t.includes("wait for it to finish"))) throw new Error(`notices ${JSON.stringify(shown)}`);
    const lines = await brokenLines("#notices .notice .ntext");
    if (lines) throw new Error(lines);
    await page.locator("#notices .notice", { hasText: "Could not start the update" }).locator("button").click();
    if ((await notices()).length) throw new Error(`Close left ${JSON.stringify(await notices())}`);
  } finally { await page.unroute("**/api/update/start"); }
});

// Stop, pressed twice while the first is in flight, and refused (SKEIN-1265). Fails if
// `renderBoxEnd` draws Stop live while `boxEnd.busy` (two POSTs), or if `stopBox` cuts the refusal
// to its first line.
await check("Stop pressed twice sends one request, says Stopping… meanwhile, and its refusal is said whole, its lines kept", async () => {
  const stops = await holdPosts(`**/api/boxes/${BOX}/stop`,
    { status: 500, json: { error: "sbx stop failed\nthe sandbox is busy resizing; try again in a minute" } }, 800);
  try {
    await boxSettings();
    // A box whose agent is at work is asked about first, so the question's own button is the one pressed.
    if (await page.evaluate(() => !!boxStopAsk(boxNamed(NX.box), groupOf))) {
      await page.locator("#bsstop").click();
      await page.locator("#bsstopyes").dblclick();
    } else await page.locator("#bsstop").dblclick();
    await page.waitForTimeout(200);
    const during = await page.evaluate(() => ({ label: document.getElementById("bsstop").textContent, disabled: document.getElementById("bsstop").disabled }));
    await until(() => (document.getElementById("bsendsaid")?.textContent || "").startsWith("Not stopped"));
    const said = await text("#bsendsaid");
    if (stops.length !== 1) throw new Error(`${stops.length} stop requests`);
    if (during.label !== "Stopping…" || !during.disabled) throw new Error(`while stopping: ${JSON.stringify(during)}`);
    if (!said.includes("try again in a minute")) throw new Error(`said ${JSON.stringify(said)}`);
    const lines = await brokenLines("#bsendsaid");
    if (lines) throw new Error(lines);
  } finally { await page.unroute(`**/api/boxes/${BOX}/stop`); }
});

// ---------- what Delete would lose (SKEIN-1313) ----------
console.log("\nwhat Delete would lose");

// Fails if Delete says a general sentence instead of asking the box (`/api/boxes/<name>/unpushed`),
// or reads a box it could not ask as having nothing to lose.
await check("Delete says what THIS box would lose, and never reads an unanswered box as losing nothing", async () => {
  let reply = {};
  await page.route(`**/api/boxes/${BOX}/unpushed`, r => r.fulfill({ json: reply }));
  const ask = async r => {
    reply = r;
    await page.locator("#bsrecheck").click();
    await page.waitForTimeout(300);
    await page.locator("#bslosssays").waitFor();
    return text("#bslosssays");
  };
  try {
    await boxSettings();
    reply = { known: true, commits: 2, changes: 1 };
    await page.locator("#bsdel").click();
    await page.locator("#bslosssays").waitFor();
    const lots = await text("#bslosssays");
    if (!lots.includes("2 commits no remote has and 1 uncommitted change")) throw new Error(`with work: ${lots}`);
    const none = await ask({ known: true, commits: 0, changes: 0 });
    if (!none.includes("deleting it loses only the box")) throw new Error(`with none: ${none}`);
    const unknown = await ask({ known: false, why: "the box did not answer" });
    if (!unknown.includes("could not tell") || unknown.includes("loses only the box")) throw new Error(`unasked: ${unknown}`);
    await page.locator("#bsdel").click();
  } finally { await page.unroute(`**/api/boxes/${BOX}/unpushed`); }
});

await page.evaluate(() => go("inbox"));

await check("no page errors while feedback was driven", () => {
  if (noise.length) throw new Error(noise.slice(0, 5).join(" | "));
});

// ---------- report ----------
const failed = report({ log });
if (failed.length) console.log(`fixture kept for inspection: ${fx.root}`);
await browser.close();
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

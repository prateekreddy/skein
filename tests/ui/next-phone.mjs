// The cockpit on a phone (SKEIN-2086), in a real browser against a real `skein-server`: one screen at
// a time over a bar of three, an ask that fills the screen with its answers at the foot, the reply
// field above the keyboard, the terminal's Esc, up, down and Enter, and Back. At 390px and 360px by
// touch, and at 390px with a mouse.
//
// The boxes, their queue and their terminals are faked in the BROWSER, in the shapes the server
// sends, as in next-inboxgroups.mjs: what is under test is what the page draws, sends and does with
// its history. A browser under test has no on-screen keyboard, so what one leaves of the page is
// told to it as a phone's browser does, through `visualViewport`. What would make each check fail is
// said on it. With `SKEIN_PHONE_SHOTS` set to a folder, each screen is left there as a picture.
//
//   node tests/ui/next-phone.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "p".repeat(64);
const SHOTS = process.env.SKEIN_PHONE_SHOTS || "";
const root = freshFixture(fixtureRoot(), "skein-next-phone");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "skein-phone-fleet" }));
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "web", source: "/src/web", work: path.join(root, "work", "web"), store: path.join(root, "store", "web"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));

// Started before the boxes are written: a first build of it would age them.
const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({ door, token: API_TOKEN, env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet } });
const browser = await chromium.launch();

const MIN = 60;
const ago = secs => new Date(Date.now() - secs * 1000).toISOString();
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
const same = (got, want, what) => { if (JSON.stringify(got) !== JSON.stringify(want)) throw new Error(`${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`); };
const box = (name, state, more = {}) => ({ name, state, repo: name.split("-")[0], branch: `feat/${name}`, agent: "claude", tier: 3, age: "", age_secs: 60, stale: [], ...more });
const BOXES = [
  box("web-checkout", "working", { headline: "Moving the address form" }),
  box("web-search", "waiting", { tier: 1, headline: "The index is built." }),
  box("api-billing", "working"), box("api-limits", "working"), box("data-export", "working"),
  box("docs-a-long-name-for-the-new-pages", "working", { headline: "Writing the first page" }),
  ...Array.from({ length: 9 }, (_, i) => box(`infra-node-${i + 1}`, "working", { headline: "Checking the zone file" })),
];
const permission = (name, n, tool, input) => ({ source: "permission", need: "you", repo: name.split("-")[0], name, id: `toolu_${n}`, ref: `perm${n}`,
  headline: input.command || "It asks", state: "waiting", waiting_secs: (10 - n) * MIN, url: "", asked: ago((10 - n) * MIN), permission: { tool, input, rules: [], rule_lines: [], agent: "" } });
const ROWS = [
  { source: "question", need: "you", repo: "web", name: "web-checkout", id: "q-1", ref: "quest", headline: "Should guest checkout ask for a phone number?", state: "waiting", waiting_secs: 9 * MIN, url: "", asked: ago(9 * MIN) },
  permission("api-billing", 2, "Bash", { command: "git push origin feat/billing" }),
  permission("api-limits", 3, "Bash", { command: `python3 scripts/replay.py ${"--day 2026-01-01 ".repeat(60)}` }),
  permission("data-export", 4, "AskUserQuestion", { questions: ["Which format?", "Which accounts?", "How often?"].map(question => ({ question, header: "Export", multiSelect: false,
    options: [{ label: "The first", description: "As it is today" }, { label: "The second", description: "What the ticket says" }] })) }),
  { source: "box", need: "your-attention", repo: "web", name: "web-search", state: "waiting", headline: "The index is built.", waiting_secs: 20 * MIN, url: "/#box=web-search",
    last_said: "The index is built.\n\nShall I open the pull request?", finish: "web-search-1" },
];
const ASKS = [{ box: "web-checkout", id: "q-1", question: "Should guest checkout ask for a phone number?", options: ["Optional", "Yes, required", "No"], recommended: 0, state: "waiting", asked: ago(9 * MIN) }];

/** A phone on the cockpit, its queue and terminals its own. `touch` presses by touch, not a mouse. */
async function phone(width, height, touch) {
  const context = await browser.newContext({ viewport: { width, height }, hasTouch: touch, isMobile: touch, deviceScaleFactor: 2 });
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  page.seen = erring(page);
  const p = { page, width, height, queue: [...ROWS], asks: ASKS, sent: [], typed: [], terminals: new Map() };
  await page.route("**/api/boxes", r => r.fulfill(json(BOXES)));
  await page.route("**/api/queue", r => r.fulfill(json({ standing: { standing: "needs-you", rows: p.queue.filter(q => q.need === "you").length }, waiting: p.queue })));
  await page.route("**/api/fleet/jobs", r => r.fulfill(json({ running: true, jobs: [] })));
  await page.route("**/api/fleet/asks", r => r.fulfill(json(p.asks)));
  await page.route("**/api/fleet/resources", r => r.fulfill(json({ cpus: 8, cpu_busy: 2, mem_total: 32768, mem_used: 8192, disk_total: 1024000, disk_used: 204800 })));
  await page.route("**/api/boxes/*/transcript?*", r => r.fulfill(json({ messages: [
    { role: "user", ts: ago(20 * MIN), text: "let a guest pay without an account" }, { role: "assistant", ts: ago(10 * MIN), text: "The form is in its own step now." }] })));
  const taken = async route => {
    const where = new URL(route.request().url()).pathname;
    p.sent.push({ where, body: JSON.parse(route.request().postData() || "null") });
    const of = where.split("/")[3];
    p.queue = p.queue.filter(q => q.ref !== of && !(where.endsWith("/say") && q.finish && q.name === of));
    await route.fulfill(json({ ok: true }));
  };
  await page.route("**/api/queue/*", taken);
  await page.route("**/api/boxes/*/say", taken);
  await page.routeWebSocket(/\/api\/boxes\/[^/]+\/terminal/, ws => {
    p.terminals.set(new URL(ws.url()).pathname.split("/")[3], ws);
    ws.onMessage(m => { if (typeof m !== "string") p.typed.push(Buffer.from(m).toString("latin1")); });
    ws.send(Buffer.from("Moving the address form.\r\n\r\n> "));
  });
  await streamFromRoutes(page);
  await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page.locator("#inboxlist .qrow").first().waitFor();
  p.press = async sel => { const l = typeof sel === "string" ? page.locator(sel) : sel; await (touch ? l.tap() : l.click()); };
  p.until = async (f, ms = 6000) => {
    for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(50); }
    return !!(await f());
  };
  // Which screen is up, by what a finger at its middle would touch rather than by the page's word.
  p.screen = () => page.evaluate(() => {
    const at = document.elementFromPoint(innerWidth / 2, 200);
    const of = [["#inboxdetail", "ask"], [".ilist", "list"], ["#rail", "boxes"], ["#pal, .rpover", "popup"], [".bset", "box settings"], [".setnav", "settings list"], [".setbody", "settings page"], [".place", ""]];
    for (const [sel, name] of of) { const e = at.closest(sel); if (e) return name || e.id.slice(6); }
    return at.tagName;
  });
  p.on = async want => { if (!(await p.until(async () => (await p.screen()) === want))) throw new Error(`the screen is ${await p.screen()}, not ${want}`); };
  p.back = () => page.evaluate(() => history.back());
  // Read in one step: a redraw replaces the element, and `boundingBox` finds one that has gone.
  p.box = sel => page.evaluate(sel => { const { x, y, width, height } = document.querySelector(sel).getBoundingClientRect(); return { x, y, width, height }; }, sel);
  p.ask = () => page.locator("#inboxdetail .idask").innerText();
  p.shot = async name => { if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `${width}-${name}.png`) }); };
  /** What is wrong with the screen up: anything past the window's sides, a scroller that moves
   *  sideways, or a control under 44px tall. A terminal's rows are its own. */
  p.fits = async () => {
    const bad = await page.evaluate(() => {
      const bad = [];
      const shown = e => { const r = e.getBoundingClientRect(); return r.width && r.height && getComputedStyle(e).visibility !== "hidden"; };
      if (document.scrollingElement.scrollWidth > innerWidth) bad.push(`the page is ${document.scrollingElement.scrollWidth}px wide`);
      for (const e of document.querySelectorAll("body *")) {
        if (!shown(e) || e.closest(".xterm")) continue;
        const how = getComputedStyle(e), name = e.id ? `#${e.id}` : `${e.tagName}.${e.className}`;
        if (/auto|scroll/.test(how.overflowX) && e.scrollWidth > e.clientWidth + 1) bad.push(`${name} scrolls sideways by ${e.scrollWidth - e.clientWidth}px`);
        if (!e.matches("button, select, summary, textarea, input:not([type=checkbox]):not([type=radio])")) continue;
        const r = e.getBoundingClientRect();
        const tall = e.matches(".sw") ? r.height + 26 : r.height;
        if (tall < 43.5) bad.push(`${name} "${(e.textContent || "").trim().slice(0, 20)}" is ${Math.round(tall)}px tall`);
        if (r.left < -0.5 || r.right > innerWidth + 0.5) bad.push(`${name} runs from ${Math.round(r.left)} to ${Math.round(r.right)}`);
      }
      return [...new Set(bad)];
    });
    if (bad.length) throw new Error(bad.slice(0, 8).join("; "));
  };
  /** Each of `sel` is where a finger would touch it: on the screen and under nothing. */
  p.reach = async sel => {
    const bad = await page.evaluate(sel => [...document.querySelectorAll(sel)].map(e => {
      const r = e.getBoundingClientRect();
      const at = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return at && (e === at || e.contains(at)) ? "" : `${e.textContent.trim().slice(0, 20) || e.id} at ${Math.round(r.top)}–${Math.round(r.bottom)} is ${at ? `under ${at.id || at.className}` : "off the screen"}`;
    }).filter(Boolean), sel);
    if (bad.length) throw new Error(bad.join("; "));
    if (!(await page.locator(sel).count())) throw new Error(`no ${sel}`);
  };
  return p;
}
const row = (p, name) => p.page.locator("#inboxlist [data-item]", { hasText: name }).first();
const bar = name => `#phbar [data-bar="${name}"]`;

for (const [width, height, touch] of [[390, 844, true], [360, 640, true], [390, 844, false]]) {
  const how = `${width}px, ${touch ? "touch" : "mouse"}`;
  console.log(`\nat ${how}`);
  const p = await phone(width, height, touch);
  const { page } = p;

  // What would make this fail: the rail or the tab strip above the Inbox, no bar, or the bar's count
  // not the Inbox's.
  await check(`the Inbox is the first screen, from its first row, with the bar under it (${how})`, async () => {
    await p.on("list");
    await p.reach("#inboxlist .qrow:first-of-type, #phbar button");
    const top = await page.locator("#inboxlist .qrow").first().evaluate(e => e.getBoundingClientRect().top);
    if (top > 120) throw new Error(`the first row starts at ${top}px`);
    same((await page.locator("#phbar button").allInnerTexts()).map(t => t.replace(/\s+/g, " ").trim()), ["Inbox 4 1", "Boxes", "Fleet"], "the bar");
    await p.shot("inbox");
  });
  // What would make this fail: two screens at once, the bar not leading to one, or gone from one.
  await check(`the bar leads to one screen at a time, and says which (${how})`, async () => {
    for (const [name, screen] of [["boxes", "boxes"], ["fleet", "fleet"], ["inbox", "list"]]) {
      await p.press(bar(name));
      await p.on(screen);
      same(await page.locator("#phbar .on").evaluateAll(els => els.map(e => e.dataset.bar)), [name], "the bar marks");
      const shown = await page.locator(".ilist:visible, #rail:visible, .place:visible").evaluateAll(els => els.map(e => e.id || e.className));
      same(shown, { boxes: ["rail"], fleet: ["place-fleet"], inbox: ["place-inbox", "ilist"] }[name], "drawn");
      const tall = await page.locator(name === "boxes" ? "#rail" : "#main").evaluate(e => e.getBoundingClientRect().height);
      same(tall + (await page.locator("#phbar").evaluate(e => e.getBoundingClientRect().height)), height, "the screen and the bar are as tall as the phone");
      await p.reach("#phbar button");
      await p.shot(name);
    }
  });
  // What would make this fail: a control as small as with a mouse, or a row wider than the screen.
  await check(`no screen scrolls sideways, and every control is 44px tall (${how})`, async () => {
    const at = [];
    const look = async (name, open, ready) => {
      await page.evaluate(open);
      await page.locator(ready).first().waitFor();
      await page.waitForTimeout(150);
      await p.fits().catch(e => at.push(`${name}: ${e.message}`));
      await p.shot(name.replace(/\W+/g, "-"));
    };
    await look("inbox", () => go("inbox"), "#inboxlist .qrow");
    await look("boxes all open", () => { go("boxes"); for (const r of ["web", "infra", "docs"]) NX.folds[r] = false; renderRail(); }, "#railbody .rbox");
    await look("fleet", () => go("fleet"), "#fleetlist .fpage");
    await look("repo", () => openRepo("web"), "#rpmove");
    await look("memory", () => openMemories("web"), "#mempage .phead");
    for (const key of await page.evaluate(() => SETTING_PAGES.map(s => s.key))) {
      await look(`settings ${key}`, `go("settings", ${JSON.stringify(key)})`, ".setpage .setbody:not([hidden])");
    }
    await look("settings list", () => { go("boxes"); go("settings"); }, ".setnav .navi");
    await look("box", () => openBox("web-checkout"), "#boxsetbtn");
    await look("add a repo", () => openAddRepo(), "#addrepo .arcard");
    // SKEIN-2149: × on a row of its own, under the choice of where the repo comes from.
    const [title, close] = await page.evaluate(() => ["#addrepo .rpchead h2", '#addrepo .rpchead [data-ar="close"]'].map(q => { const r = document.querySelector(q).getBoundingClientRect(); return (r.top + r.bottom) / 2; }));
    if (Math.abs(title - close) > 8) at.push(`add a repo: × is ${Math.round(close - title)}px below its title`);
    await page.evaluate(() => closeAddRepo(true));
    await look("box rules", () => { setPane("web-checkout", "rules"); showBox("web-checkout"); }, "#bp-rules.on");
    await look("box transcript", () => { setPane("web-checkout", "transcript"); showBox("web-checkout"); }, "#bp-transcript.on");
    await look("box settings", () => { setPane("web-checkout", "agent"); showBox("web-checkout"); toggleBoxSettings(); }, "#bsstop");
    await page.evaluate(() => toggleBoxSettings());
    if (at.length) throw new Error(at.join(" | "));
  });
  await page.evaluate(() => go("inbox"));

  // What would make this fail: the ask beside or under its list, no way back on it, its place in the
  // list not said, or an answer below the screen.
  await check(`an ask fills the screen, says which it is, and has its answers and its field at the foot (${how})`, async () => {
    await p.press(row(p, "web-checkout"));
    await p.on("ask");
    await p.until(async () => (await page.locator("#inboxdetail .opt").count()) === 3);
    const d = await p.box("#inboxdetail");
    same([d.x, d.width], [0, width], "the ask");
    same(await page.locator(".idclose").innerText(), "‹ Inbox, 1 of 4", "over it");
    same((await page.locator("#inboxdetail .opt").allInnerTexts()).map(t => t.split("\n")[0]), ["Optional", "Yes, required", "No"], "the answers");
    await p.reach("#inboxdetail .opt, #inboxreply, #inboxdetail [data-reply], .idclose, #phbar button");
    const foot = await page.evaluate(() => document.getElementById("phbar").getBoundingClientRect().top - document.querySelector(".idact").getBoundingClientRect().bottom);
    if (Math.abs(foot) > 1) throw new Error(`the answers end ${foot}px above the bar`);
    await p.fits();
    await p.shot("ask");
  });
  // What would make this fail: the answers scrolling away with what is read before them.
  await check(`the answers stay at the foot of a long ask while it is read (${how})`, async () => {
    await p.back();
    await p.on("list");
    await p.press(row(p, "api-limits"));
    await p.on("ask");
    await page.locator("#inboxdetail .opt").first().waitFor();
    const at = async () => Math.round((await p.box("#inboxdetail .opt")).y);
    await p.reach("#inboxdetail .opt, #inboxreply");
    const before = await at();
    const moved = await page.evaluate(() => { const b = document.querySelector(".idbody"); b.scrollTop = 1e6; return b.scrollTop; });
    if (moved < 50) throw new Error(`the ask scrolled ${moved}px, so this shows nothing`);
    same(await at(), before, "the first answer's place at the end");
    await p.fits();
    await p.shot("ask-long");
    await p.back();
    await p.on("list");
  });
  // SKEIN-2097. What would make this fail: the row as tall as its command, or the ask cut as the row is.
  await check(`a long command is a few lines in the list and whole in its ask (${how})`, async () => {
    const whole = ROWS.find(r => r.name === "api-limits").permission.input.command;
    const text = row(p, "api-limits").locator(".qtext");
    const [tall, line] = await text.evaluate(e => [e.getBoundingClientRect().height, parseFloat(getComputedStyle(e).lineHeight) || parseFloat(getComputedStyle(e).fontSize) * 1.5]);
    if (tall > line * 3.5) throw new Error(`its row's words are ${tall}px tall, over three lines of ${line}px`);
    await p.press(row(p, "api-limits"));
    await p.on("ask");
    same(await p.ask(), whole.trim(), "the ask");
    const cut = await page.locator("#inboxdetail .idask").evaluate(e => e.scrollHeight - e.clientHeight);
    if (cut > 1) throw new Error(`${cut}px of the command are cut off in its ask`);
    await p.back();
    await p.on("list");
  });
  // SKEIN-2097. What would make this fail: the list back with nothing said, a prompt nobody keeps a
  // record of said to be answered for certain, or the line left up once another ask was opened.
  await check(`an ask answered elsewhere while it is open is said on the list (${how})`, async () => {
    const draw = () => page.evaluate(() => Promise.all([loadQueue(), loadInboxLists()]));
    const says = async want => {
      const left = page.locator("#inboxleft");
      if (!(await p.until(async () => (await left.count()) === 1 && (await left.innerText()) === want))) throw new Error(`the list says ${JSON.stringify(await left.allInnerTexts())}`);
      await p.reach("#inboxleft");
    };
    await p.press(row(p, "api-limits"));
    await p.on("ask");
    p.queue = ROWS.filter(r => r.name !== "api-limits");
    await draw();
    await p.on("list");
    await says("The request you had open from api-limits is no longer waiting. It may have been answered elsewhere.");
    await p.shot("left");
    await p.press(row(p, "web-checkout"));
    await p.on("ask");
    if (await page.locator("#inboxleft").count()) throw new Error("the line is still up under the next ask");
    p.queue = p.queue.filter(r => r.name !== "web-checkout");
    p.asks = [{ ...ASKS[0], state: "answered", answer: "No", decided: new Date().toISOString() }];
    await draw();
    await p.on("list");
    await says("The request you had open from web-checkout was answered elsewhere.");
    p.queue = [...ROWS];
    p.asks = ASKS;
    await draw();
    await p.until(async () => (await page.locator("#inboxneeds .qrow").count()) === 4);
    await p.press(bar("fleet"));
    await p.on("fleet");
    await p.press(bar("inbox"));
    await p.on("list");
    if (await page.locator("#inboxleft").count()) throw new Error("the line is still up on coming back to the Inbox");
  });
  // What would make this fail: a form held at the foot, which leaves its questions a sliver.
  await check(`an ask of several questions scrolls, with its Send in reach (${how})`, async () => {
    await p.press(row(p, "data-export"));
    await p.on("ask");
    await p.reach("[data-form-send]");
    await page.evaluate(() => document.querySelector("[data-other='2']").scrollIntoView({ block: "center" }));
    await p.reach("[data-form-send]");
    await p.fits();
    await p.shot("ask-form");
    await p.press(".idclose");
    await p.on("list");
  });

  // What would make this fail: the page as tall as before under the keyboard, or the bar and the sent
  // line taking what is left.
  await check(`the reply field is above the keyboard, and what is typed is sent (${how})`, async () => {
    await p.press(row(p, "web-checkout"));
    await p.on("ask");
    p.entries = await page.evaluate(() => history.length);
    const left = height - 300;
    const keyboard = h => page.evaluate(h => { Object.defineProperty(visualViewport, "height", { configurable: true, get: () => h }); visualViewport.dispatchEvent(new Event("resize")); }, h);
    await p.press("#inboxreply");
    await keyboard(left);
    for (const sel of ["#inboxreply", "#inboxdetail [data-reply]"]) {
      const b = await p.box(sel);
      if (b.y < 0 || b.y + b.height > left) throw new Error(`${sel} is at ${b.y}–${b.y + b.height}, over ${left}px`);
    }
    await p.reach("#inboxreply, #inboxdetail [data-reply]");
    same(await page.evaluate(() => document.activeElement.id), "inboxreply", "the focus");
    await p.shot("ask-keyboard");
    await page.keyboard.type("Optional, and say why");
    await p.press("#inboxdetail [data-reply]");
    await keyboard(height);
    if (!(await p.until(() => p.sent.length === 1))) throw new Error("nothing was sent");
    same([p.sent[0].where, p.sent[0].body.answer], ["/api/queue/quest", "Optional, and say why"], "sent");
  });
  // What would make this fail: the list after each answer, the answered one still counted, the next
  // one's place taken for the first's, or the sent line over the answers.
  await check(`the next ask opens after an answer, with what was sent under it (${how})`, async () => {
    if (!(await p.until(async () => (await p.screen()) === "ask" && (await p.ask()) === "git push origin feat/billing"))) throw new Error(`${await p.screen()}`);
    same(await page.locator(".idclose").innerText(), "‹ Inbox, 1 of 3", "over it");
    if (!(await page.locator("#inboxsent").innerText()).includes("web-checkout")) throw new Error(await page.locator("#inboxsent").innerText());
    await p.reach("#inboxdetail .opt, #inboxsent button, #phbar button");
    await p.fits();
    await p.shot("ask-next");
  });
  // What would make this fail: every tap taken. The answers of the next ask are where the last one's
  // were, so the second tap of a double one would answer it.
  await check(`the second tap of a double tap does not answer the next ask (${how})`, async () => {
    await page.waitForTimeout(800);
    const n = p.sent.length;
    const at = await p.box("#inboxdetail .opt");
    const tap = () => (touch ? page.touchscreen.tap(at.x + 40, at.y + 10) : page.mouse.click(at.x + 40, at.y + 10));
    await tap();
    if (!(await p.until(async () => (await page.locator(".idask").count()) === 1 && (await p.ask()).startsWith("python3")))) throw new Error("the next ask did not open");
    await tap();
    await page.waitForTimeout(300);
    same(p.sent.slice(n).map(s => s.where), ["/api/queue/perm2"], "answered");
    await page.waitForTimeout(800);
    await p.press(page.locator("#inboxdetail .opt").first());
    if (!(await p.until(() => p.sent.length === n + 2))) throw new Error("a tap after it answers nothing");
    same(p.sent[n + 1].where, "/api/queue/perm3", "answered then");
  });
  // What would make this fail: an entry kept for each ask answered, so Back shows one of them, or
  // leaves the list where it was.
  await check(`Back from the third ask is the list, not the one answered before it (${how})`, async () => {
    if (!(await p.until(async () => (await page.locator("[data-form-send]").count()) === 1))) throw new Error("the last ask did not open");
    await p.back();
    await p.on("list");
    same(await page.locator("#inboxneeds .qrow").count(), 1, "asks left");
    same(await page.evaluate(() => history.length), p.entries, "history entries, as when the first was opened");
  });

  // What would make this fail: Back leaving the page from a box, going to the Inbox whatever came
  // before, or keeping an entry for an item closed by its own button.
  await check(`Back leads to the screen before: a box to where it was opened from (${how})`, async () => {
    await p.press(row(p, "web-search"));
    await p.on("ask");
    await p.press("#inboxdetail .btn[data-open]");
    await p.on("box");
    await p.back();
    await p.on("ask");
    same(await p.ask(), "web-search has finished, and waits for your next word", "the ask");
    await p.press(".idclose");
    await p.on("list");
    await p.press(bar("boxes"));
    await p.press('#railbody [data-box="web-checkout"]');
    await p.on("box");
    await p.back();
    await p.on("boxes");
    await p.back();
    await p.on("list");
  });
  // SKEIN-2097. What would make this fail: the list and a page of it side by side, Back from a page
  // leaving Settings, or one opened from elsewhere going back to a list that was never shown.
  await check(`Settings is a list of its pages, then a page, and Back is the list again (${how})`, async () => {
    await p.press(bar("boxes"));
    await p.press("#nav-settings");
    await p.on("settings list");
    if (await page.locator(".setbody:visible").count()) throw new Error("a page is beside its list");
    const n = await page.evaluate(() => history.length);
    const wide = async () => {
      await p.on("settings page");
      if (await page.locator(".setnav").isVisible()) throw new Error("the list is beside its page");
      const b = await p.box("#fleetset");
      same([b.x, b.width], [0, width], "the page");
    };
    await p.press('.setnav [data-setting="fleet"]');
    await wide();
    await p.reach("#setback");
    await p.back();
    await p.on("settings list");
    await p.press('.setnav [data-setting="fleet"]');
    await wide();
    await p.press("#setback");
    await p.on("settings list");
    if (!(await p.until(() => page.evaluate(() => !history.state.skein.item)))) throw new Error("the page put away is still the entry");
    same(await page.evaluate(() => history.length), n + 1, "history entries: the page's one, taken back");
    await p.back();
    await p.on("boxes");
    await page.evaluate(() => go("settings", "fleet"));
    await wide();
    await p.back();
    await p.on("boxes");
    await page.evaluate(() => go("settings", "fleet"));
    await p.press("#setback");
    await p.on("settings list");
    await p.back();
    await p.on("boxes");
  });
  // What would make this fail: Back leaving the screen under a popup or a box's settings.
  await check(`Back closes a popup and a box's settings, and stays where they were opened (${how})`, async () => {
    await p.press(bar("boxes"));
    await p.press("#palbtn");
    await p.on("popup");
    await p.back();
    await p.on("boxes");
    await p.press('#railbody [data-box="web-checkout"]');
    await p.on("box");
    await p.press("#boxsetbtn");
    await p.on("box settings");
    await p.back();
    await p.on("box");
    await p.back();
    await p.on("boxes");
  });

  // What would make this fail: no keys, one sending something else, an arrow in the spelling the
  // program did not ask for, or a press taking the focus, which puts the keyboard away.
  await check(`a box's terminal has Esc, up, down and Enter, and a press keeps the focus in it (${how})`, async () => {
    await p.press('#railbody [data-box="web-checkout"]');
    await p.on("box");
    await p.until(() => page.evaluate(() => document.activeElement?.className === "xterm-helper-textarea"));
    await p.reach("#phkeys button");
    p.typed.length = 0;
    for (const key of ["esc", "up", "down", "enter"]) await p.press(`#phkeys [data-key="${key}"]`);
    if (!(await p.until(() => p.typed.length >= 4))) throw new Error(`sent ${JSON.stringify(p.typed)}`);
    same(p.typed, ["\x1b", "\x1b[A", "\x1b[B", "\r"], "sent");
    p.terminals.get("web-checkout").send(Buffer.from("\x1b[?1h"));
    await p.until(() => page.evaluate(() => termOnScreen().term.modes.applicationCursorKeysMode));
    await p.press('#phkeys [data-key="up"]');
    await p.until(() => p.typed.length === 5);
    same(p.typed[4], "\x1bOA", "up, in the application's spelling");
    same(await page.evaluate(() => document.activeElement.className), "xterm-helper-textarea", "the focus");
    await p.shot("box");
    await p.press('#boxtabs [data-pane="rules"]');
    if (await page.locator("#phkeys").isVisible()) throw new Error("the keys are under a page that is no terminal");
    await p.press('#boxtabs [data-pane="agent"]');
  });
  // What would make this fail: the card of a dropped terminal drawn over the settings, so their
  // buttons take no press.
  await check(`a box's settings are over the card of a terminal that dropped (${how})`, async () => {
    await p.terminals.get("web-checkout").close();
    await page.locator(".thost.on .disco-card").waitFor();
    await p.press("#boxsetbtn");
    await page.locator("#bsdel").waitFor();
    await p.reach("#bsstop, #bsdel");
    await p.press("#boxsetbtn");
  });
  // What would make this fail: a wider window left with nothing in it, or the bar kept.
  await check(`made wider on Boxes, the page is the wide one (${how})`, async () => {
    await p.press(bar("boxes"));
    await page.setViewportSize({ width: 1280, height: 800 });
    if (!(await p.until(() => page.evaluate(() => NX.place === "inbox")))) throw new Error("it stayed on Boxes");
    same([await page.locator("#rail").isVisible(), await page.locator("#tabs").isVisible(), await page.locator("#phbar").isVisible(), await page.locator(".ilist").isVisible()], [true, true, false, true], "rail, tabs, bar, list");
  });
  await check(`the page raised no errors (${how})`, () => {
    page.seen.sayBlips();
    if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
  });
  await page.context().close();
}

// What would make this fail: the bar or an entry in the history of a window that is no phone.
await check("a wide window has no bar, no keys and adds nothing to the history", async () => {
  const p = await phone(1280, 800, false);
  const n = await p.page.evaluate(() => history.length);
  await row(p, "web-checkout").click();
  await p.page.evaluate(() => { go("fleet"); openBox("web-checkout"); go("inbox"); });
  same([await p.page.evaluate(() => history.length), await p.page.locator("#phbar").isVisible(), await p.page.locator("#phkeys").isVisible(), await p.page.locator(".idclose").isVisible()],
    [n, false, false, false], "entries, bar, keys, close");
  await p.page.context().close();
});

const failed = report({ log });
if (failed.length) console.log(`fixture kept for inspection: ${root}`);
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

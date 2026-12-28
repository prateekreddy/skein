// The Inbox's four groups at /next (SKEIN-2085), in a real browser against a real `skein-server`:
// what needs you, the boxes finished and waiting, the silent ones and the ones working, each box in
// one of them; the item open with a reply field whatever it is; the line that says what was sent
// where; what is new since the last visit; gauges and key hints only when they matter; and Stop,
// which asks first of a box at work.
//
// The ten boxes, their queue and their jobs are faked in the BROWSER, in the shapes the server sends
// (`queue::Row`, `board::BoxView`): what is under test is what the page draws and sends. That the
// server hides an answered or dismissed box until its next finish is
// `tests/server/reply.rs::a_finished_box_is_listed_until_it_is_answered_or_dismissed`. The visit is
// the real route's, over a mark this suite writes. What would make each check fail is said on it.
//
//   node tests/ui/next-inboxgroups.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "g".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-next-inboxgroups");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "skein-groups-fleet" }));
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), "[]");
// The Inbox was last on a screen two hours ago.
fs.writeFileSync(path.join(home, "inbox-seen.json"), JSON.stringify({ last: Math.floor(Date.now() / 1000) - 7200 }));

// Started before the boxes are written: a first build of it would age them.
const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({ door, token: API_TOKEN, env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet } });

const MIN = 60;
const ago = secs => new Date(Date.now() - secs * 1000).toISOString();
const box = (name, state, more = {}) => ({ name, state, repo: name.split("-")[0], branch: `feat/${name}`, agent: "claude", tier: 3, age: "", age_secs: 60, stale: [], ...more });
const BOXES = [
  box("web-checkout", "waiting", { tier: 1, headline: "The checkout tests pass." }),
  box("web-search", "working", { headline: "Indexing the catalogue" }),
  box("api-billing", "needs-input", { tier: 0, blocked_kind: "permission" }),
  box("api-limits", "waiting", { tier: 1, headline: "Rate limits are in." }),
  box("docs-intro", "waiting", { tier: 1, headline: "The model refused this turn." }),
  box("infra-dns", "not-reporting", { tier: 4, headline: "Checking the zone file", engine_seen: ago(47 * MIN) }),
  box("infra-backup", "not-reporting", { tier: 4, engine_seen: ago(20 * MIN) }),
  box("infra-old", "ended", { tier: 4, headline: "Its session has ended: open the box's terminal to start it again.", engine_seen: ago(5 * MIN) }),
  box("mobile-login", "working", { task: "Moving the login screen to the new form", working_since: ago(12 * MIN) }),
  box("mobile-push", "working", { headline: "Reading the push notification code", working_since: ago(3 * MIN) }),
  box("data-export", "working", { headline: "Writing the export query" }),
];
const JOBS = { running: true, jobs: [{ box: "infra-backup", id: "j1", state: "waiting", short: "cargo test", command: "cargo test --all", cores: 4, reason: "needs 4 cores, 1 is free", secs: 300 }] };
const LAST = "The checkout tests **pass**. I moved the address form into its own step and kept the old route as a redirect.\n\nWhat is left:\n\n- the receipt e-mail still shows the old total\n- nobody has looked at it on a phone\n\nShall I open the pull request?";
const finished = (name, secs, last_said, more = {}) => ({ source: "box", need: "your-attention", repo: name.split("-")[0], name, state: "waiting",
  headline: BOXES.find(b => b.name === name).headline, waiting_secs: secs, url: `/#box=${name}`, last_said, finish: `${name}-1`, ...more });
const PACKAGE = { source: "package", need: "you", repo: "mobile", name: "mobile-login", id: "p-1", ref: "pkg11", headline: "apt: libvips-dev", state: "waiting", waiting_secs: 9 * MIN, url: "", why: "the thumbnail tests need it", asked: ago(9 * MIN) };
const ROWS = [
  { source: "permission", need: "you", repo: "api", name: "api-billing", id: "toolu_1", ref: "perm1", headline: "git push origin feat/billing", state: "waiting", waiting_secs: 4 * MIN, url: "", asked: ago(4 * MIN),
    permission: { tool: "Bash", input: { command: "git push origin feat/billing" }, rules: [], rule_lines: [], agent: "" } },
  { source: "question", need: "you", repo: "data", name: "data-export", id: "q-1", ref: "quest", headline: "Should the export hold deleted accounts?", state: "waiting", waiting_secs: 6 * MIN, url: "", asked: ago(6 * MIN) },
  PACKAGE,
  { source: "box", need: "you", repo: "api", name: "api-billing", state: "needs-input", blocked: "permission", headline: "git push", waiting_secs: 4 * MIN, url: "" },
  finished("api-limits", 200 * MIN, "Rate limits are in. The limit is 100 a minute for each key."),
  finished("web-checkout", 8 * MIN, LAST),
  finished("docs-intro", 30 * MIN, "I wrote the first page."),
];
let queue = [...ROWS];
let boxes = [...BOXES];
const sent = [];

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page);
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
const standing = () => { const rows = queue.filter(r => r.need === "you" && r.source !== "box").length; return rows ? { standing: "needs-you", rows } : { standing: "calm" }; };
await page.route("**/api/boxes", r => r.fulfill(json(boxes)));
await page.route("**/api/queue", r => r.fulfill(json({ standing: standing(), waiting: queue })));
await page.route("**/api/fleet/jobs", r => r.fulfill(json(JOBS)));
await page.route("**/api/fleet/asks", r => r.fulfill(json([{ box: "data-export", id: "q-1", question: "Should the export hold deleted accounts?", options: ["Yes, marked as deleted", "No"], state: "waiting", asked: ago(6 * MIN) }])));
await page.route("**/api/fleet/substrate", r => r.fulfill(json([{ box: "mobile-login", id: "p-1", kind: "apt", packages: ["libvips-dev"], state: "waiting", asked: ago(9 * MIN) }])));
await page.route("**/api/boxes/*/transcript?*", r => r.fulfill(json({ messages: [
  { role: "user", ts: ago(20 * MIN), text: "make the export stream" }, { role: "assistant", ts: ago(10 * MIN), text: "The query reads every account." }] })));
let gauges = { cpus: 8, cpu_busy: 2, mem_total: 32768, mem_used: 8192, disk_total: 1024000, disk_used: 204800 };
await page.route("**/api/fleet/resources", r => r.fulfill(json(gauges)));
const taken = async route => {
  const req = route.request();
  const where = new URL(req.url()).pathname;
  const body = JSON.parse(req.postData() || "null");
  sent.push({ where, body });
  const name = where.split("/")[3];
  if (where.startsWith("/api/queue/")) queue = queue.filter(r => r.ref !== name && !(name === "perm1" && r.name === "api-billing"));
  else if (body && body.finish) queue = queue.map(r => (r.source === "box" && r.name === name ? { ...r, aside: true } : r));
  await route.fulfill(json({ ok: true }));
};
await page.route("**/api/boxes/*/say", taken);
await page.route("**/api/boxes/*/set-aside", taken);
await page.route("**/api/queue/*", taken);
await streamFromRoutes(page);
await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

const same = (got, want, what) => { if (JSON.stringify(got) !== JSON.stringify(want)) throw new Error(`${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`); };
const inGroup = id => page.locator(`#${id} .brow .bbox`).allInnerTexts();
const detail = page.locator("#inboxdetail");
const ask = () => detail.locator(".idask").innerText();
const row = name => page.locator(`#inboxlist [data-item="turn/${name}"]`);
const line = async () => (await page.locator("#inboxsent").innerText()).replace(/\s+/g, " ").trim();
const last = () => sent[sent.length - 1];

console.log("\nthe groups");
// What would make this fail: a group missing or out of order, Working now left out while something
// needs you, a box in two groups (mobile-login and data-export are also at work, api-billing has two
// rows), a box with a queued job called silent, or the counts not the rows'.
await check("four groups in order, each box in one of them, and both counts on the rail", async () => {
  await until(async () => (await page.locator("#inboxworking .brow").count()) === 3);
  const heads = (await page.locator("#inboxlist .igroup .ibhead").allInnerTexts()).map(t => t.replace(/\s+/g, " ").toLowerCase());
  same(heads, ["needs you 3", "finished, waiting for you 3", "silent 2", "working now 3"], "the groups");
  same(await page.locator("#inboxneeds .qrow .from").allInnerTexts(), ["api-billing · api", "data-export · data", "mobile-login · mobile"], "needs you");
  same(await inGroup("inboxfinished"), ["api-limits", "web-checkout", "docs-intro"], "finished");
  same(await inGroup("inboxsilent"), ["infra-dns", "infra-old"], "silent");
  same(await inGroup("inboxworking"), ["web-search", "infra-backup", "mobile-push"], "working");
  same([await page.locator("#inboxcount").innerText(), await page.locator("#inboxdone").innerText()], ["3", "3"], "the rail's counts");
  same(await page.locator("#inboxsub").innerText(), "3 need you · 3 finished", "the headline");
  same(await page.title(), "(3) skein", "the tab's title, which counts what needs you alone");
});
// What would make this fail: a finished row without its last words, or with more than two lines of
// them; a silent box not saying for how long; a queued job's reason dropped; how long a box has
// worked taken from its last report.
await check("a finished box shows two lines of its last words, a silent one how long, a working one what and how long", async () => {
  const t = async name => (await row(name).innerText()).replace(/\s+/g, " ");
  if (!(await t("web-checkout")).includes("The checkout tests pass. I moved the address form")) throw new Error(await t("web-checkout"));
  if (!(await t("docs-intro")).includes("The model refused this turn.")) throw new Error(await t("docs-intro"));
  const lines = await row("web-checkout").locator(".btext").evaluate(e => e.clientHeight / parseFloat(getComputedStyle(e).lineHeight));
  if (Math.round(lines) !== 2) throw new Error(`${lines} lines of last words`);
  if (!(await t("infra-dns")).includes("no word for 47 min")) throw new Error(await t("infra-dns"));
  if (!(await t("infra-backup")).includes("Waiting to run cargo test: needs 4 cores, 1 is free")) throw new Error(await t("infra-backup"));
  if (!/Reading the push notification code/.test(await t("mobile-push")) || !(await t("mobile-push")).includes("3 min")) throw new Error(await t("mobile-push"));
});
// What would make this fail: the visit not asked of the server, its answer not read, everything or
// nothing marked, a working box marked, or a mark still there once its item was opened.
await check("what came since the last visit is marked new until it is opened", async () => {
  const marked = () => page.locator("#inboxlist [data-item]:has(.inew)").evaluateAll(els => els.map(e => e.dataset.item));
  const want = ["permission/api-billing/toolu_1", "question/data-export/q-1", "package/mobile-login/p-1", "turn/web-checkout", "turn/docs-intro", "turn/infra-dns", "turn/infra-old"];
  if (!(await until(async () => (await marked()).length === want.length))) throw new Error(`marked: ${JSON.stringify(await marked())}`);
  same(await marked(), want, "marked new");
  await row("web-checkout").click();
  if ((await marked()).includes("turn/web-checkout")) throw new Error("it is still new once opened");
});

console.log("\nthe item open");
// What would make this fail: the last words cut or their markdown shown raw; the reply sent into the
// box's terminal or without the finish it answers; the box still listed; or the next item not open.
await check("a finished box opens with its last words in full, and a reply to it is sent and takes it off the list", async () => {
  same(await ask(), "web-checkout has finished, and waits for your next word", "the item");
  const words = await detail.locator(".idlast").innerText();
  if (!words.includes("Shall I open the pull request?") || words.includes("**")) throw new Error(words);
  await page.keyboard.press("r");
  await page.keyboard.type("Yes, open it");
  await page.keyboard.press("Control+Enter");
  if (!(await until(() => sent.length === 1))) throw new Error("nothing was sent");
  same(last(), { where: "/api/boxes/web-checkout/say", body: { text: "Yes, open it", finish: "web-checkout-1" } }, "sent");
  if (!(await until(async () => (await row("web-checkout").count()) === 0))) throw new Error("the answered box is still listed");
  same(await line(), "Sent to web-checkout: Yes, open it It reads this within a few seconds. ×", "the sent line");
  same(await ask(), "docs-intro has finished, and waits for your next word", "the next item");
});
// What would make this fail: no way to dismiss, dismissing sending the box anything, or the rail's
// count not following.
await check("Dismiss takes a finished box off the list and sends it nothing", async () => {
  await detail.locator("[data-dismiss]").click();
  if (!(await until(async () => (await row("docs-intro").count()) === 0))) throw new Error("the dismissed box is still listed");
  same(last(), { where: "/api/boxes/docs-intro/set-aside", body: { finish: "docs-intro-1" } }, "sent");
  if (!(await line()).startsWith("Sent to web-checkout:")) throw new Error(`the sent line: ${await line()}`);
  same(await page.locator("#inboxdone").innerText(), "1", "the rail's count");
});
// What would make this fail: no field on a permission prompt; its words sent as the prompt's answer;
// the page not saying the prompt stays open; or the item closed by a message.
await check("words typed on a permission prompt go to the box, and the prompt stays open", async () => {
  await page.locator("#inboxneeds .qrow").first().click();
  const says = await detail.locator(".idwords").innerText();
  if (!says.includes("The request above stays open until you answer it.")) throw new Error(says);
  await page.locator("#inboxreply").fill("Why this branch?");
  await detail.locator("[data-reply]").click();
  if (!(await until(() => last().where === "/api/boxes/api-billing/say"))) throw new Error(`sent: ${JSON.stringify(last())}`);
  same(last().body, { text: "Why this branch?" }, "sent");
  if (!(await until(async () => (await line()).startsWith("Sent to api-billing: Why this branch? It reads this once it goes on.")))) throw new Error(await line());
  same([await ask(), await page.locator("#inboxreply").inputValue(), await detail.locator(".opt").count()], ["git push origin feat/billing", "", 2], "the prompt");
});
// What would make this fail: a question's typed words sent as a message beside it, or the page not
// saying they are its answer.
await check("words typed on a question are its answer, and the page says so", async () => {
  await page.locator("#inboxneeds .qrow").nth(1).click();
  await until(async () => (await detail.locator(".opt").count()) === 2);
  if (!(await detail.innerText()).includes("Your words are its answer.")) throw new Error(await detail.innerText());
  if (await detail.locator(".idwords").count()) throw new Error("a second field beside the answer's");
  await page.locator("#inboxreply").fill("Only for a year");
  await detail.locator("[data-reply]").click();
  if (!(await until(() => last().where === "/api/queue/quest"))) throw new Error(`sent: ${JSON.stringify(last())}`);
  same(last().body.answer, "Only for a year", "the answer");
  if (!(await until(async () => (await line()).startsWith("Sent to data-export: Only for a year")))) throw new Error(await line());
});
// What would make this fail: the wider approval first, or the pressed answer not said at the foot.
await check("the first answer key approves a package once, not for good", async () => {
  await page.locator("#inboxneeds .qrow", { hasText: "libvips" }).click();
  await until(async () => (await detail.locator(".opt").count()) === 3);
  await page.keyboard.press("1");
  if (!(await until(() => last().where === "/api/queue/pkg11"))) throw new Error(`sent: ${JSON.stringify(last())}`);
  same([last().body.approve, last().body.remember], [true, false], "approve, remember");
  if (!(await until(async () => (await line()).startsWith("Sent to mobile-login: Approve once")))) throw new Error(await line());
});
// What would make this fail: a working box's row with no item or no field, the text typed lost as
// the box finishes, or the item closed when its box moves to another group.
await check("a box keeps its open item and what was typed as it moves from working to finished", async () => {
  await row("mobile-push").click();
  await page.locator("#inboxreply").fill("half a thou");
  boxes = boxes.map(b => (b.name === "mobile-push" ? { ...b, state: "waiting", tier: 1, headline: "Read it all." } : b));
  queue = [...queue, { ...finished("mobile-push", 1, "Read it all."), headline: "Read it all." }];
  await page.evaluate(() => Promise.all([loadBoxes(), loadQueue()]));
  if (!(await until(async () => (await ask()) === "mobile-push has finished, and waits for your next word"))) throw new Error(await ask());
  same(await page.locator("#inboxreply").inputValue(), "half a thou", "the typed words");
  same(await page.locator("#inboxlist [data-item='turn/mobile-push']").count(), 1, "rows of the box");
});
// What would make this fail: the page left on "no longer waiting" as the box open in it asks, or the
// ask taking the place of words being typed to the box.
await check("a box open in the page that comes to need you opens its ask, unless words are being typed to it", async () => {
  const asks = (name, id) => ({ ...PACKAGE, name, id, ref: id, headline: `apt: ${id}` });
  const draw = () => page.evaluate(() => loadQueue());
  const before = queue;
  queue = [...before, asks("mobile-push", "typed")];
  await draw();
  if (!(await until(async () => (await detail.innerText()).includes("mobile-push needs you now. It is in the list, under Needs you.")))) throw new Error(await detail.innerText());
  await row("web-search").click();
  queue = [...before, asks("web-search", "libfoo")];
  await draw();
  if (!(await until(async () => (await detail.locator(".idask").count()) === 1 && (await ask()) === "apt: libfoo"))) throw new Error(await detail.innerText());
  queue = before;
  await draw();
  await row("mobile-push").click();
});

console.log("\nonly when they matter");
// What would make this fail: the hint fixed whatever is open, or shown where nothing is.
await check("the key hints are the ones that work on the item open", async () => {
  const hints = async () => (await page.locator("#inboxkeys span").allInnerTexts()).map(t => t.replace(/\s+/g, " "));
  same(await hints(), ["j k move", "r reply", "↵ open box"], "on a finished box");
  await page.locator("#inboxneeds .qrow").first().click();
  same(await hints(), ["j k move", "1 2 answer", "r reply", "↵ open box"], "on a permission prompt");
});
// What would make this fail: every gauge always drawn, a high one not, or no way to see the rest.
await check("the rail shows a gauge only when it is high, and the others when asked", async () => {
  const shown = () => page.locator("#gauges .gauge:visible .gk").allInnerTexts();
  same(await shown(), [], "with nothing high");
  // SKEIN-2097. What would make this fail: the button over the gauges, pushed up as one turns high.
  const button = () => page.locator("#gaugesmore").evaluate(e => Math.round(e.getBoundingClientRect().top));
  const at = await button();
  gauges = { ...gauges, mem_used: 27000 };
  await page.evaluate(() => loadMachine());
  if (!(await until(async () => (await shown()).length === 1))) throw new Error(`shown: ${JSON.stringify(await shown())}`);
  same(await shown(), ["Mem"], "with memory at 82%");
  same(await button(), at, "where All gauges is, once one is high");
  await page.locator("#gaugesmore").click();
  same((await shown()).length, 5, "all of them");
  await page.locator("#gaugesmore").click();
});

console.log("\nnothing waiting");
// What would make this fail: "nothing waiting" said over finished boxes, or Working now left out.
await check("with only finished boxes the Inbox says nothing needs you, and how many wait for a word", async () => {
  queue = queue.filter(r => r.source === "box" && r.name !== "api-billing");
  boxes = boxes.filter(b => b.name !== "api-billing");
  await page.evaluate(() => Promise.all([loadBoxes(), loadQueue()]));
  if (!(await until(async () => (await page.locator(".icalm").count()) === 1))) throw new Error("no calm words");
  const calm = await page.locator(".icalm").innerText();
  if (!calm.includes("Nothing needs you right now.") || !calm.includes("2 boxes have finished and wait for your next word.")) throw new Error(calm);
  same([await page.locator("#inboxsub").innerText(), await page.title()], ["2 finished", "skein"], "the headline and the title");
});

// SKEIN-2103. What would make this fail: a box whose session ended opening without how to start it
// again, or with the same words a second time as what it was doing.
await check("a box whose session has ended opens with what starts it again, said once", async () => {
  await row("infra-old").click();
  same(await ask(), "infra-old has gone silent", "the item");
  const said = await detail.innerText();
  if (said.split("Its session has ended: open the box's terminal to start it again.").length !== 2) throw new Error(said);
});

console.log("\nheld for a used-up limit");
// SKEIN-2191. What would make this fail: the sent line without the reset's time; what the box holds not
// said on its item or on its page, or a name of it read as markup; a line made up for a box that says
// nothing; or one left up once the box has read them.
await check("what a used-up limit holds is said with when it resets, on the item and on the box, until it is read", async () => {
  const at = secs => { const d = new Date((Date.now() + secs * 1000)); return { iso: d.toISOString(), secs: Math.floor(d / 1000), says: `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}` }; };
  const reset = at(2 * 3600), early = at(4 * MIN);
  await page.route("**/api/fleet/claude-limits", r => r.fulfill(json({ five_hour: { used_percentage: 100, resets_at: reset.secs, from_box: "web-search", read_at: reset.secs - 7200 }, seven_day: null })));
  await until(() => page.evaluate(() => !!NX.limits));
  await row("mobile-push").click();
  same(await detail.locator(".idfact", { hasText: "Waiting" }).count(), 0, "for a box that says nothing");
  await page.evaluate(() => openBox("mobile-push"));
  same(await page.locator("#boxdetail").count(), 0, "on its page");
  const held = mail => { boxes = boxes.map(b => (b.name === "mobile-push" ? { ...b, held_mail: mail } : b)); return page.evaluate(() => loadBoxes()); };
  await held({ until: reset.iso, tried: early.iso, yours: 1, skein: 0, boxes: [{ name: "<i>api</i>", n: 1 }], others: 0 });
  const says = `2 messages wait until ${reset.says}: yours, and one from <i>api</i>. The box tries yours at ${early.says}, in case the limit is gone by then.`;
  if (!(await until(async () => (await page.locator("#boxdetail").count()) === 1))) throw new Error("the box's page says nothing");
  same(await page.locator("#boxdetail").innerText(), says, "the box's page");
  await page.evaluate(() => go("inbox"));
  await row("mobile-push").click();
  same(await detail.locator(".idfact", { hasText: "Waiting" }).locator(".v").innerText(), says, "its item");
  await held(undefined);
  if (!(await until(async () => (await detail.locator(".idfact", { hasText: "Waiting" }).count()) === 0))) throw new Error("still said once they are read");
  await page.locator("#inboxreply").fill("Go on");
  await detail.locator("[data-reply]").click();
  if (!(await until(async () => (await line()) === `Sent to mobile-push: Go on It reads this when your Claude limit resets, at ${reset.says}. ×`))) throw new Error(await line());
});

console.log("\nStop");
// What would make this fail: a working box stopped on the first press, the question without what it
// costs, Cancel stopping it, or an idle box asked about.
await check("Stop asks first of a box at work, and stops an idle one at once", async () => {
  const stops = [];
  await page.route("**/api/boxes/*/stop", r => { stops.push(new URL(r.request().url()).pathname.split("/")[3]); return r.fulfill(json({ ok: true })); });
  await page.evaluate(() => { openBox("web-search"); if (!boxSetOpen) toggleBoxSettings(); });
  // Its terminal takes the focus as it opens, on the next frame.
  await until(() => page.evaluate(() => document.activeElement?.className === "xterm-helper-textarea"));
  await page.locator("#bsstop").click();
  const asked = await page.locator("#bsstopask").innerText();
  if (!asked.includes("Stop web-search?") || !asked.includes("cuts off what the agent is doing right now")) throw new Error(asked);
  same(await page.evaluate(() => document.activeElement.id), "bsstopno", "the focus");
  await page.locator("#bsstopno").click();
  same([await page.locator("#bsstopask").count(), stops], [0, []], "after Cancel");
  await page.locator("#bsstop").click();
  await page.locator("#bsstopyes").click();
  if (!(await until(() => stops.length === 1))) throw new Error("Stop box did not stop it");
  await page.evaluate(() => openBox("api-limits"));
  await until(() => page.evaluate(() => boxEnd.name === "api-limits"));
  await page.locator("#bsstop").click();
  if (!(await until(() => stops.length === 2))) throw new Error(`stopped: ${JSON.stringify(stops)}`);
  same(stops, ["web-search", "api-limits"], "stopped");
  await page.evaluate(() => toggleBoxSettings());
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "inboxgroups-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

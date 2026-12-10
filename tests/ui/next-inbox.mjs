// The Inbox at /next (SKEIN-1589), in a real browser against a real `skein-server` reading a real
// drop-box: everything waiting on the owner in the server's order, the selected item beside the
// list with what led up to it and its answers, an answer pressed and recorded, a narrow window
// opening the item as a panel over the list, and the calm page once nothing waits.
//
// # The fixture
//
// One placed box, `alpha-main` of repo `alpha`, with a Claude conversation record where the
// transcript route reads it (`<home>/boxes/<box>/claude-projects/…`). The box asked a question ten
// minutes ago (`asks::requests_dir`) and a package seven minutes ago (`substrate::requests_dir`),
// and had a question answered earlier today (the host's record under `<home>/asks/<box>/`). Its
// record holds three messages before the question and one after it, which must not be shown.
//
// # How each check was made to fail
//
// See the "What would make this fail" line on each.
//
//   node tests/ui/next-inbox.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "i".repeat(64);
const FLEET = "skein-inbox-fleet";
const BOX = "alpha-main";
const min = 60 * 1000;
const now = Date.now();
const iso = ms => new Date(ms).toISOString();
const ASKED = iso(now - 10 * min);
// Earlier today, in the reader's own day: an hour ago, or half the day so far when the run is
// less than two hours after midnight, so "Answered today" does not depend on the clock.
const midnight = new Date(now); midnight.setHours(0, 0, 0, 0);
const EARLIER_TODAY = iso(now - Math.min(60 * min, (now - midnight.getTime()) / 2));

const root = freshFixture(fixtureRoot(), "skein-next-inbox");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.writeFileSync(path.join(home, "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "/src/alpha", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
const bin = path.join(root, "bin");
fs.mkdirSync(bin);
const sbx = path.join(bin, "sbx");
writeExecutable(sbx, "#!/bin/bash\ncase \"$1\" in\n  ls) echo '[]'; exit 0 ;;\nesac\nexit 0\n");
fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
fs.mkdirSync(path.join(fleet, BOX), { recursive: true });
const listener = net.createServer(c => c.destroy());
await new Promise(res => listener.listen(path.join(fleet, BOX, "session.sock"), res));

// The question, with markup in its text and in a label, and the package.
const asked = path.join(fleet, ".skein", "asks", "requests", BOX);
fs.mkdirSync(asked, { recursive: true });
const putAsk = (id, body) => fs.writeFileSync(path.join(asked, `${id}.json`), JSON.stringify({ id, box: BOX, ...body }));
putAsk("q-00000001", {
  question: "Should the enclave tests run against <b>staging</b> or the local stub?",
  options: ["Staging", "<i>Local</i> stub"], asked: ASKED,
});
const packages = path.join(fleet, ".skein", "substrate", "requests", BOX);
fs.mkdirSync(packages, { recursive: true });
fs.writeFileSync(path.join(packages, "p-00000001.json"), JSON.stringify({
  id: "p-00000001", box: BOX, kind: "apt", packages: ["libvips-dev"], why: "the thumbnail tests need it",
  asked: iso(now - 7 * min), state: "pending",
}));
// Answered earlier today: the box's file, and the host's record of the answer.
putAsk("q-00000000", { question: "Keep the old endpoint for one release?", options: ["Yes", "No"], asked: iso(now - 2 * 60 * min) });
fs.mkdirSync(path.join(home, "asks", BOX), { recursive: true });
fs.writeFileSync(path.join(home, "asks", BOX, "q-00000000.json"), JSON.stringify({
  id: "q-00000000", box: BOX, question: "Keep the old endpoint for one release?", options: ["Yes", "No"],
  asked: iso(now - 2 * 60 * min), state: "answered", answer: "Yes", decided: EARLIER_TODAY,
}));
// The box's conversation: three steps before the question, one after.
const records = path.join(home, "boxes", BOX, "claude-projects", "-work");
fs.mkdirSync(records, { recursive: true });
const line = (type, at, content) => JSON.stringify({ type, timestamp: iso(at), message: { role: type, content } });
fs.writeFileSync(path.join(records, "s-1.jsonl"), [
  line("user", now - 14 * min, "write the attestation tests"),
  line("assistant", now - 13 * min, [{ type: "tool_use", name: "Bash", input: { command: "cargo test -p enclave attest" } }]),
  line("assistant", now - 11 * min, [{ type: "text", text: "3 cases fail: <no signer> on this branch" }]),
  line("assistant", now - 5 * min, [{ type: "text", text: "AFTER THE ASK" }]),
].join("\n") + "\n");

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
    PATH: `${bin}:${process.env.PATH}`,
    // Set and empty, so a server started inside a box does not add that box to the fixture's fleet.
    SKEIN_SELF: "",
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const rows = () => page.locator("#inboxlist .qrow .qtext").allInnerTexts();
const detail = page.locator("#inboxdetail");
const hostAnswer = () => {
  const f = path.join(home, "asks", BOX, "q-00000001.json");
  return fs.existsSync(f) ? JSON.parse(fs.readFileSync(f, "utf8")) : null;
};
const mail = () => {
  const dir = path.join(home, "boxes", BOX, "inbox");
  return fs.existsSync(dir) ? fs.readdirSync(dir).map(f => JSON.parse(fs.readFileSync(path.join(dir, f), "utf8")).body) : [];
};

await page.goto(`${base}/next?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

console.log("\nthe list");
// What would make this fail: the Inbox drawing every queue row (a working box is one), not
// keeping the server's order (oldest first among what needs you, a failed check after them since
// it has no age), or the rail and the tab counting something else.
await check("the Inbox lists the question, the package and the fixture's failed checks, and the rail counts them", async () => {
  await until(async () => (await rows()).length === 4);
  const got = await rows();
  const want = ["Should the enclave tests run against <b>staging</b> or the local stub?", "apt: libvips-dev"];
  if (JSON.stringify(got.slice(0, 2)) !== JSON.stringify(want)) throw new Error(`rows: ${JSON.stringify(got)}`);
  const tags = await page.locator("#inboxlist .qrow .tag").allInnerTexts();
  if (JSON.stringify(tags.map(t => t.toLowerCase())) !== JSON.stringify(["question", "package", "failed check", "failed check"])) {
    throw new Error(`tags: ${JSON.stringify(tags)}`);
  }
  const count = await page.locator("#inboxcount").innerText();
  if (count !== "4") throw new Error(`the rail counts ${count}`);
  if (await page.title() !== "(4) skein") throw new Error(`the tab is titled ${await page.title()}`);
});
// What would make this fail: a failed check's diagnosis drawn as the report's bare clause (no full
// stop), its fix not in the list row, or the fix in the row and in the detail differing — the row
// is drawn from the queue's own `fix` and the detail from the same item, so they must agree.
await check("each failed check reads as a sentence, with what clears it in the list and beside it", async () => {
  const setup = page.locator("#inboxlist .qrow").filter({ has: page.locator(".tag.bad") });
  if (await setup.count() !== 2) throw new Error(`${await setup.count()} failed-check rows`);
  for (let i = 0; i < 2; i++) {
    const r = setup.nth(i);
    const text = await r.locator(".qtext").innerText();
    if (!/[.!?]$/.test(text)) throw new Error(`not a sentence: ${JSON.stringify(text)}`);
    const fix = await r.locator(".qfix").innerText();
    if (!fix.startsWith("To clear it: ") || fix.length < 20) throw new Error(`the row's fix: ${JSON.stringify(fix)}`);
    await r.click();
    await until(async () => (await detail.locator(".idask").innerText().catch(() => "")) === text);
    const ask = await detail.locator(".idask").innerText();
    if (ask !== text) throw new Error(`the detail reads ${JSON.stringify(ask)}, the row ${JSON.stringify(text)}`);
    const clears = await detail.locator(".idwhy").filter({ hasText: "What clears it" }).locator("span").nth(1).innerText();
    if (`To clear it: ${clears}` !== fix) throw new Error(`the detail's fix ${JSON.stringify(clears)} is not the row's ${JSON.stringify(fix)}`);
  }
  await page.locator("#inboxlist .qrow").first().click();
});
// The fixture's two failed checks (its placement record is unstamped, and it has no hooks) cannot
// be answered from here, so from now on the page is shown the queue without them: the rest of the
// suite is about requests, and the calm page needs a queue with nothing in it.
await page.route("**/api/queue", async route => {
  const res = await route.fetch();
  const body = await res.json();
  body.waiting = body.waiting.filter(r => r.source !== "setup");
  await route.fulfill({ response: res, json: body });
});
await page.evaluate(() => loadQueue());
await until(async () => (await rows()).length === 2);

console.log("\nthe selected item");
// What would make this fail: the question drawn without `esc` (a <b> element appears), or the
// options not read from the question's own record.
await check("the first item is open beside the list, in the box's words as plain text", async () => {
  await until(async () => (await detail.locator(".opt").count()) === 2);
  const ask = await detail.locator(".idask").innerText();
  if (ask !== "Should the enclave tests run against <b>staging</b> or the local stub?") throw new Error(`ask: ${ask}`);
  if (await detail.locator(".idask b, .opt i").count()) throw new Error("markup the box wrote was rendered");
  const labels = (await detail.locator(".opt .ot").allInnerTexts()).map(t => t.replace(/\s+/g, " ").trim());
  if (JSON.stringify(labels) !== JSON.stringify(["1 Staging", "2 <i>Local</i> stub"])) throw new Error(`labels: ${JSON.stringify(labels)}`);
  if (!(await detail.locator("#inboxreply").isVisible())) throw new Error("no reply field");
});
// What would make this fail: the steps not read with `before=` (the message after the ask shows),
// or not read at all.
await check("leading up to this is the box's last steps before it asked, and nothing after", async () => {
  await until(async () => (await detail.locator(".idstep .x").count()) === 3);
  const steps = await detail.locator(".idstep .x").allInnerTexts();
  const want = ["write the attestation tests", "Bash(cargo test -p enclave attest)", "3 cases fail: <no signer> on this branch"];
  if (steps.length !== 3 || steps[0] !== want[0] || !steps[1].startsWith("Bash") || steps[2] !== want[2]) {
    throw new Error(`steps: ${JSON.stringify(steps)}`);
  }
});
// What would make this fail: Answered today not read from the decided questions, or a decision
// placed by when it was asked rather than when it was answered.
await check("answered today lists the question answered earlier today", async () => {
  await until(async () => (await page.locator("#inboxtoday .irow").count()) === 1);
  const t = await page.locator("#inboxtoday .irow").innerText();
  if (!/Answered "Yes"/.test(t) || !/old endpoint/.test(t)) throw new Error(`today: ${t}`);
});

console.log("\na narrow window");
// What would make this fail: the media query not hiding the pane, or a click not opening it as a
// panel; Escape not closing it.
await check("at 820px the item opens as a panel over the list, and Escape closes it", async () => {
  await page.setViewportSize({ width: 820, height: 900 });
  await page.waitForTimeout(200);
  if (await detail.isVisible()) throw new Error("the pane is beside a narrow list before anything was opened");
  await page.locator("#inboxlist .qrow").nth(1).click();
  if (!(await until(() => detail.isVisible(), 2000))) throw new Error("the click did not open the panel");
  const over = await page.evaluate(() => getComputedStyle(document.getElementById("inboxdetail")).position);
  if (over !== "absolute") throw new Error(`the panel is ${over}, not over the list`);
  if ((await detail.locator(".idask").innerText()) !== "apt: libvips-dev") throw new Error("the panel shows the wrong item");
  await page.keyboard.press("Escape");
  if (!(await until(async () => !(await detail.isVisible()), 2000))) throw new Error("Escape left the panel open");
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.locator("#inboxlist .qrow").first().click();
});

console.log("\nanswering");
// What would make this fail: the answer sent with the label's text changed, the question not
// echoed (the route refuses), or the route's answer not reaching the box's inbox.
await check("pressing an offered answer records it and the box's inbox gets it", async () => {
  await detail.locator(".opt", { hasText: "Local" }).click();
  if (!(await until(() => hostAnswer()?.state === "answered"))) throw new Error("no answer was recorded");
  if (hostAnswer().answer !== "<i>Local</i> stub") throw new Error(`recorded: ${hostAnswer().answer}`);
  if (!(await until(() => mail().some(b => b.includes("q-00000001"))))) throw new Error(`mail: ${JSON.stringify(mail())}`);
});
// What would make this fail: the answered item left in the list (the queue's cache not dropped),
// or the selection not moving to the next item.
await check("the answered question leaves the list and the package is selected", async () => {
  if (!(await until(async () => (await rows()).length === 1))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  if ((await detail.locator(".idask").innerText()) !== "apt: libvips-dev") throw new Error("the package is not selected");
  if (!(await until(async () => (await page.locator("#inboxtoday .irow").count()) === 2))) throw new Error("answered today did not gain it");
});
// What would make this fail: the number keys not wired, or `3` not the package's Deny.
await check("the 3 key denies the package, as its third answer", async () => {
  await until(async () => (await detail.locator(".opt").count()) === 3);
  await page.locator("body").click({ position: { x: 600, y: 860 } }).catch(() => {});
  await page.keyboard.press("3");
  const state = async () => page.evaluate(async () => {
    const r = await fetch("/api/fleet/substrate");
    return ((await r.json()).find(x => x.id === "p-00000001") || {}).state;
  });
  if (!(await until(async () => (await state()) === "denied"))) throw new Error(`the package is ${await state()}`);
});

console.log("\nnothing waiting");
// What would make this fail: the empty list drawn as a blank pane or a bare "nothing", or the
// count left on the rail and the tab.
await check("with nothing waiting the Inbox says so, with what was answered today", async () => {
  if (!(await until(async () => (await page.locator(".icalm").count()) === 1))) throw new Error("no calm page");
  const text = await page.locator("#inboxlist").innerText();
  if (!text.includes("Nothing needs you right now.")) throw new Error(text);
  if (!(await until(async () => (await page.locator("#inboxtoday .irow").count()) === 3))) {
    throw new Error(`answered today: ${await page.locator("#inboxtoday").innerText().catch(() => "")}`);
  }
  if (await page.locator("#inboxcount").isVisible()) throw new Error("the rail still shows a count");
  if (await page.title() !== "skein") throw new Error(`the tab is titled ${await page.title()}`);
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "inbox-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
if (process.env.SKEIN_INBOX_SHOT) await page.screenshot({ path: process.env.SKEIN_INBOX_SHOT }).catch(() => {});
await browser.close();
listener.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

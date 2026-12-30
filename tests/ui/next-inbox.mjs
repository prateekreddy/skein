// The Inbox at /next (SKEIN-1589), in a real browser against a real `skein-server` reading a real
// outbox: everything waiting on the owner in the server's order, the selected item beside the
// list with what led up to it and its answers, an answer pressed and recorded, a narrow window
// opening the item as a panel over the list, and the calm page once nothing waits.
//
// # The fixture
//
// One placed box, `alpha-main` of repo `alpha`, with a Claude conversation record where the
// transcript route reads it (`<home>/boxes/<box>/claude-projects/…`). The box asked a question ten
// minutes ago (`outbox::box_outbox_dir`) and a package seven minutes ago (`substrate::substrate_dir`),
// and had a question answered earlier today (the host's record under `<home>/asks/<box>/`). Its
// record holds three messages before the question and two after it, which must not be shown: the
// second is the person's next prompt, a turn of its own, so the box has moved on from the question
// and its answer is late (`transcript::moved_on_since`, SKEIN-1634).
//
// # How each check was made to fail
//
// See the "What would make this fail" line on each.
//
// The permission prompts and the identity question at the end are faked in the BROWSER: a prompt is
// offered only while the box's engine is beating with the session that filed it
// (`permask::fleet_prompts`), and the identity question needs repos added against GitHub. Their
// rows' shape is the Rust tests' (`queue::tests::a_permission_prompt_is_one_row_with_what_its_answer_echoes`);
// what is under test here is what the PAGE draws and sends.
//
//   node tests/ui/next-inbox.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamAskedAgain, streamFromRoutes } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "i".repeat(64);
const FLEET = "skein-inbox-fleet";
const BOX = "alpha-main";
const min = 60 * 1000;
const now = Date.now();
const iso = ms => new Date(ms).toISOString();
const ASKED = iso(now - 10 * min);
// **The reader's day is pinned for the whole run** (SKEIN-1978). "Answered today" is the reader's
// day, the page's clock in the page's zone, and every decision in it carries real time: the
// fixture's, the server's, and the routes' below. A run that straddled the reader's midnight had its
// fixture's answer on one day and the page's "today" on the next. The page is opened in a whole-hour
// zone (`Etc/GMT…`) where the run sits at about noon, so no midnight falls within eleven hours of
// it, and "earlier today" is an hour before the page's start, the same day in that zone.
//
// `SKEIN_UI_INBOX_CLOCK` is for proving it: a number of seconds, and the page's clock is started
// that many seconds before the next whole hour, with Playwright's clock (`page.clock.install`), and
// runs on from there. Where that hour is the reader's midnight (a `TZ` that makes it so), the run
// straddles it within its first seconds; the zone chosen here puts it at noon instead. The page's
// clock stays within the hour of the real one, so the decisions made at real time during the run
// are the page's day too.
const clockAt = process.env.SKEIN_UI_INBOX_CLOCK || "";
const HOUR = 60 * min;
const pageStart = (() => {
  if (!clockAt) return now;
  if (!/^\d+$/.test(clockAt) || +clockAt >= 3600) throw new Error(`SKEIN_UI_INBOX_CLOCK=${clockAt}: give whole seconds before the hour, under 3600`);
  return (Math.floor(now / HOUR) + 1) * HOUR - +clockAt * 1000;
})();
const DAY = 24 * HOUR;
const noonOffset = Math.round(12 - (((now + pageStart) / 2) % DAY) / (60 * min));   // hours east of UTC
const ZONE = noonOffset === 0 ? "Etc/GMT" : `Etc/GMT${noonOffset > 0 ? "-" : "+"}${Math.abs(noonOffset)}`;
const EARLIER_TODAY = iso(pageStart - 60 * min);

const root = freshFixture(fixtureRoot(), "skein-next-inbox");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
// The tracker: repo `alpha` claims work through connection `t`, a gateway on this machine that
// answers a mint, a tool call and a revocation, and keeps what it was asked (SKEIN-1375).
const PROJECT = "5b00388b-e528-4770-94f5-c0e9dccfcfb5";
const gatewayAsked = [];
const gateway = http.createServer((req, res) => {
  let body = "";
  req.on("data", c => { body += c; });
  req.on("end", () => {
    gatewayAsked.push({ method: req.method, url: req.url, auth: req.headers.authorization || "", body });
    const answer = req.method === "POST" && req.url === "/v1/agent-tokens" ? { token: "skein-test-answers-fake", agent: "pro/.skein-answers" }
      : req.url === "/v1/tools/call" ? { content: [{ type: "text", text: "{\"id\":\"c-1\"}" }] }
      : { revoked: "pro/.skein-answers" };
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify(answer));
  });
});
await new Promise(r => gateway.listen(0, "127.0.0.1", r));
fs.writeFileSync(path.join(home, "connections.json"), JSON.stringify([{ id: "t", label: "T", gateway_url: `http://127.0.0.1:${gateway.address().port}` }]));
fs.mkdirSync(path.join(home, "private", "tokens"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "tokens", "t"), "skein-test-plane-secret", { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "/src/alpha", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: PROJECT, sync_connection: "t", review_queue: false,
}]));
fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
fs.mkdirSync(path.join(fleet, BOX), { recursive: true });
const listener = net.createServer(c => c.destroy());
await new Promise(res => listener.listen(path.join(fleet, BOX, "session.sock"), res));

// The question, with markup in its text and in a label, and the package.
const asked = path.join(fleet, ".skein", "outbox", BOX);
fs.mkdirSync(asked, { recursive: true });
const putAsk = (id, { asked: at, ...body }) => fs.writeFileSync(path.join(asked, `${id}.json`),
  JSON.stringify({ schema: 1, id, kind: "question", at, body }));
putAsk("q-00000001", {
  question: "Should the enclave tests run against <b>staging</b> or the local stub?",
  options: ["Staging", "<i>Local</i> stub"], recommended: "<i>Local</i> stub", item: "SKEIN-42", asked: ASKED,
});
fs.writeFileSync(path.join(asked, "p-00000001.json"), JSON.stringify({
  schema: 1, id: "p-00000001", kind: "package", at: iso(now - 7 * min),
  body: { manager: "apt", packages: ["libvips-dev"], why: "the thumbnail tests need it" },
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
const line = (type, at, content, promptId) => JSON.stringify({ type, timestamp: iso(at), promptId, message: { role: type, content } });
fs.writeFileSync(path.join(records, "s-1.jsonl"), [
  line("user", now - 14 * min, "write the attestation tests", "p-attest"),
  line("assistant", now - 13 * min, [{ type: "tool_use", name: "Bash", input: { command: "cargo test -p enclave attest" } }]),
  line("assistant", now - 11 * min, [{ type: "text", text: "3 cases fail: <no signer> on this branch" }]),
  line("assistant", now - 5 * min, [{ type: "text", text: "AFTER THE ASK" }]),
  line("user", now - 4 * min, "now look at the docs", "p-docs"),
].join("\n") + "\n");

// The narrow window a failed check left, the list as the server has it, and its first item selected.
const { check, report } = ledger({ putBack: async () => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.evaluate(async () => {
    go("inbox");
    await loadQueue();
    document.querySelector("#inboxlist .qrow")?.click();
  });
} });
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, timezoneId: ZONE });
if (clockAt) await page.clock.install({ time: pageStart });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const rows = () => page.locator("#inboxlist .qrow .qtext").allInnerTexts();
// The answers offered, read in one step: a locator finds them and reads them in two, and one the page
// drew again in between reads without its layout, as "1Deny".
const answerLabels = () => detail.evaluate(d => [...d.querySelectorAll(".opt .ot")].map(o => o.innerText.replace(/\s+/g, " ").trim()));
const detail = page.locator("#inboxdetail");
const hostAnswer = () => {
  const f = path.join(home, "asks", BOX, "q-00000001.json");
  return fs.existsSync(f) ? JSON.parse(fs.readFileSync(f, "utf8")) : null;
};
const mail = () => {
  const dir = path.join(home, "boxes", BOX, "inbox");
  // Not a `.` name: that is a letter still being written, which is renamed before it can be read.
  return fs.existsSync(dir) ? fs.readdirSync(dir).filter(f => !f.startsWith(".")).map(f => JSON.parse(fs.readFileSync(path.join(dir, f), "utf8")).body) : [];
};

// The routes this suite stubs, through the event stream the page draws them from (lift.mjs).
await streamFromRoutes(page);
await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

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
  // The headline is the real server's standing: setup is incomplete, and it counts the same four.
  const sub = await page.locator("#inboxsub").innerText();
  if (sub !== "2 failed checks · 4 need you") throw new Error(`the headline reads ${sub}`);
});
// What would make this fail: a failed check's diagnosis drawn as the report's bare clause (no full
// stop), its fix not in the list row, or the fix in the row and in the detail differing — the row
// is drawn from the queue's own `fix` and the detail from the same item, so they must agree; or the
// detail not saying what leaving it costs, which the queue carries as `if_declined` (SKEIN-1839).
await check("each failed check reads as a sentence, with what clears it in the list and beside it, and what leaving it costs", async () => {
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
    // What leaving it costs, the check's own `if_declined` (SKEIN-1839).
    const stops = detail.locator(".idwhy").filter({ hasText: "What it stops" });
    const cost = (await stops.count()) ? await stops.locator("span").nth(1).innerText() : "";
    if (cost.length < 40) throw new Error(`the detail does not say what leaving ${JSON.stringify(text)} costs: ${JSON.stringify(cost)}`);
  }
  await page.locator("#inboxlist .qrow").first().click();
});
// SKEIN-1764. The page's clock is moved fifty minutes on and nothing else happens: no event, no
// fetch. What would make this fail: nothing re-drawing the ages between events (`tickAges`), an age
// drawn without the moment its list arrived, or the tick re-drawing the list rather than its words
// (the row would be a new element, and the focus on it gone).
await check("an age moves on its own with no event, and nothing else is re-drawn", async () => {
  const age = page.locator("#inboxlist .qrow .age").first();
  const asked = detail.locator(".idhead .dim").first();
  const before = await age.innerText();
  if (!/^[1-5][0-9]m ago$/.test(before)) throw new Error(`the question's age reads ${JSON.stringify(before)}`);
  if (!/asked [1-5][0-9]m ago/.test(await asked.innerText())) throw new Error(`the detail says ${await asked.innerText()}`);
  // No read of the queue answers while the tick is watched: a read is an event, and it brings the
  // server's own age back (10m), which is right and is not what this check is about. Each read is
  // held at the route and let through afterwards.
  let letThrough;
  const held = new Promise(r => { letThrough = r; });
  const holdQueue = async route => { await held; await route.fallback().catch(() => {}); };
  await page.route("**/api/queue", holdQueue);
  await page.evaluate(() => {
    const row = document.querySelector("#inboxlist .qrow");
    row.focus();
    window.__agedRow = row;
    // The moment each list arrived is moved 50 minutes into the past, rather than the page's clock
    // into the future: in the page's own record (any re-draw, a git-grants refresh say, stamps its
    // ages from it again) and in the ages already drawn.
    window.__agePast = () => {
      const past = 50 * 60 * 1000;
      NX.queueAt -= past;
      if (NX.boxesAt) NX.boxesAt -= past;
      for (const el of document.querySelectorAll("[data-age-at]")) el.dataset.ageAt = String(Number(el.dataset.ageAt) - past);
      window.__agedAt = NX.queueAt;
    };
    window.__agePast();
  });
  // A read of the queue sent before the hold was in place is not held, and can land after the
  // move: it stamps the queue's arrival as now, which is an event and the server's own 10m again
  // (CI, ci/2692e4f4). Such a landing is seen by NX.queueAt no longer being the moved value, and the
  // move is made again over what it drew; a read sent after the hold never lands until the end.
  const settled = async () => {
    await page.evaluate(() => { if (NX.queueAt !== window.__agedAt) window.__agePast(); });
    return (await age.innerText()) === "1h ago";
  };
  try {
    if (!(await until(settled, 5000))) throw new Error(`the age still reads ${await age.innerText()}`);
    if (!/asked 1h ago/.test(await asked.innerText())) throw new Error(`the detail still says ${await asked.innerText()}`);
    const kept = await page.evaluate(() => document.querySelector("#inboxlist .qrow") === window.__agedRow
      && document.activeElement === window.__agedRow);
    if (!kept) throw new Error("the list was re-drawn to move an age, so the focus on its row was lost");
  } finally {
    letThrough();
    await page.unroute("**/api/queue", holdQueue);
  }
  // A read that says the same thing but for its ages leaves the row, and the focus on it, alone
  // (ibPut): each read stamps its own arrival into every age, and a list compared whole was
  // replaced on every read, which is what the full tier caught as a 10m that came back.
  await page.evaluate(() => loadQueue());
  const keptOverRead = await page.evaluate(() => document.querySelector("#inboxlist .qrow") === window.__agedRow
    && document.activeElement === window.__agedRow);
  if (!keptOverRead) throw new Error("a read of the queue that changed only the ages re-drew the list, and the focus on its row was lost");
  if (!(await until(async () => /^[1-5][0-9]m ago$/.test(await age.innerText()), 3000))) throw new Error(`after the read the age reads ${await age.innerText()}, not the server's own`);
});
// The fixture's two failed checks (its placement record is unstamped, and it has no hooks) cannot
// be answered from here, so from now on the page is shown the queue without them: the rest of the
// suite is about requests, and the calm page needs a queue with nothing in it. The server's standing
// counted them as its `faults`, so they are taken out of it too, and what is left is the server's
// own count of the rest (`queue::Standing`, SKEIN-1961).
await page.route("**/api/queue", async route => {
  const res = await route.fetch();
  const body = await res.json();
  body.waiting = body.waiting.filter(r => r.source !== "setup");
  const s = body.standing || {};
  if (s.standing === "setup-incomplete") {
    const rest = s.rows - s.faults;
    body.standing = rest > 0 ? { standing: "needs-you", rows: rest } : { standing: "calm" };
  }
  await route.fulfill({ response: res, json: body });
});
await page.evaluate(() => loadQueue());
await until(async () => (await rows()).length === 2);

console.log("\nthe selected item");
// What would make this fail: the question drawn without `esc` (a <b> element appears), or the
// options not read from the question's own record; the box's recommendation (its second option)
// not put first or not marked (SKEIN-1375).
await check("the first item is open beside the list, in the box's words as plain text, its recommendation first", async () => {
  await until(async () => (await detail.locator(".opt").count()) === 2);
  const ask = await detail.locator(".idask").innerText();
  if (ask !== "Should the enclave tests run against <b>staging</b> or the local stub?") throw new Error(`ask: ${ask}`);
  if (await detail.locator(".idask b, .opt i").count()) throw new Error("markup the box wrote was rendered");
  const labels = await answerLabels();
  if (JSON.stringify(labels) !== JSON.stringify(["1 <i>Local</i> stub", "2 Staging"])) throw new Error(`labels: ${JSON.stringify(labels)}`);
  const marked = await detail.locator(".opt.rec").allInnerTexts();
  if (marked.length !== 1 || !/<i>Local<\/i> stub/.test(marked[0]) || !/Recommended/.test(marked[0])) {
    throw new Error(`marked: ${JSON.stringify(marked)}`);
  }
  if (!(await detail.locator("#inboxreply").isVisible())) throw new Error("no reply field");
});
// SKEIN-1375. What would make this fail: the item not read from the question's record, or drawn
// on neither the item nor its row.
await check("the question names its tracker item, in its row and beside it, and says the answer goes there", async () => {
  if (!(await until(async () => (await detail.locator(".iditem").count()) === 1))) throw new Error("no item beside the question");
  const said = (await detail.locator(".iditem").innerText()).replace(/\s+/g, " ");
  if (!said.includes("SKEIN-42. Your answer is posted there as a comment as well.")) throw new Error(`item: ${said}`);
  const from = await page.locator("#inboxlist .qrow").first().locator(".from").innerText();
  if (from !== "alpha-main · alpha · SKEIN-42") throw new Error(`from: ${from}`);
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
// What would make this fail: a failed read kept as the answer, so the item says it for ever.
await check("steps that could not be read are read again by themselves", async () => {
  let fail = true;
  const down = r => fail ? r.fulfill({ status: 500, contentType: "text/plain", body: "no" }) : r.fallback();
  await page.route(`**/api/boxes/${BOX}/transcript?*`, down);
  try {
    await page.evaluate(() => { IB.steps.delete(IB.sel); renderInbox(); });
    const says = () => detail.locator(".idsteps").innerText();
    if (!(await until(async () => (await says()).startsWith("Could not read the box's conversation.")))) throw new Error(`it says ${await says()}`);
    fail = false;
    if (!(await until(async () => (await detail.locator(".idstep .x").count()) === 3, 12000))) throw new Error(`it still says ${await says()}`);
  } finally { await page.unroute(`**/api/boxes/${BOX}/transcript?*`, down); }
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
// SKEIN-2123. What would make this fail: only a phone's list saying so, while the panel, and the line
// in it, close with the ask; or the line kept once the person left the Inbox.
await check("at 820px an ask that goes while its panel is open is said on the list", async () => {
  await page.setViewportSize({ width: 820, height: 900 });
  await page.locator("#inboxlist .qrow").nth(1).click();
  if (!(await until(() => detail.isVisible(), 2000))) throw new Error("the click did not open the panel");
  await page.evaluate(() => { const gone = NX.queue.find(w => JSON.stringify(w).includes("libvips-dev")); takeQueue({ waiting: NX.queue.filter(w => w !== gone), standing: NX.standing }); });
  const left = page.locator("#inboxleft");
  if (!(await until(async () => (await left.count()) === 1 && (await left.isVisible()), 2000))) throw new Error("the panel closed and nothing says why");
  if (!/^The request you had open from \S+ is no longer waiting\./.test(await left.innerText())) throw new Error(`it says ${await left.innerText()}`);
  if (await detail.isVisible()) throw new Error("the panel is still open");
  await page.evaluate(() => { go("fleet"); go("inbox"); return loadQueue(); });
  if (await left.count()) throw new Error("the line is still up on coming back to the Inbox");
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.locator("#inboxlist .qrow").first().click();
});

console.log("\nanswering");
// What would make this fail: the answer sent with the label's text changed, the question not
// echoed (the route refuses, or the line quotes something else), the route's answer not reaching
// the box's inbox, or the box's next prompt after the question not read as its having moved on.
await check("pressing an offered answer records it and the box's inbox gets it, quoting the question, late", async () => {
  await detail.locator(".opt", { hasText: "Local" }).click();
  if (!(await until(() => hostAnswer()?.state === "answered"))) throw new Error("no answer was recorded");
  if (hostAnswer().answer !== "<i>Local</i> stub") throw new Error(`recorded: ${hostAnswer().answer}`);
  if (hostAnswer().late !== true) throw new Error(`recorded: ${JSON.stringify(hostAnswer())}`);
  const want = 'question q-00000001 "Should the enclave tests run against <b>staging</b> or the local stub?", '
    + 'answered late, after the turn or session that asked it had ended: "<i>Local</i> stub"';
  if (!(await until(() => mail().includes(want)))) throw new Error(`mail: ${JSON.stringify(mail())}`);
});
// SKEIN-1375. What would make this fail: the page not sending the item it drew, the server not
// posting on it, the page not saying where the answer went once the route answered, or the route
// answering before it revoked the token it minted to post. The revoke is read once the notice is
// up, not once the comment reached the gateway: the revoke is a curl of its own after the comment's
// returns, so under load it lands well after the comment does, and only the route's answer is
// ordered after it (`tracking::comment_on_item`). Read earlier, it failed a loaded run (SKEIN-1816).
await check("the answer is posted on the question's tracker item, and the page says so", async () => {
  const call = () => gatewayAsked.find(r => r.url === "/v1/tools/call");
  if (!(await until(() => !!call()))) throw new Error(`the gateway was asked: ${JSON.stringify(gatewayAsked.map(r => `${r.method} ${r.url}`))}`);
  const body = JSON.parse(call().body);
  if (body.name !== "plane_comments" || body.arguments.issue_id !== "SKEIN-42" || body.arguments.project_id !== PROJECT
    || !body.arguments.comment_html.includes("<strong>&lt;i&gt;Local&lt;/i&gt; stub</strong> (the box's recommendation)")) {
    throw new Error(`the call: ${call().body}`);
  }
  if (call().auth !== "Bearer skein-test-answers-fake") throw new Error(`called as ${call().auth}`);
  const line = async () => (await page.locator("#inboxsent").innerText()).replace(/\s+/g, " ");
  if (!(await until(async () => { const t = await line(); return t.startsWith("Sent to alpha-main:") && t.includes("Posted on SKEIN-42."); }))) {
    throw new Error(`the sent line: ${JSON.stringify(await line())}`);
  }
  const { agent } = JSON.parse(gatewayAsked.find(r => r.method === "POST" && r.url === "/v1/agent-tokens").body);
  if (!/^\.skein-answers\.[0-9a-f]{8}$/.test(agent)) throw new Error(`posted as ${agent}`);
  if (!gatewayAsked.some(r => r.method === "DELETE" && r.url === `/v1/agent-tokens/${agent}`)) {
    throw new Error("the route answered before the token was revoked");
  }
});
// What would make this fail: the answered item left in the list (the queue's cache not dropped),
// or the selection not moving to the next item.
await check("the answered question leaves the list and the package is selected", async () => {
  if (!(await until(async () => (await rows()).length === 1))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  if ((await detail.locator(".idask").innerText()) !== "apt: libvips-dev") throw new Error("the package is not selected");
  if (!(await until(async () => (await page.locator("#inboxtoday .irow").count()) === 2))) throw new Error("answered today did not gain it");
  const late = page.locator("#inboxtoday .irow", { hasText: "enclave tests" });
  if (!(await until(async () => /after the box had moved on/.test(await late.innerText().catch(() => ""))))) {
    throw new Error(`answered today: ${await page.locator("#inboxtoday").innerText().catch(() => "")}`);
  }
});
// What would make this fail: the number keys not wired, or `3` not the package's Deny.
await check("the 3 key denies the package, as its third answer", async () => {
  await until(async () => (await detail.locator(".opt").count()) === 3);
  await page.locator("#inboxlist .qrow").first().click();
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

// Screen 14 (SKEIN-1985). The fixture's box has no agent to be working, so the page is shown the
// server's own list with that box working and saying what it does; the list is put back after, since
// what the box's later items offer depends on its state. What would make this fail: the block drawn
// from anything but the boxes the rail draws working, the box's own words not shown (or shown
// unescaped), or its row not opening the box.
await check("with nothing waiting, Working now lists each working box with what it is doing", async () => {
  const doing = "Running the <b>migration</b> tests";
  const working = async route => {
    const res = await route.fetch();
    const list = await res.json();
    await route.fulfill({ response: res, json: list.map(b => b.name === BOX ? { ...b, state: "working", headline: doing, age_secs: 120 } : b) });
  };
  await page.route("**/api/boxes", working);
  try {
    await page.evaluate(() => loadBoxes());
    const block = page.locator("#inboxworking");
    if (!(await until(async () => (await block.locator(".brow").count()) === 1))) throw new Error(`working now: ${await block.innerText().catch(() => "not drawn")}`);
    const t = await block.locator(".brow").innerText();
    if (!t.includes(BOX) || !t.includes("alpha") || !t.includes(doing)) throw new Error(`the row reads ${JSON.stringify(t)}`);
    if (!(await block.locator(".ibhead").innerText()).trim().endsWith("1")) throw new Error(`its head reads ${await block.locator(".ibhead").innerText()}`);
    await block.locator(".brow").click();
    await page.locator("#inboxdetail .idhead [data-open]", { hasText: "Open box" }).click();
    if (!(await until(() => page.evaluate(b => NX.place === "box" && NX.box === b, BOX)))) throw new Error("the row did not open the box");
  } finally {
    await page.unroute("**/api/boxes", working);
    await page.evaluate(() => { loadBoxes(); go("inbox"); });
  }
  if (!(await until(() => page.evaluate(([b, d]) => (NX.boxes.find(x => x.name === b) || {}).headline !== d, [BOX, doing])))) {
    throw new Error("the box's own state did not come back");
  }
});

console.log("\npermission prompts and the identity question");
// `queue::Row`s as the server spells them, with the box's own terminal-only row for the same ask.
const RULES = [{ type: "addRules", behavior: "allow", destination: "localSettings", rules: [{ toolName: "Bash", ruleContent: "git push:*" }] }];
const PUSH = {
  source: "permission", need: "you", repo: "alpha", name: BOX, id: "toolu_01push", headline: "git push origin main",
  state: "waiting", waiting_secs: 40, url: `/#box=${BOX}`, asked: ASKED, ref: "p7shx",
  permission: { tool: "Bash", input: { command: "git push origin main", description: "Push <b>the</b> branch" }, rules: RULES,
    rule_lines: ["allow Bash(git push:*)"], agent: "" },
};
const READ = {
  ...PUSH, id: "toolu_02read", ref: "r3adx", headline: "/etc/shadow", waiting_secs: 20,
  permission: { tool: "Read", input: { file_path: "/etc/shadow" }, rules: [], rule_lines: [], agent: "explore" },
};
const IDENTITY = {
  source: "identity", need: "you", repo: "", name: "acme-web", id: "acme-web", state: "unchosen", url: "/#repo=acme-web",
  headline: "alice and acme-bot can each reach acme/web, so skein did not choose which of them acts for it. Choose one in the Identity column beside it, under Settings → GitHub identities.",
  fix: "Pick the identity its boxes act as, or No identity if they need no GitHub access. Either can be changed later",
  if_declined: "Until you choose, its boxes get no GitHub token: they cannot push, use gh or reach a private repository. They start, run and commit as usual",
};
let fakeQueue = [{ source: "box", need: "you", repo: "alpha", name: BOX, headline: "Bash: git push", state: "needs-input", blocked: "permission", url: "" }, PUSH, READ, IDENTITY];
const answers = [];
let refuse = "";
// The standing beside the rows, where a section says it (`queue::Standing`); without one the page
// draws no headline, which is what the sections before the login's assert nothing about.
let fakeStanding = null;
await page.route("**/api/queue", route => route.fulfill({ status: 200, contentType: "application/json",
  body: JSON.stringify(fakeStanding ? { standing: fakeStanding, waiting: fakeQueue } : { waiting: fakeQueue }) }));
// Every answer goes to the one reply path, by the row's ref (SKEIN-1563); each section below takes
// that route over while its rows are the queue, and gives it back after.
const refOf = req => decodeURIComponent(new URL(req.url()).pathname.split("/").pop());
const promptAnswered = async route => {
  const req = route.request();
  answers.push({ path: new URL(req.url()).pathname, method: req.method(), body: JSON.parse(req.postData() || "null") });
  if (refuse) return route.fulfill({ status: 400, contentType: "text/plain", body: refuse });
  const was = fakeQueue.find(r => r.ref === refOf(req));
  fakeQueue = fakeQueue.filter(r => r !== was);
  route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: was && was.id, decided: new Date().toISOString() }) });
};
await page.route("**/api/queue/*", promptAnswered);
await page.evaluate(() => loadQueue());
// What would make this fail: `permission` rows dropped (no kind the Inbox knew), the box's own
// terminal-only row for the same ask kept beside the prompt's, or the identity question drawn as
// a failed check in red under its wire name.
await check("a permission prompt is one item, and the identity question reads as a question", async () => {
  const tags = async () => (await page.locator("#inboxlist .qrow .tag").allInnerTexts()).map(t => t.toLowerCase());
  const want = ["permission", "permission", "choose an identity"];
  if (!(await until(async () => JSON.stringify(await tags()) === JSON.stringify(want)))) {
    throw new Error(`tags: got ${JSON.stringify(await tags())}, want ${JSON.stringify(want)}; rows: ${JSON.stringify(await rows())}`);
  }
  const q = page.locator("#inboxlist .qrow").nth(2);
  if (await q.locator(".tag.bad").count()) throw new Error("the identity question is drawn as a fault");
  if (await q.locator(".from").innerText() !== "acme-web") throw new Error(`it is from ${JSON.stringify(await q.locator(".from").innerText())}`);
  const text = await q.locator(".qtext").innerText();
  if (!text.startsWith("alice and acme-bot can each reach acme/web") || !text.endsWith("under Settings → GitHub identities.")) throw new Error(`it reads ${JSON.stringify(text)}`);
});
// What would make this fail: the input not shown, or shown with the box's markup rendered; the
// rule "Always allow" saves not shown, or Always offered for a prompt with no rule to save.
await check("a prompt shows what it would run and what Always allow would save", async () => {
  await page.locator("#inboxlist .qrow").first().click();
  if (!(await until(async () => (await detail.locator(".opt").count()) === 3))) throw new Error(`answers: ${await detail.locator(".opt").count()}`);
  const labels = await answerLabels();
  if (JSON.stringify(labels) !== JSON.stringify(["1 Allow", "2 Always allow", "3 Deny"])) throw new Error(`labels: ${JSON.stringify(labels)}`);
  if (await detail.locator(".idinput").innerText() !== "git push origin main") throw new Error(`input: ${await detail.locator(".idinput").innerText()}`);
  // The agent's own words for the command, said to be its own (SKEIN-2127).
  const says = await detail.locator(".idpsays").innerText();
  if (says !== "The agent describes it as: Push <b>the</b> branch") throw new Error(`its description reads ${JSON.stringify(says)}`);
  if (await detail.locator(".idsaves code").innerText() !== "allow Bash(git push:*)") throw new Error("the saved rule is not shown");
  await page.locator("#inboxlist .qrow").nth(1).click();
  if (!(await until(async () => (await detail.locator(".opt").count()) === 2))) throw new Error(`a prompt with no rule offers ${await detail.locator(".opt").count()} answers`);
  if (await detail.locator(".idsaves").count()) throw new Error("a prompt with no rule says what Always would save");
  // `.lab` is drawn in capitals, which innerText reports.
  const asker = (await detail.locator(".idperm .lab").innerText()).toLowerCase();
  if (asker !== "read · asked by its subagent explore") throw new Error(`the prompt is labelled ${JSON.stringify(asker)}`);
});
// SKEIN-2166. What would make this fail: the panel drawing one field of an edit; a long field cut with
// no way to the rest of it; or the whole of it shut again by the next redraw.
await check("a prompt shows every field, and a long one whole once asked", async () => {
  const text = Array.from({ length: 60 }, (_, i) => `line ${i}`).join("\n");
  const EDIT = { ...READ, id: "toolu_03edit", ref: "e4dit", headline: "/w/a.rs", waiting_secs: 10,
    permission: { ...READ.permission, tool: "Edit", input: { file_path: "/w/a.rs", old_string: "one", new_string: text } } };
  const was = fakeQueue;
  fakeQueue = [...was, EDIT];
  await page.evaluate(() => loadQueue());
  await page.locator("#inboxlist .qrow", { hasText: "/w/a.rs" }).click();
  const names = detail.locator(".idfield > .mono");
  if (!(await until(async () => (await names.count()) === 3))) throw new Error(`${await names.count()} fields shown`);
  const said = JSON.stringify(await names.allInnerTexts());
  if (said !== JSON.stringify(["file_path", "old_string", "new_string"])) throw new Error(`fields: ${said}`);
  const long = detail.locator(".idfield").nth(2);
  if ((await long.locator("pre").innerText()).includes("line 59")) throw new Error("the long field is not cut");
  if (!(await long.innerText()).includes("60 lines")) throw new Error(`the cut says ${JSON.stringify(await long.innerText())}`);
  await long.locator("[data-whole]").click();
  await page.evaluate(() => loadQueue());
  if (!(await until(async () => (await long.locator("pre").innerText()) === text))) throw new Error("the whole field is not shown");
  await page.evaluate(() => renderInbox());
  if ((await long.locator("pre").innerText()) !== text) throw new Error("a redraw cut the field again");
  fakeQueue = was;
  await page.evaluate(() => loadQueue());
  await page.locator("#inboxlist .qrow", { hasText: "/etc/shadow" }).click();
  if (!(await until(async () => (await detail.locator(".opt").count()) === 2))) throw new Error("the prompt before is not back");
});
// What would make this fail: the route's 400 swallowed, or shown as a bare status rather than the
// server's reason.
await check("a refused answer says the server's reason on the item", async () => {
  refuse = "the terminal answered toolu_02read first";
  await detail.locator(".opt", { hasText: "Deny" }).click();
  if (!(await until(async () => (await detail.locator(".idsaid").count()) === 1))) throw new Error("no refusal shown");
  if (await detail.locator(".idsaid").innerText() !== refuse) throw new Error(`said: ${await detail.locator(".idsaid").innerText()}`);
  const a = answers[answers.length - 1];
  if (a.path !== `/api/queue/${READ.ref}` || a.body.decision !== "deny") throw new Error(`sent ${JSON.stringify(a)}`);
  refuse = "";
});
// What would make this fail: the tool, input or rules rebuilt rather than echoed (the route
// refuses any that differ from the ask), the answer sent by anything but the row's ref, or the
// answered prompt left in the list.
await check("Always allow sends back what the prompt showed, and the prompt leaves the list", async () => {
  await page.locator("#inboxlist .qrow").first().click();
  await until(async () => (await detail.locator(".opt").count()) === 3);
  await detail.locator(".opt", { hasText: "Always allow" }).click();
  if (!(await until(() => answers.length === 2))) throw new Error(`${answers.length} answers sent`);
  const want = { path: `/api/queue/${PUSH.ref}`, method: "POST",
    body: { tool: "Bash", input: PUSH.permission.input, rules: RULES, decision: "always" } };
  if (JSON.stringify(answers[1]) !== JSON.stringify(want)) throw new Error(`sent ${JSON.stringify(answers[1])}`);
  if (!(await until(async () => (await rows()).length === 2))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
});
// SKEIN-2163. What would make this fail: what was picked and typed forgotten as it is sent, so an
// answer the server refuses has to be made again; or kept once it was taken.
await check("a form the server refuses keeps what was picked and typed, and sends it again", async () => {
  const FORM = { ...PUSH, id: "toolu_03form", ref: "f0rmx", headline: "Which format?", waiting_secs: 10,
    permission: { tool: "AskUserQuestion", rules: [], rule_lines: [], agent: "", input: { questions: ["Which format?", "How often?"].map(question => ({ question, header: "", multiSelect: false,
      options: [{ label: "The first", description: "" }, { label: "The second", description: "" }] })) } } };
  const sent = answers.length;
  fakeQueue.unshift(FORM);
  await page.evaluate(() => loadQueue());
  await page.locator("#inboxlist .qrow", { hasText: "Which format?" }).click();
  await detail.locator('[data-pick="0"]').first().click();
  await detail.locator('[data-other="1"]').fill("weekly");
  refuse = "the disk is full";
  const holds = async () => (await detail.locator('[data-pick="0"]').first().getAttribute("aria-pressed")) === "true" && (await detail.locator('[data-other="1"]').inputValue()) === "weekly";
  try {
    await detail.locator("[data-form-send]").click();
    if (!(await until(async () => (await detail.locator(".idsaid").count()) === 1))) throw new Error("no refusal shown");
    if (!(await holds())) throw new Error(`the form was emptied: ${JSON.stringify(await detail.innerText())}`);
  } finally { refuse = ""; }
  await detail.locator("[data-form-send]").click();
  if (!(await until(() => page.evaluate(() => !NX.queue.some(r => r.ref === "f0rmx"))))) throw new Error("the form was not answered");
  if (answers.length !== sent + 2 || JSON.stringify(answers.at(-1).body) !== JSON.stringify(answers.at(-2).body)) throw new Error(`it sent ${JSON.stringify(answers.slice(sent))}`);
  if (await page.evaluate(() => IB.picks.size)) throw new Error("the picks are kept after the answer was taken");
  answers.length = sent;
});
// SKEIN-2127. What would make this fail: no way from the ask to an identity that is not made yet, one
// that opens the page without its form, or one that answers the question.
await check("the identity question leads to making an identity, and still waits after", async () => {
  await page.locator("#inboxlist .qrow", { hasText: "alice and acme-bot" }).click();
  await detail.locator(".opt", { hasText: "Add an identity" }).click();
  if (!(await until(() => page.evaluate(() => NX.setting === "identities" && document.activeElement?.id === "idsname")))) {
    throw new Error(`it opened ${await page.evaluate(() => `${NX.place}/${NX.setting}`)} with ${await page.evaluate(() => document.activeElement?.id || "nothing")} focused`);
  }
  await page.locator("#nav-inbox").click();
  if ((await page.locator("#inboxlist .qrow", { hasText: "alice and acme-bot" }).count()) !== 1) throw new Error("the question is no longer listed");
});
// SKEIN-2031. What would make this fail: No identity not offered, sent to the row's reply path (it
// has no ref) or sent as anything but an empty identity; or the identities never read.
await check("the identity question is answered on the item, with No identity among the answers", async () => {
  const sent = [];
  const settings = async route => {
    sent.push(JSON.parse(route.request().postData() || "null"));
    fakeQueue = fakeQueue.filter(r => r !== IDENTITY);
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: "acme-web", no_identity: true }) });
  };
  await page.route("**/api/repos/acme-web/settings", settings);
  try {
    await page.locator("#inboxlist .qrow", { hasText: "alice and acme-bot" }).click();
    const none = detail.locator(".opt", { hasText: "No identity" });
    if (!(await until(async () => (await none.count()) === 1))) throw new Error(`it offers ${JSON.stringify(await detail.locator(".opt").allInnerTexts())}`);
    if (!(await detail.innerText()).includes("they cannot push, use gh or reach a private repository")) throw new Error(`it says ${JSON.stringify(await detail.innerText())}`);
    await none.click();
    if (!(await until(() => sent.length === 1))) throw new Error("nothing was sent");
    if (JSON.stringify(sent[0]) !== JSON.stringify({ identity: "" })) throw new Error(`it sent ${JSON.stringify(sent[0])}`);
    if (!(await until(async () => (await page.locator("#inboxlist .qrow", { hasText: "alice and acme-bot" }).count()) === 0))) throw new Error("the answered question is still listed");
  } finally {
    await page.unroute("**/api/repos/acme-web/settings", settings);
  }
});
await page.unroute("**/api/queue/*", promptAnswered);

console.log("\nasks to change a standing rule");
// SKEIN-1646. A box's ask is filed by the keeper in the box's outbox (`box_rules::fleet_rule_asks`,
// SKEIN-1664), which this fixture's box files none in, so its row is faked as the permission prompts
// are; its shape is the Rust test's (`queue::tests::a_rule_ask_is_one_row_with_the_rule_before_and_after`).
// So is `/api/fleet/rule-asks`, which lists an answered ask with the owner's answer and its time.
const EDIT = {
  source: "rule", need: "you", repo: "alpha", name: BOX, id: "p-0001edit", ref: "e4dtx", state: "waiting", waiting_secs: 90,
  url: `/#box=${BOX}`, asked: ASKED, headline: "Change a standing rule to: branch from <b>master</b>",
  why: "main was renamed",
  rule: { change: "edit", ids: ["o-1"], before: ["branch from main"], text: "branch from <b>master</b>", scope: "box" },
};
const RETRACT = {
  ...EDIT, id: "p-0002retract", ref: "r7trx", waiting_secs: 60, headline: "Retract a standing rule: never push", why: "",
  rule: { change: "retract", ids: ["o-2"], before: ["never push"], text: "", scope: "box" },
};
fakeQueue = [EDIT, RETRACT];
let ruleAsks = [];
await page.route("**/api/fleet/rule-asks", route => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(ruleAsks) }));
const ruleAnswered = async route => {
  const req = route.request();
  const body = JSON.parse(req.postData() || "null");
  answers.push({ path: new URL(req.url()).pathname, method: req.method(), body });
  if (refuse) return route.fulfill({ status: 409, contentType: "text/plain", body: refuse });
  const was = fakeQueue.find(r => r.ref === refOf(req));
  fakeQueue = fakeQueue.filter(r => r !== was);
  if (was) {
    ruleAsks = [...ruleAsks, { box: was.name, id: was.id, ...was.rule, reason: was.why, at: was.asked,
      state: body.action === "accept" ? "accepted" : "declined", decided: new Date().toISOString() }];
  }
  route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ rules: [], entries: [], proposals: [], path: "", boxRead: true, note: "" }) });
};
await page.route("**/api/queue/*", ruleAnswered);
await page.evaluate(() => loadQueue());
// What would make this fail: `rule` rows dropped (no kind the Inbox knew), the rule before or
// after not shown, the box's markup rendered rather than shown, or the reason left out.
await check("a box's ask to change a rule shows the box, the rule before and after, and its reason", async () => {
  // Waited for by what the rows are, not how many: the stubbed stream can draw the section
  // before's two rows for a second after this one's queue (`streamFromRoutes`, SKEIN-1973).
  const tags = async () => (await page.locator("#inboxlist .qrow .tag").allInnerTexts()).map(t => t.toLowerCase());
  if (!(await until(async () => JSON.stringify(await tags()) === JSON.stringify(["standing rule", "standing rule"])))) {
    throw new Error(`tags: got ${JSON.stringify(await tags())}, want ["standing rule","standing rule"]`);
  }
  await page.locator("#inboxlist .qrow").first().click();
  if (!(await until(async () => (await detail.locator(".idafter").count()) === 1))) throw new Error(`detail: ${await detail.innerText()}`);
  if (await detail.locator(".idbox").first().innerText() !== BOX) throw new Error("the box is not named");
  if (await detail.locator(".idbefore").innerText() !== "branch from main") throw new Error(`before: ${await detail.locator(".idbefore").innerText()}`);
  if (await detail.locator(".idafter").innerText() !== "branch from <b>master</b>") throw new Error(`after: ${await detail.locator(".idafter").innerText()}`);
  if (await detail.locator(".idafter b").count()) throw new Error("the box's markup was rendered");
  if (!(await detail.innerText()).includes("main was renamed")) throw new Error("the box's reason is not shown");
  const labels = await answerLabels();
  if (JSON.stringify(labels) !== JSON.stringify(["1 Accept", "2 Decline"])) throw new Error(`labels: ${JSON.stringify(labels)}`);
});
// What would make this fail: the 409's reason swallowed or shown as a bare status.
await check("a refused answer to a rule ask says the server's reason", async () => {
  refuse = "no waiting ask p-0001edit";
  const before = answers.length;
  await detail.locator(".opt", { hasText: "Decline" }).click();
  if (!(await until(async () => (await detail.locator(".idsaid").count()) === 1))) throw new Error("no refusal shown");
  if (await detail.locator(".idsaid").innerText() !== refuse) throw new Error(`said: ${await detail.locator(".idsaid").innerText()}`);
  const a = answers[before];
  const want = { path: `/api/queue/${EDIT.ref}`, method: "POST", body: { action: "decline" } };
  if (JSON.stringify(a) !== JSON.stringify(want)) throw new Error(`sent ${JSON.stringify(a)}`);
  refuse = "";
});
// What would make this fail: Accept sent anywhere but the reply path by the ask's ref, with another
// action, by the key the panel numbers it with; or the accepted ask left in the list.
await check("Accept, pressed by its key, is sent by the ask's ref and the ask leaves", async () => {
  const before = answers.length;
  await page.locator("#inboxlist .qrow").first().click();
  await page.keyboard.press("1");
  if (!(await until(() => answers.length === before + 1))) throw new Error(`${answers.length - before} answers sent`);
  const want = { path: `/api/queue/${EDIT.ref}`, method: "POST", body: { action: "accept" } };
  if (JSON.stringify(answers[before]) !== JSON.stringify(want)) throw new Error(`sent ${JSON.stringify(answers[before])}`);
  if (!(await until(async () => JSON.stringify(await rows()) === JSON.stringify(["Retract a standing rule: never push"])))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  if (!(await until(async () => (await detail.locator(".idbefore").innerText().catch(() => "")) === "never push"))) throw new Error(`detail: ${await detail.innerText()}`);
  if (await detail.locator(".idafter").count()) throw new Error("a retract is drawn with a rule after it");
});
// SKEIN-1664. What would make this fail: the page not reading `/api/fleet/rule-asks` into its
// lists, or `inboxDecided` leaving the rule asks out.
await check("the accepted rule ask is listed under Answered today, with the rule's new words", async () => {
  const today = page.locator("#inboxtoday .irow", { hasText: "Accepted" });
  if (!(await until(async () => (await today.count()) === 1))) throw new Error(`answered today: ${await page.locator("#inboxtoday").innerText().catch(() => "")}`);
  const t = await today.innerText();
  if (!t.includes(BOX) || !t.includes("a standing rule changed to: branch from <b>master</b>")) throw new Error(`today: ${t}`);
});
await page.unroute("**/api/queue/*", ruleAnswered);

console.log("\nkeys on what has the focus, and on a request that went away");
// SKEIN-2072. Permission prompts of two boxes, as the queue names them; `openBox` is watched rather
// than run, since the second box is not in this fixture.
const OF_B = { ...READ, name: "alpha-two", id: "toolu_03", ref: "k3bxx", headline: "/etc/hosts", waiting_secs: 10,
  permission: { ...READ.permission, input: { file_path: "/etc/hosts" } } };
const OF_C = { ...READ, id: "toolu_04", ref: "k4cxx", headline: "/etc/passwd", waiting_secs: 5,
  permission: { ...READ.permission, input: { file_path: "/etc/passwd" } } };
await page.route("**/api/queue/*", promptAnswered);
await page.evaluate(() => { window.__openBox = openBox; window.__opened = []; openBox = n => { window.__opened.push(n); }; });
const opened = () => page.evaluate(() => window.__opened.splice(0));
const showQueue = async (list, sel) => {
  fakeQueue = list;
  await page.evaluate(() => loadQueue());
  if (!(await until(async () => JSON.stringify(await rows()) === JSON.stringify(list.map(r => r.headline))))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  if (sel !== undefined) await page.locator("#inboxlist .qrow").nth(sel).click();
};
const asks = () => detail.locator(".idask").innerText().catch(() => "");
// What would make this fail: the Inbox's Enter taken from the button that has the focus, which
// opened the box and sent nothing.
await check("Enter on a focused answer presses that answer, and opens no box", async () => {
  await showQueue([PUSH, OF_B], 0);
  await until(async () => (await detail.locator(".opt").count()) === 3);
  const before = answers.length;
  await detail.locator(".opt", { hasText: "Deny" }).focus();
  await page.keyboard.press("Enter");
  if (!(await until(() => answers.length === before + 1))) throw new Error(`nothing was sent; it opened ${JSON.stringify(await opened())}`);
  if (answers[before].path !== `/api/queue/${PUSH.ref}` || answers[before].body.decision !== "deny") throw new Error(`sent ${JSON.stringify(answers[before])}`);
  const boxes = await opened();
  if (boxes.length) throw new Error(`it opened ${JSON.stringify(boxes)}`);
});
await check("Enter on a rail button goes where that button goes", async () => {
  await showQueue([PUSH, OF_B], 0);
  await page.locator("#nav-fleet").focus();
  await page.keyboard.press("Enter");
  if (!(await until(() => page.evaluate(() => NX.place === "fleet")))) throw new Error(`the page is at ${await page.evaluate(() => NX.place)}, and opened ${JSON.stringify(await opened())}`);
  await page.evaluate(() => go("inbox"));
});
// What would make this fail: Enter on a row opening the selected item's box and not the row's, or
// the focus left on the first row while `j` moves the selection from it.
await check("Enter with nothing focused opens the selected item's box, and on a row that row's", async () => {
  await showQueue([PUSH, OF_B], 0);
  await page.evaluate(() => document.activeElement.blur());
  await page.keyboard.press("Enter");
  if (JSON.stringify(await opened()) !== JSON.stringify([BOX])) throw new Error("with nothing focused it did not open the selected item's box");
  await page.locator("#inboxlist .qrow").nth(1).focus();
  await page.keyboard.press("Enter");
  const row = await opened();
  if (JSON.stringify(row) !== JSON.stringify(["alpha-two"])) throw new Error(`on the second row it opened ${JSON.stringify(row)}`);
  await page.locator("#inboxlist .qrow").first().click();
  await page.keyboard.press("j");
  await page.keyboard.press("Enter");
  const stepped = await opened();
  if (JSON.stringify(stepped) !== JSON.stringify(["alpha-two"])) throw new Error(`after j it opened ${JSON.stringify(stepped)}`);
});
// What would make this fail: `j` leaving the focus on the rail's button or an answer, so the Enter
// after it presses that and opens nothing.
await check("j then Enter opens the box of the item shown, wherever the focus was", async () => {
  await showQueue([PUSH, OF_B], 0);
  for (const from of ["#nav-inbox", '#inboxdetail [data-choice="0"]']) {
    await page.locator("#inboxlist .qrow").first().click();
    await page.locator(from).focus();
    const before = answers.length;
    await page.keyboard.press("j");
    await page.keyboard.press("Enter");
    const boxes = await opened();
    if (JSON.stringify(boxes) !== JSON.stringify(["alpha-two"])) throw new Error(`from ${from} it opened ${JSON.stringify(boxes)}`);
    if (answers.length !== before) throw new Error(`from ${from} it answered ${JSON.stringify(answers[before])}`);
  }
});
// What would make this fail: the first item selected in the place of the one that went, so the key
// pressed for the one that went allows the other's prompt.
await check("a request that goes away while open leaves nothing for a key to answer until another is chosen", async () => {
  await showQueue([PUSH, OF_B, OF_C], 1);
  if (!(await until(async () => (await asks()) === "/etc/hosts"))) throw new Error(`open: ${await asks()}`);
  const before = answers.length;
  await showQueue([PUSH, OF_C]);
  await page.keyboard.press("1");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(400);
  if (answers.length !== before) throw new Error(`the key answered another request: ${JSON.stringify(answers[before])}`);
  const boxes = await opened();
  if (boxes.length) throw new Error(`Enter opened ${JSON.stringify(boxes)}`);
  if (await page.locator("#inboxlist .qrow.on").count()) throw new Error("another request is drawn selected");
  if (!(await detail.innerText()).includes("no longer waiting")) throw new Error(`the pane says ${JSON.stringify(await detail.innerText())}`);
  await page.keyboard.press("j");
  if (!(await until(async () => (await asks()) === "git push origin main"))) throw new Error(`after j: ${await asks()}`);
  await page.keyboard.press("1");
  if (!(await until(() => answers.length === before + 1))) throw new Error("a key does not answer the request chosen since");
  if (answers[before].path !== `/api/queue/${PUSH.ref}`) throw new Error(`sent ${JSON.stringify(answers[before])}`);
});
// The page moves to the next item once one is answered. What would make this fail: a second press of
// the key, or the key held down, answering the item the page moved to; or that item left deaf to its
// keys once the person has pressed another, stepped to it or clicked it.
await check("after an answer, no number key answers the next item until the person has chosen it", async () => {
  const last = () => answers.at(-1).path;
  const at = async want => { if (!(await until(async () => (await asks()) === want))) throw new Error(`open: ${await asks()}, want ${want}`); };
  await showQueue([PUSH, OF_B, OF_C, READ], 0);
  await at("git push origin main");
  const before = answers.length;
  const answered = async n => { if (!(await until(() => answers.length === before + n))) throw new Error(`${answers.length - before} answers sent, want ${n}`); };
  await page.keyboard.down("1");
  await answered(1);
  await at("/etc/hosts");
  await page.keyboard.down("1");
  await page.keyboard.up("1");
  await page.keyboard.press("1");
  await page.waitForTimeout(400);
  if (answers.length !== before + 1) throw new Error(`the key pressed again answered ${last()}`);
  if (!(await page.locator("#inboxheld").isVisible())) throw new Error("it does not say why the number keys do nothing");
  await page.keyboard.press("x");
  if (await page.locator("#inboxheld").isVisible()) throw new Error("it still says the keys wait");
  await page.keyboard.press("1");
  await answered(2);
  if (last() !== `/api/queue/${OF_B.ref}`) throw new Error(`it answered ${last()}`);
  await at("/etc/passwd");
  await page.keyboard.press("j");
  await at("/etc/shadow");
  await page.keyboard.press("1");
  await answered(3);
  if (last() !== `/api/queue/${READ.ref}`) throw new Error(`it answered ${last()}`);
  await at("/etc/passwd");
  await page.locator("#inboxlist .qrow").first().click();
  await page.keyboard.press("1");
  await answered(4);
});
// SKEIN-2140. What would make this fail: the page taking the second press of a double press on an
// answer, which lands on the next item's: its answers are drawn where the last one's were.
await check("the second press of a double press on an answer does not answer the next item, and a later one does", async () => {
  await showQueue([PUSH, OF_B, OF_C], 0);
  if (!(await until(async () => (await asks()) === "git push origin main"))) throw new Error(`open: ${await asks()}`);
  const before = answers.length;
  // The mouse's own presses, the second counted as the end of a double one, as soon as the page moved.
  const press = async n => {
    // Measured in one step in the page: a redraw between finding the button and measuring it leaves
    // Playwright holding one that is gone.
    const at = await page.evaluate(() => { const b = document.querySelector('#inboxdetail [data-choice="0"]').getBoundingClientRect(); return { x: b.x + b.width / 2, y: b.y + b.height / 2 }; });
    await page.mouse.move(at.x, at.y);
    await page.mouse.down({ clickCount: n });
    await page.mouse.up({ clickCount: n });
  };
  await press(1);
  await page.waitForFunction(() => { const e = document.querySelector("#inboxdetail .idinput"); return e && e.textContent === "/etc/hosts"; }, null, { polling: "raf", timeout: 6000 });
  const since = await page.evaluate(() => Date.now() - IB.movedAt);
  await press(2);
  await page.waitForTimeout(900);
  if (answers.length !== before + 1) throw new Error(`the second press, ${since} ms after the page moved, answered ${answers.at(-1).path}`);
  if ((await asks()) !== "/etc/hosts") throw new Error(`open: ${await asks()}`);
  await detail.locator('[data-choice="0"]').click();
  if (!(await until(() => answers.length === before + 2))) throw new Error("a press on the item it moved to does not answer it");
  if (answers.at(-1).path !== `/api/queue/${OF_B.ref}`) throw new Error(`it answered ${answers.at(-1).path}`);
});
// SKEIN-2140. What would make this fail: a box that never started said to be waiting in its
// terminal, or offered a field whose words the server can only refuse, since nothing runs in it.
await check("a box whose start failed says opening it starts it again, and takes no message", async () => {
  await showQueue([{ source: "box", need: "you", repo: "alpha", name: BOX, headline: "the clone was refused", state: "failed", url: "" }], 0);
  if (!(await until(async () => (await detail.innerText()).includes("the clone was refused")))) throw new Error(`it reads ${await detail.innerText()}`);
  const says = await detail.locator(".idstuck").innerText();
  if (!says.includes("Its last start failed, so nothing is running in it. Opening it starts it again.")) throw new Error(`it says ${JSON.stringify(says)}`);
  if (await detail.locator(".opt .on").innerText() !== "Starts it again") throw new Error(`its answer reads ${await detail.locator(".opt").innerText()}`);
  if (await page.locator("#inboxreply").count()) throw new Error("it offers to write to a box nothing runs in");
});
// The answered item can leave the list before its own answer lands. What would make this fail: that
// read as an item that went away, so answering down the list stops after each one.
await check("an answer whose item leaves before it lands still moves on to the next item", async () => {
  await showQueue([PUSH, OF_B, OF_C], 1);
  if (!(await until(async () => (await asks()) === "/etc/hosts"))) throw new Error(`open: ${await asks()}`);
  let land;
  const held = new Promise(r => { land = r; });
  const hold = async route => { await held; await route.fallback(); };
  await page.route("**/api/queue/*", hold);
  try {
    await page.keyboard.press("1");
    await showQueue([PUSH, OF_C]);
    land();
    if (!(await until(async () => (await asks()) === "/etc/passwd"))) throw new Error(`the pane says ${JSON.stringify(await detail.innerText())}`);
  } finally { land(); await page.unroute("**/api/queue/*", hold); }
});
await page.evaluate(() => { openBox = window.__openBox; });
// What would make this fail: the words kept by the request's own key alone, so they go with it.
await check("words written on a request that is answered elsewhere wait on its box's own item", async () => {
  await showQueue([PUSH, OF_B], 0);
  await page.locator("#inboxreply").fill("use the staging key");
  await showQueue([OF_B]);
  if (!(await until(async () => (await detail.innerText()).includes(`What you wrote is kept on ${BOX}'s own item in the list.`)))) throw new Error(`the pane says ${JSON.stringify(await detail.innerText())}`);
  await page.locator(`#inboxlist [data-item="turn/${BOX}"]`).click();
  const kept = await page.locator("#inboxreply").inputValue();
  if (kept !== "use the staging key") throw new Error(`the box's item holds ${JSON.stringify(kept)}`);
});
// What would make this fail: the words kept in the page alone, so a reload loses them.
await check("a reload keeps the words being written", async () => {
  await page.locator("#inboxreply").fill("use the staging key, not mine");
  await page.reload({ waitUntil: "domcontentloaded" });
  const row = page.locator(`#inboxlist [data-item="turn/${BOX}"]`);
  if (!(await until(async () => (await row.count()) === 1))) throw new Error(`the list: ${await page.locator("#inboxlist").innerText()}`);
  await row.click();
  const kept = await page.locator("#inboxreply").inputValue();
  if (kept !== "use the staging key, not mine") throw new Error(`after a reload the field holds ${JSON.stringify(kept)}`);
  await page.locator("#inboxreply").fill("");
});
await page.unroute("**/api/queue/*", promptAnswered);

console.log("\nwrite access nothing can serve");
// SKEIN-1706. `alpha` lives only on this machine (`source` is a path), so the REAL server refuses
// any write access for its box by identity (`gitgate::grant_identity`: "belongs to no GitHub
// repository") and says so on the request (`blocked`, and `refusal` in parts). The request is the
// box's file, read by the real server; only the queue row is the browser's, as above. Its ref is
// planted in the real server's refs (`reply::refs_path`), as `reply::give_refs` would have given it,
// so the answer goes through the real reply path to the real judge.
const STUCK = "20261211-090000-1";
const STUCK_REF = "s7ckx";
fs.writeFileSync(path.join(home, "queue-refs.json"), JSON.stringify({ next: 0, refs: {
  [STUCK_REF]: { kind: "git-write", box: BOX, id: STUCK, since: new Date().toISOString() },
} }));
fs.writeFileSync(path.join(asked, `${STUCK}.json`), JSON.stringify({
  schema: 1, id: STUCK, kind: "write", at: ASKED,
  body: { repo: "acme/alpha-docs", reason: "publish the API notes" },
}));
const writeRow = (id, ref) => ({ source: "git-write", need: "you", repo: "alpha", name: BOX, id, ref, headline: "acme/alpha-docs",
  state: "waiting", waiting_secs: 30, url: "", asked: ASKED });
fakeQueue = [writeRow(STUCK, STUCK_REF)];
await page.evaluate(() => loadQueue());
// What would make this fail: a grant offered beside the reason (the route can only refuse it);
// the host's reason not shown; "add a token" offered for a refusal no token changes; Deny lost.
await check("a machine-only box's write request says why it cannot be granted, and offers only Deny", async () => {
  if (!(await until(async () => JSON.stringify(await rows()) === JSON.stringify(["acme/alpha-docs"])))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  await page.locator("#inboxlist .qrow").first().click();
  const why = detail.locator(".idblocked");
  if (!(await until(async () => (await why.count()) === 1))) throw new Error(`detail: ${await detail.innerText()}`);
  const said = await why.innerText();
  if (!said.includes("alpha-main belongs to no GitHub repository")) throw new Error(`says: ${said}`);
  if (!said.includes("denying it is the only answer")) throw new Error(`no next step: ${said}`);
  if (await detail.locator("[data-setting-open]").count()) throw new Error("it offers a page whose token would not change this");
  const labels = await answerLabels();
  if (JSON.stringify(labels) !== JSON.stringify(["1 Deny"])) throw new Error(`answers: ${JSON.stringify(labels)}`);
});
// What would make this fail: Deny not sent, or refused, while the grants are withheld.
await check("and Deny is recorded by the server", async () => {
  const sent = page.waitForResponse(r => r.url().includes(`/api/queue/${STUCK_REF}`) && r.request().method() === "POST");
  await detail.locator(".opt", { hasText: "Deny" }).click();
  const r = await sent;
  const body = JSON.parse(r.request().postData() || "null");
  if (r.status() !== 200 || body.approve !== false) throw new Error(`HTTP ${r.status()}, sent ${JSON.stringify(body)}`);
  const decided = path.join(home, "gitgate", BOX, `${STUCK}.json`);
  if (!(await until(() => fs.existsSync(decided)))) throw new Error("no decision recorded");
  if (JSON.parse(fs.readFileSync(decided, "utf8")).state !== "denied") throw new Error(fs.readFileSync(decided, "utf8"));
});

// A token missing is the other refusal, and storing one fixes it, so the item links to where one is
// added. A repository with an identity and no token is what that takes, which this fixture has
// none of, so the record is the browser's, spelled as `gitgate::list` writes it.
const NO_TOKEN = "20261211-090000-2";
const noTokenSays = "No write token can be made for acme/alpha-docs: Personal has no token ticked for it, and no GitHub App.";
const noReadSays = "No token here can read acme/alpha-docs without being able to push to it.";
const noTokenGrants = route => route.fulfill({ status: 200, contentType: "application/json",
  body: JSON.stringify({ requests: [{ id: NO_TOKEN, box: BOX, repo: "acme/alpha-docs", reason: "publish the API notes", asked: ASKED, state: "pending",
    blocked: `${noTokenSays} Tick acme/alpha-docs on a token of the identity that acts for it, or add one, under Settings → GitHub identities, then grant this.`,
    read_blocked: noReadSays,
    refusal: { by: "credential", says: noTokenSays } }] }) });
await page.route("**/api/fleet/git-grants", noTokenGrants);
fakeQueue = [writeRow(NO_TOKEN, "n2tkx")];
await page.evaluate(() => loadQueue());
// What would make this fail: the link not drawn for a missing token, the old page's Settings path
// shown instead of this page's step, the link not opening GitHub identities, or the reason reading
// only is not possible left to be found out by pressing it (SKEIN-2153).
await check("a write request with no token to serve it links to GitHub identities, where one is added", async () => {
  // Chosen, since it is not the selected one when the request before it left before its answer landed.
  await page.locator(`#inboxlist .qrow[data-item$="${NO_TOKEN}"]`).click();
  const why = detail.locator(".idblocked").first();
  if (!(await until(async () => (await why.innerText().catch(() => "")).includes(noTokenSays)))) throw new Error(`detail: ${await detail.innerText()}`);
  const said = await why.innerText();
  if (said.includes("Settings →")) throw new Error(`the host's Settings path, not this page's step: ${said}`);
  if (!said.includes("Add a token that covers acme/alpha-docs")) throw new Error(`no next step: ${said}`);
  const reading = await detail.locator(".idblocked").nth(1).innerText();
  if (!/why reading only is not possible now/i.test(reading) || !reading.includes(noReadSays)) throw new Error(`reading only: ${reading}`);
  if (await detail.locator(".opt").count() !== 1) throw new Error(`answers: ${await detail.locator(".opt").count()}`);
  await why.locator("[data-setting-open]").click();
  if (!(await until(async () => page.locator("#identities").isVisible()))) throw new Error("GitHub identities is not on screen");
});
// SKEIN-1791. The check above timed out under a loaded full tier: the Deny before it reads the
// lists and the queue again, and that read, sent before the lists were this item's, answered after
// the newer one and took the record, and the link with it, away. Here the older read is held at the
// route until the newer one is drawn. What would make this fail: `loadInboxLists` (inbox.js) or
// `loadQueue` (boot.js) drawing whichever answer lands last rather than dropping an older one.
await check("a read that answers after a newer one does not undo it", async () => {
  await page.evaluate(() => go("inbox"));
  const key = await page.locator("#inboxlist .qrow").first().getAttribute("data-item");
  const holdFirst = answer => {
    let release, n = 0;
    const gate = new Promise(r => { release = r; });
    const handler = async route => {
      if (n++) return route.fallback();
      await gate;
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(answer) }).catch(() => {});
    };
    return { handler, release };
  };
  const lists = holdFirst({ requests: [] });
  await page.route("**/api/fleet/git-grants", lists.handler);
  const queue = holdFirst({ waiting: [writeRow(STUCK, STUCK_REF)] });
  await page.route("**/api/queue", queue.handler);
  try {
    await page.evaluate(() => { window.__older = Promise.all([loadInboxLists(), loadQueue()]); });
    await page.evaluate(() => Promise.all([loadInboxLists(), loadQueue()]));
    lists.release();
    queue.release();
    await page.evaluate(() => window.__older);
  } finally {
    await page.unroute("**/api/fleet/git-grants", lists.handler);
    await page.unroute("**/api/queue", queue.handler);
  }
  const now = await page.locator("#inboxlist .qrow").evaluateAll(els => els.map(e => e.dataset.item));
  if (JSON.stringify(now) !== JSON.stringify([key])) throw new Error(`the list went from ${key} to ${JSON.stringify(now)}`);
  if ((await detail.locator(".idblocked [data-setting-open]").count()) !== 1) throw new Error(`detail: ${await detail.innerText()}`);
});
await page.unroute("**/api/fleet/git-grants", noTokenGrants);
await page.evaluate(() => go("inbox"));

console.log("\nwrite access for a pair of repos");
// SKEIN-1634. A write request needs a repository with an identity and a token to be granted, which
// this fixture has none of, so its row and `/api/fleet/git-grants` are faked as the prompts are;
// what the route does with `pair` is `tests/git_write_request.rs`'s and `gitgate::decide`'s tests'.
const WRITE = {
  source: "git-write", need: "you", repo: "alpha", name: BOX, id: "20261211-100000-1", ref: "w7rtx", headline: "acme/alpha-docs",
  state: "waiting", waiting_secs: 30, url: "", asked: ASKED,
};
fakeQueue = [WRITE];
await page.route("**/api/fleet/git-grants", route => route.fulfill({ status: 200, contentType: "application/json",
  body: JSON.stringify({ requests: [{ id: WRITE.id, box: BOX, repo: "acme/alpha-docs", reason: "publish the API notes", asked: ASKED, state: "pending" }] }) }));
const writeAnswered = async route => {
  const req = route.request();
  answers.push({ path: new URL(req.url()).pathname, method: req.method(), body: JSON.parse(req.postData() || "null") });
  fakeQueue = [];
  route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: WRITE.id, state: "granted" }) });
};
await page.route("**/api/queue/*", writeAnswered);
await page.evaluate(() => loadQueue());
// What would make this fail: the pair choice not offered, offered under another key, or sent
// without `pair` (the route would grant this box alone) or with an expiry; the granted request
// left in the list.
await check("a write request offers always for this pair of repos, and pressing it sends the pair", async () => {
  if (!(await until(async () => JSON.stringify(await rows()) === JSON.stringify(["acme/alpha-docs"])))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  await page.locator("#inboxlist .qrow").first().click();
  if (!(await until(async () => (await detail.locator(".opt").count()) === 7))) throw new Error(`answers: ${await detail.locator(".opt").count()}`);
  const labels = await answerLabels();
  if (labels[5] !== "6 Always for this pair of repos") throw new Error(`labels: ${JSON.stringify(labels)}`);
  const before = answers.length;
  await detail.locator(".opt", { hasText: "Always for this pair of repos" }).click();
  if (!(await until(() => answers.length === before + 1))) throw new Error(`${answers.length - before} answers sent`);
  const want = { path: `/api/queue/${WRITE.ref}`, method: "POST",
    body: { approve: true, hours: 0, pair: true, repo: "acme/alpha-docs" } };
  if (JSON.stringify(answers[before]) !== JSON.stringify(want)) throw new Error(`sent ${JSON.stringify(answers[before])}`);
  if (!(await until(async () => (await page.locator(".icalm").count()) === 1))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
});
// SKEIN-2153. What would make this fail: reading only not the first answer, its words not saying the
// box cannot push, or it sent without `reads_only`, which the route reads as what the box asked for.
await check("a write request offers reading only first, says what it lets the box do, and sends that", async () => {
  fakeQueue = [WRITE];
  await page.evaluate(() => loadQueue());
  if (!(await until(async () => JSON.stringify(await rows()) === JSON.stringify(["acme/alpha-docs"])))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  await page.locator("#inboxlist .qrow").first().click();
  if (!(await until(async () => (await detail.locator(".opt").count()) === 7))) throw new Error(`answers: ${await detail.locator(".opt").count()}`);
  if (!(await detail.innerText()).includes("It asks to push to acme/alpha-docs.")) throw new Error(`the card does not say what is asked: ${await detail.innerText()}`);
  const first = detail.locator(".opt").first();
  const says = await first.innerText();
  if (!says.includes("Read only, for a day") || !says.includes("It can fetch acme/alpha-docs and cannot push to it")) throw new Error(`it says ${says}`);
  const before = answers.length;
  await first.click();
  if (!(await until(() => answers.length === before + 1))) throw new Error(`${answers.length - before} answers sent`);
  const want = { approve: true, hours: 24, reads_only: true, repo: "acme/alpha-docs" };
  if (JSON.stringify(answers[before].body) !== JSON.stringify(want)) throw new Error(`sent ${JSON.stringify(answers[before].body)}`);
});
// SKEIN-2200. What would make this fail: the answers not following the field as it is typed in; a
// digit typed there pressing an answer; the field losing the caret or its number to the redraw; an
// answer for days pressable with no number there.
await check("a write request can be granted for as many days as are typed", async () => {
  fakeQueue = [WRITE];
  await page.evaluate(() => loadQueue());
  if (!(await until(async () => JSON.stringify(await rows()) === JSON.stringify(["acme/alpha-docs"])))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  await page.locator("#inboxlist .qrow").first().click();
  const days = detail.locator("#inboxdays");
  if (!(await until(async () => await days.count() === 1))) throw new Error("no field of days");
  if (await days.inputValue() !== "1") throw new Error(`it opens at ${await days.inputValue()}`);
  const before = answers.length;
  await days.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Backspace");
  const push = detail.locator(".opt", { hasText: "Read and push, for some days" });
  if (!(await until(async () => await push.count() === 1 && await push.isDisabled()))) throw new Error(`with no number: ${JSON.stringify(await answerLabels())}`);
  await page.keyboard.type("14");
  if (!(await until(async () => (await answerLabels()).includes("4 Read and push, for 14 days")))) throw new Error(`labels: ${JSON.stringify(await answerLabels())}`);
  if (await days.inputValue() !== "14" || !(await days.evaluate(f => f === document.activeElement))) throw new Error(`the field holds ${await days.inputValue()}`);
  if (answers.length !== before) throw new Error(`typing sent ${JSON.stringify(answers[before])}`);
  if (process.env.SKEIN_SHOT) await page.screenshot({ path: process.env.SKEIN_SHOT });
  await detail.locator(".opt", { hasText: "Read and push, for 14 days" }).click();
  if (!(await until(() => answers.length === before + 1))) throw new Error(`${answers.length - before} answers sent`);
  const want = { approve: true, hours: 336, reads_only: false, repo: "acme/alpha-docs" };
  if (JSON.stringify(answers[before].body) !== JSON.stringify(want)) throw new Error(`sent ${JSON.stringify(answers[before].body)}`);
});
await page.unroute("**/api/queue/*", writeAnswered);

console.log("\nthe fleet's login, and its terminal");
// The fleet's login is the server's to judge (`fleet::expired_logins`, `fleet::signed_in_runtimes`)
// and nothing here can make a real one die, so the queue's `login` row (`queue::login_row`) and
// its standing are the fake queue's, and `/api/health`'s `logins` is taken over; the rest of the
// report is the real one. Health says nothing of the dead login (no `expired_logins`), so an item
// drawn from health rather than the queue's row would not be there (SKEIN-1964). The login route's socket is faked in the browser: what
// the login does is `login_session`'s, and what is under test is what the PAGE does around it.
// `boxes`, when set, is the `agent_login` check's boxes at the sign-in screen (SKEIN-1760).
const signIn = { live: false, boxes: null };
await page.route("**/api/health", async route => {
  const res = await route.fetch();
  const body = await res.json();
  route.fulfill({ response: res, json: { ...body, logins: signIn.live ? ["claude"] : [],
    ...(signIn.boxes ? { agent_login: { ...(body.agent_login || {}), boxes: signIn.boxes } } : {}),
    expired_logins: [] } });
});
await page.evaluate(() => {
  window.__realWS = window.__realWS || window.WebSocket;
  window.__sockets = [];
  window.WebSocket = class {
    constructor(url) { this.url = url; this.readyState = 1; window.__sockets.push(this); }
    send() {}
    close() { this.readyState = 3; if (this.onclose) this.onclose(); }
  };
});
// The server's last words, then the close it ends a login with.
const loginEnds = said => page.evaluate(said => {
  const ws = window.__sockets.at(-1);
  ws.onmessage({ data: "skein: type /login once it starts, then /exit\r\n" });
  if (said) ws.onmessage({ data: `skein: ${said}\r\n` });
  ws.close();
}, said);
const sockets = () => page.evaluate(() => window.__sockets.map(s => s.url));
const loginOpen = () => page.locator("#loginterm").isVisible();
const LOGIN_ROW = { source: "login", need: "you", repo: "", name: "claude", headline: "The fleet's claude login expired.",
  state: "expired", url: "/#health", fix: "skein login", asked: iso(now - 30 * min) };
fakeQueue = [LOGIN_ROW];
fakeStanding = { standing: "needs-you", rows: 1 };
await page.evaluate(() => Promise.all([loadQueue(), loadInboxLists()]));
const headline = async () => [await page.locator("#inboxsub").innerText(), await page.title(), (await rows()).length];

// What would make this fail: a dead login's queue row left out of the Inbox, or its item drawn
// from health (which says nothing of it here), the moment printed as the server wrote it, the
// rail or the headline not counting it, or no answer to press.
await check("a dead fleet login is an Inbox item that says when and how, and offers its login", async () => {
  const expired = /^The fleet's claude login expired \d{4}-\d\d-\d\d \d\d:\d\d\.$/;
  if (!(await until(async () => { const r = await rows(); return r.length === 1 && expired.test(r[0]); }))) {
    throw new Error(`rows: got ${JSON.stringify(await rows())}, want the one login row, matching ${expired}`);
  }
  const tag = await page.locator("#inboxlist .qrow .tag").innerText();
  if (tag.toLowerCase() !== "sign in") throw new Error(`tag: ${tag}`);
  if ((await page.locator("#inboxcount").innerText()) !== "1") throw new Error(`count: ${await page.locator("#inboxcount").innerText()}`);
  if (JSON.stringify(await headline()) !== JSON.stringify(["1 needs you", "(1) skein", 1])) throw new Error(`headline: ${JSON.stringify(await headline())}`);
  const opts = await answerLabels();
  if (JSON.stringify(opts) !== JSON.stringify(["1 Log in to claude"])) throw new Error(`answers: ${JSON.stringify(opts)}`);
  if (!/Log in to claude, below, opens its sign-in in a terminal here/.test(await detail.innerText())) throw new Error("the detail does not say what clears it");
});

// What would make this fail: the answer sending something instead of opening the sign-in, the
// socket aimed at another route, or the key not pressing it.
await check("its key opens the sign-in terminal on the login route", async () => {
  await page.locator("#inboxlist .qrow").first().click();
  await page.keyboard.press("1");
  if (!(await until(loginOpen))) throw new Error("no login terminal is on screen");
  const asked = await sockets();
  if (asked.length !== 1 || !/\/api\/login\/claude\/terminal(\?|$)/.test(asked[0])) throw new Error(`it asked for ${JSON.stringify(asked)}`);
});

// What would make this fail: "signed in" taken from the terminal closing rather than from health
// read after it, the item taken away while the login is still dead, or the server's last sentence
// lost; or no next step said.
await check("a sign-in that did not take keeps the item, and says what the server said and what to do", async () => {
  await loginEnds("login exited 1 — nothing changed");
  if (!(await until(async () => !(await loginOpen())))) throw new Error("the login terminal did not close");
  if (!(await until(async () => (await detail.locator(".idsaid").count()) === 1))) throw new Error("the item says nothing about the sign-in");
  const said = await detail.locator(".idsaid").innerText();
  if (said !== "Login exited 1 — nothing changed. claude is still not signed in; try again with Log in to claude. Until one works, every box that starts or restarts has no working claude login.") throw new Error(`said: ${said}`);
  if ((await rows()).length !== 1) throw new Error(`rows: ${JSON.stringify(await rows())}`);
});

// What would make this fail: the queue not read again when the terminal closes (the item would
// stay until the next read, saying nothing), health not read again then (no notice), or the outcome
// not said once its item has gone.
//
// Two reads end the sign-in, and the page draws each as it lands: the queue's, which takes the
// item away, and health's, after which the outcome is said (`ibLogin`). Health is the real
// server's, so on a loaded runner it lands after the queue. And the stubbed stream can draw the
// queue from before the sign-in for a second after (`streamFromRoutes`): its read began before the
// stub changed, and the page takes a stream's queue as the newest. With health live the old login
// row is hidden, so the page is calm under the old headline. So the headline and the notice are
// each waited for, not read the moment the item goes (SKEIN-1973).
await check("a sign-in that worked takes the item away at once and says so", async () => {
  await detail.locator(".opt", { hasText: "Log in to claude" }).click();
  if (!(await until(loginOpen))) throw new Error("no login terminal is on screen");
  // The login works: health says so, and the queue's next read has no login row and is calm.
  signIn.live = true;
  fakeQueue = [];
  fakeStanding = { standing: "calm" };
  await loginEnds("every new box inherits this claude login, and 1 existing box(es) now hold it: alpha-main");
  if (!(await until(async () => (await page.locator(".icalm").count()) === 1))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  const calm = JSON.stringify(["nothing waiting", "skein", 0]);
  if (!(await until(async () => JSON.stringify(await headline()) === calm))) throw new Error(`headline: got ${JSON.stringify(await headline())}, want ${calm}`);
  const want = "Signed in to claude: every new box inherits this claude login, and 1 existing box(es) now hold it: alpha-main.";
  const notes = () => page.locator("#notices .ntext").allInnerTexts();
  if (!(await until(async () => (await notes()).includes(want)))) {
    throw new Error(`notices: got ${JSON.stringify(await notes())}, want one saying ${JSON.stringify(want)}`);
  }
});

// What would make this fail: the box-at-the-sign-in-screen check offering a login while the fleet
// holds a working one (its fix is then a restart), or not offering one while it holds none.
await check("a box at the sign-in screen offers the login only while the fleet holds none", async () => {
  fakeStanding = null;
  fakeQueue = [{ source: "setup", need: "you", repo: "", name: "agent_login", state: "unsatisfied", url: "/#health",
    headline: "alpha-main has no Claude login, so Claude Code will ask to sign in before starting",
    fix: "Restart, on alpha-main's page or on this row of the Inbox — the fleet holds a working login, and a start hands it to the box" }];
  await page.evaluate(() => loadQueue());
  const atSignIn = async () => { const r = await rows(); return r.length === 1 && r[0].startsWith("alpha-main has no Claude login"); };
  if (!(await until(atSignIn))) throw new Error(`rows: got ${JSON.stringify(await rows())}, want the one row of alpha-main at the sign-in screen`);
  await page.locator("#inboxlist .qrow").first().click();
  if ((await detail.locator(".opt").count()) !== 0) throw new Error("a login is offered while the fleet holds one");
  signIn.live = false;
  await page.evaluate(() => loadInboxLists());
  const opts = answerLabels;
  if (!(await until(async () => (await opts()).includes("1 Log in to claude")))) throw new Error(`answers: ${JSON.stringify(await opts())}`);
  await page.evaluate(() => { window.WebSocket = window.__realWS; });
});

console.log("\na box at the sign-in screen, restarted from its item");
// The restart route is faked in the browser: what a restart does is `sandbox::restart_box`'s, and
// a real one needs a fleet. The box's state is taken over too, since a box whose state reads as
// stopped has nothing to restart (`boxRestartPlan`). What is under test is which restart the page
// sends, that it asks first, and that it says from health read after it what became of the box.
const SIGNIN_ROW = { source: "setup", need: "you", repo: "", name: "agent_login", state: "unsatisfied", url: "/#health",
  headline: `${BOX} has no Claude login, so Claude Code will ask to sign in before starting`,
  fix: `Restart, on ${BOX}'s page or on this row of the Inbox — the fleet holds a working login, and a start hands it to the box` };
const boxState = { state: "stale" };
await page.route("**/api/boxes", async route => {
  const res = await route.fetch();
  const list = await res.json();
  const had = Array.isArray(list) && list.some(b => b && b.name === BOX);
  const mine = { name: BOX, repo: "alpha", agent: "claude", cover: "", stale: [], state: boxState.state };
  route.fulfill({ response: res, json: had ? list.map(b => b.name === BOX ? { ...b, ...mine } : b) : [...(list || []), mine] });
});
const restarts = [];
const restartAnswers = [];
await page.route(`**/api/boxes/*/restart*`, async route => {
  const req = route.request();
  restarts.push({ path: new URL(req.url()).pathname, method: req.method(), body: req.postData() || null });
  const answer = restartAnswers.shift() || { clears: false };
  if (answer.clears) { signIn.boxes = []; fakeQueue = []; }
  const { clears, ...sent } = answer;
  route.fulfill({ status: sent.error ? 409 : 200, json: sent });
});
signIn.live = true;
signIn.boxes = [BOX];
fakeQueue = [SIGNIN_ROW];
await page.evaluate(() => Promise.all([loadBoxes(), loadQueue(), loadInboxLists()]));

// What would make this fail: the row offering nothing to press once the fleet's login works, the
// boxes read from the headline's prose rather than the check's `boxes`, or a stopped box sent a
// restart (there is nothing running to restart, and the route would say so after the fact).
await check("once the fleet's login works, the row offers a restart of its box, and a stopped one says to open it", async () => {
  if (!(await until(async () => JSON.stringify(await answerLabels()) === JSON.stringify([`1 Restart ${BOX}`])))) throw new Error(`answers: ${JSON.stringify(await answerLabels())}`);
  await detail.locator(".opt", { hasText: `Restart ${BOX}` }).click();
  if (!(await until(async () => (await detail.locator(".idsaid").count()) === 1))) throw new Error("the item says nothing");
  const said = await detail.locator(".idsaid").innerText();
  if (!said.startsWith(`${BOX} is not running, so there is nothing to restart. Open it to start it`)) throw new Error(`said: ${said}`);
  if ((await detail.locator(`.idsaid [data-open="${BOX}"]`).count()) !== 1) throw new Error("no way to open the box from what it says");
  if (restarts.length) throw new Error(`sent ${JSON.stringify(restarts)}`);
});

// What would make this fail: the agent-only restart sent (the launcher hands a box the fleet's
// login only as the box starts, so the agent would open on the same screen), sent without asking,
// a question that does not say why the whole box, or Escape not taking the question back.
await check("its Restart is the whole box's, asked first as the box view asks it, and Escape takes it back", async () => {
  boxState.state = "idle";
  await streamAskedAgain(page);
  await page.evaluate(() => loadBoxes());
  await detail.locator(".opt", { hasText: `Restart ${BOX}` }).click();
  if (!(await until(async () => (await page.locator("#ibrestartask").count()) === 1))) throw new Error("nothing was asked");
  const asked = await page.locator("#ibrestartask").textContent();
  if (!asked.includes(`Restart ${BOX}?`) || !asked.includes("This box started before the fleet held a working Claude login, so restarting Claude alone won't pick it up.")) throw new Error(`asked: ${asked}`);
  if ((await page.locator("#ibrestartyes").innerText()) !== "Restart box") throw new Error(`button: ${await page.locator("#ibrestartyes").innerText()}`);
  if (!(await page.evaluate(() => document.activeElement && document.activeElement.id === "ibrestartno"))) throw new Error("Cancel does not have the focus");
  await page.keyboard.press("Escape");
  if (!(await until(async () => (await page.locator("#ibrestartask").count()) === 0))) throw new Error("Escape left the question up");
  if (restarts.length) throw new Error(`sent ${JSON.stringify(restarts)}`);
});

// SKEIN-2097. What would make this fail: the question kept when its item goes, so it is up again on
// the next item of the kind, whose Restart then takes no press until Escape.
await check("a Restart being asked goes with its item, and the next one asks for itself", async () => {
  await detail.locator(".opt", { hasText: `Restart ${BOX}` }).click();
  if (!(await until(async () => (await page.locator("#ibrestartask").count()) === 1))) throw new Error("nothing was asked");
  const draw = async (boxes, queue) => { signIn.boxes = boxes; fakeQueue = queue; await page.evaluate(() => Promise.all([loadQueue(), loadInboxLists()])); };
  await draw([], []);
  if (!(await until(async () => (await page.locator(".icalm").count()) === 1))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  await draw([BOX], [SIGNIN_ROW]);
  const restart = detail.locator(".opt", { hasText: `Restart ${BOX}` });
  await restart.waitFor();
  if (await page.locator("#ibrestartask").count()) throw new Error("the question asked before is up again");
  await restart.click();
  if (!(await until(async () => (await page.locator("#ibrestartask").count()) === 1))) throw new Error("its Restart asked nothing");
  await page.locator("#ibrestartno").click();
  if (restarts.length) throw new Error(`sent ${JSON.stringify(restarts)}`);
});

// What would make this fail: success taken from the route's answer rather than health read after
// it (the item would vanish while the box still opens on the sign-in screen), or nothing said.
await check("a restart that leaves the box at the sign-in screen keeps the item, and says so and what next", async () => {
  restartAnswers.push({ clears: false });
  await detail.locator(".opt", { hasText: `Restart ${BOX}` }).click();
  await page.locator("#ibrestartyes").click();
  if (!(await until(() => restarts.length === 1))) throw new Error(`${restarts.length} restarts sent`);
  const want = { path: `/api/boxes/${BOX}/restart`, method: "POST", body: null };
  if (JSON.stringify(restarts[0]) !== JSON.stringify(want)) throw new Error(`sent ${JSON.stringify(restarts[0])}`);
  if (!(await until(async () => (await detail.locator(".idsaid").count()) === 1))) throw new Error("the item says nothing");
  const said = await detail.locator(".idsaid").innerText();
  if (!said.startsWith(`${BOX} restarted. It still opens on Claude Code's sign-in screen`)) throw new Error(`said: ${said}`);
  if ((await rows()).length !== 1) throw new Error(`rows: ${JSON.stringify(await rows())}`);
});

// Health can stop naming the box while its item is still up, and the restart is then the agent's.
// What would make this fail: inbox.js saying the refusal with nothing to press.
await check("an agent's restart the server answers is out of date is asked about whole", async () => {
  const before = restarts.length;
  restartAnswers.push({ error: "older", stale: ["launcher"] });
  await page.evaluate(b => {
    const plan = boxRestartPlan({ ...boxNamed(b), cover: "", stale: [] }, groupOf);
    ibRestartNow(ibSelected(ibItems()), b, plan);
  }, BOX);
  if (!(await until(async () => (await page.locator("#ibrestartask").count()) === 1))) throw new Error("nothing was asked");
  if (!(await page.locator("#ibrestartask").textContent()).includes("This box started before the last update")) throw new Error(`asked: ${await page.locator("#ibrestartask").textContent()}`);
  if (JSON.stringify(restarts.slice(before).map(r => r.path)) !== JSON.stringify([`/api/boxes/${BOX}/restart-agent`])) throw new Error(`sent ${JSON.stringify(restarts.slice(before))}`);
  await page.locator("#ibrestartno").click();
  restarts.length = before;
});

// What would make this fail: the row left up once health no longer names the box, or the
// recovery not said once its item has gone.
await check("a restart that takes the box past the sign-in screen takes the item away and says so", async () => {
  restartAnswers.push({ clears: true });
  await detail.locator(".opt", { hasText: `Restart ${BOX}` }).click();
  await page.locator("#ibrestartyes").click();
  if (!(await until(() => restarts.length === 2))) throw new Error(`${restarts.length} restarts sent`);
  if (!(await until(async () => (await page.locator(".icalm").count()) === 1))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  // The notice is put up when the restart's answer is read, which can come after the list's re-read
  // has already left the Inbox calm, so it is waited for rather than read once.
  const said = `${BOX} restarted. It started with the fleet's login, and Claude Code no longer waits at its sign-in screen.`;
  const notes = () => page.locator("#notices .ntext").allInnerTexts();
  if (!(await until(async () => (await notes()).includes(said)))) throw new Error(`notices: ${JSON.stringify(await notes())}`);
});

console.log("\nCI on a default branch");
// A `queue::Row` as `queue::ci_rows` spells it (`ci::tests` covers how the server comes to have it,
// against a fake GitHub): a red commit. CI skein cannot read is never a row (SKEIN-1920).
const CI_RED = {
  source: "ci", need: "you", repo: "beta", name: "acme/beta", state: "red", waiting_secs: 300,
  headline: "clippy and ui tests failed on master at a1b2c3d", fix: "A later commit on master whose checks pass.",
  url: "https://github.com/acme/beta/actions/runs/1/job/2",
};
fakeQueue = [CI_RED];
await page.evaluate(() => loadQueue());
// What would make this fail: `ci` rows dropped (a kind the Inbox does not know), the red one not
// drawn as a failure or not naming its jobs and commit, a CI row offered an "Open box" as if its
// repository were a box, or the failing job's link not shown.
await check("a red default branch is one failed item naming its jobs and commit", async () => {
  if (!(await until(async () => JSON.stringify(await rows()) === JSON.stringify(["clippy and ui tests failed on master at a1b2c3d."])))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
  const tags = (await page.locator("#inboxlist .qrow .tag").allInnerTexts()).map(t => t.toLowerCase());
  if (JSON.stringify(tags) !== JSON.stringify(["ci failed"])) throw new Error(`tags: ${JSON.stringify(tags)}`);
  const red = page.locator("#inboxlist .qrow").first();
  if ((await red.locator(".tag.bad").count()) !== 1) throw new Error("the red commit is not drawn as a failure");
  await red.click();
  if (!(await until(async () => (await detail.locator("a", { hasText: "Open the failing job" }).count()) === 1))) throw new Error("no link to the failing job");
  if (await detail.locator("a", { hasText: "Open the failing job" }).getAttribute("href") !== CI_RED.url) throw new Error("the link goes elsewhere");
  if (await detail.locator("button", { hasText: "Open box" }).count()) throw new Error("a repository is offered as a box");
  if (!(await detail.innerText()).includes(CI_RED.fix)) throw new Error("the item does not say what clears it");
});
// What would make this fail: the item outliving its row, which a passing commit takes away.
await check("a passing commit's queue, with the row gone, takes the item away", async () => {
  fakeQueue = [];
  await page.evaluate(() => loadQueue());
  if (!(await until(async () => (await rows()).length === 0))) throw new Error(`rows: ${JSON.stringify(await rows())}`);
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
await closeBrowser(browser);
listener.close();
gateway.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

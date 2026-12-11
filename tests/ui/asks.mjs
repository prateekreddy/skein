// A box's question, answered in the Inbox at /next, from the real server reading a real queue
// (SKEIN-1061, moved to /next by SKEIN-1634).
//
// Every word on the item is the box's own: it wrote the file, in a drop-box bound read-write into
// it. So the Inbox shows the question as plain text — a `<b>` in it is two characters and a letter,
// not bold — and the offered answers become buttons whose labels are escaped. What is pressed goes
// back to the host and into the box's inbox in the approved words, the question leaves the list,
// and it is listed under "Answered today".
//
// Four waiting questions: one offering answers (and trying markup in both its text and a label),
// one offering none (so the owner types a line), one to dismiss, and one offering answers that the
// owner answers in their own words instead (SKEIN-1466). And two the owner answered earlier, one a
// day ago and one three days ago.
//
// **What is still checked on the current cockpit, because /next has no counterpart**, all of it
// before anything is answered: the `/#askq` link opening the questions panel (/next has no panel;
// the Inbox is a page of its own), the answered questions under one closed "Answered" row that a
// redraw keeps open once opened, a question answered three days ago left off it while one a day
// old is on it (/next lists only today's decisions, so neither is shown there), and the card's line
// saying whose words these are. Everything from the Decisions strip on is /next's.
//
//   node tests/ui/asks.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
const API_TOKEN = "skein-test-" + "t".repeat(53);
const BOX = "web-main";

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "ui-asks");
  const home = path.join(root, "home");
  const fleet = path.join(root, "fleet");
  fs.mkdirSync(home, { recursive: true });
  fs.writeFileSync(path.join(home, "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "example" }));
  fs.writeFileSync(path.join(home, "repos.json"), "[]");
  fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
  // The box's questions, where `asks::requests_dir` reads them: one directory per box.
  const asked = path.join(fleet, ".skein", "asks", "requests", BOX);
  fs.mkdirSync(asked, { recursive: true });
  const put = (id, body) => fs.writeFileSync(path.join(asked, `${id}.json`), JSON.stringify({ id, box: BOX, ...body }));
  put("q-00000001", {
    question: "Should I <b>drop</b> the old fixtures table?",
    options: ["<i>Drop</i> it", "Keep it"], asked: "2026-09-24T10:12:00Z",
    // What the box says about itself, which is nobody's answer.
    state: "answered", answer: "Keep it",
  });
  put("q-00000002", { question: "Which port should the dev server use?", asked: "2026-09-24T10:13:00Z" });
  put("q-00000003", { question: "Is this still wanted?", options: ["Yes", "No"], asked: "2026-09-24T10:14:00Z" });
  put("q-00000004", { question: "Merge the two config files?", options: ["Merge them", "Leave them"], asked: "2026-09-24T10:15:00Z" });
  // Answered earlier: the box's file, and the host's record of the answer where `asks::decision_path`
  // keeps it, decided a day and three days before this run.
  const day = 24 * 60 * 60 * 1000;
  const decided = path.join(home, "asks", BOX);
  fs.mkdirSync(decided, { recursive: true });
  for (const [id, question, answer, ago] of [
    ["q-00000005", "Turn the debug logging off?", "Yes, off for good", 1 * day],
    ["q-00000006", "Rename the cache directory?", "No, keep the old name", 3 * day],
  ]) {
    put(id, { question, options: ["Yes", "No"], asked: "2026-09-20T09:00:00Z" });
    fs.writeFileSync(path.join(decided, `${id}.json`), JSON.stringify({
      id, box: BOX, question, options: ["Yes", "No"], asked: "2026-09-20T09:00:00Z",
      state: "answered", answer, decided: new Date(Date.now() - ago).toISOString(),
    }));
  }
  return { root, home, fleet };
}

const fx = makeFixture();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_REGISTRY: path.join(fx.root, "sandboxes.json"),
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: fx.fleet,
  },
});

const { value: check, report } = ledger();
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
const { errors, sayBlips } = erring(page, { say: (kind, text) => `${kind}: ${text}` });
const until = async (f, ms = 8000) => {
  for (let t = 0; t < ms; t += 200) { if (await f()) return true; await page.waitForTimeout(200); }
  return !!(await f());
};
const card = text => page.locator("#askq .msg", { hasText: text }).first();
// The text of the first match, or null when there is none — so a check reads a missing element as a
// wrong answer rather than waiting out Playwright's timeout and failing the whole suite.
const textOf = async loc => (await loc.count()) ? (await loc.first().textContent()).trim() : null;
const inbox = () => {
  const dir = path.join(fx.home, "boxes", BOX, "inbox");
  if (!fs.existsSync(dir)) return [];
  return fs.readdirSync(dir).sort().map(f => JSON.parse(fs.readFileSync(path.join(dir, f), "utf8")))
    .map(m => `${m.kind}: ${m.body}`);
};

const list = page.locator("#inboxlist");
const rowOf = text => page.locator("#inboxlist .qrow", { hasText: text }).first();
const detail = page.locator("#inboxdetail");
const labelsOf = async () => (await detail.locator(".opt .ot").allInnerTexts()).map(t => t.replace(/\s+/g, " ").trim());
// Select the question's row and wait for its answers to be built from its record.
const open = async text => {
  await rowOf(text).click();
  await until(async () => (await detail.locator(".idask").innerText().catch(() => "")).includes(text)
    && (await detail.locator("#inboxreply").count()) === 1);
};
const gone = text => until(async () => (await rowOf(text).count()) === 0);

try {
  // ── the current cockpit: what /next has no counterpart for ─────────────────────────────────
  // By the link `/v2` opens for a question row: the hash names the panel (SKEIN-1375).
  await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}#askq`, { waitUntil: "domcontentloaded" });
  // **What would make this fail:** the hash router not run at boot, or `#askq` naming no panel.
  check("a link to /#askq opens the questions panel, and leaves the address clean",
    { open: await until(() => page.evaluate(() => document.getElementById("askq").classList.contains("open"))),
      hash: await page.evaluate(() => location.hash) },
    { open: true, hash: "" });

  // Answered questions are kept out of the way (SKEIN-1466).
  const done = page.locator("#askq details.aq-done");
  // **What would make this fail:** the decided questions drawn in the list as before rather than
  // under a `<details>`, or that `<details>` drawn `open` for a viewer who never opened it.
  check("answered questions sit under one closed row, their answers out of sight", {
    row: await until(async () => (await done.count()) === 1) && (await textOf(done.locator("summary"))),
    open: (await done.count()) ? await done.evaluate(d => d.open) : null,
    seen: await card("debug logging").isVisible(),
  }, { row: "Answered · 1", open: false, seen: false });
  // **What would make this fail:** `ASKQ_DECIDED_SHOWN_MS` longer than three days, or the filter on
  // the decision time dropped from `askqListHtml`.
  check("a question answered three days ago is not shown at all, though its record stays",
    { cards: await page.locator("#askq .msg", { hasText: "cache directory" }).count(),
      record: fs.existsSync(path.join(fx.home, "asks", BOX, "q-00000006.json")) },
    { cards: 0, record: true });
  // **What would make this fail:** `ASKQ_DECIDED_SHOWN_MS` under a day, so the recent answer goes
  // too; or the summary not opening its `<details>`.
  if (await done.count()) await done.locator("summary").click();
  check("opening the row shows the question answered a day ago, with the answer given", {
    seen: await until(() => card("debug logging").isVisible()),
    said: (await textOf(card("debug logging").locator(".sq-row")))?.replace(/ · .*$/, ""),
  }, { seen: true, said: 'answered: "Yes, off for good"' });
  // **What would make this fail:** the `toggle` listener not saving the state, or `askqListHtml`
  // not reading it back — the redraw replaces the `<details>`, and a fresh one is closed.
  await page.evaluate(() => loadAskq());
  check("the row stays open across a redraw of the panel, once this viewer opened it",
    await page.evaluate(() => document.querySelector("#askq details.aq-done")?.open ?? null), true);
  await until(async () => (await card("fixtures table").locator(".sq-meta").count()) > 0);
  check("the card says whose words these are", (await card("fixtures table").locator(".sq-meta").first().textContent()).trim(),
    "question · asked by web-main — its own words, unverified · 2026-09-24 10:12");

  // ── the Inbox at /next ─────────────────────────────────────────────────────────────────────
  await page.goto(`http://127.0.0.1:${door.port}/next?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  // This fixture has no boxes, so first run opens its walk over the Inbox once the boxes are read
  // (`frAfterBoxes`); wait for that, then open the Inbox as a person would.
  await page.waitForFunction(() => FR.opened, null, { timeout: 15000 });
  await page.locator("#nav-inbox").click();
  // One item per waiting question, the one whose own file claims it is answered included, each in
  // the box's words as plain text. **What would make this fail:** `asks::decided_over` believing
  // the box's `state`, or a row's text drawn without `esc`.
  check("the Inbox lists every waiting question, the box's self-answered one too",
    await until(async () => (await list.locator(".qrow").count()) === 4), true);
  check("a listed question shows `<b>` as the characters", {
    text: await rowOf("fixtures table").locator(".qtext").innerText(),
    bold: await list.locator(".qtext b").count(),
  }, { text: "Should I <b>drop</b> the old fixtures table?", bold: 0 });

  await open("fixtures table");
  check("the question is drawn with its offered answers, a reply field and Dismiss to press", {
    labels: await labelsOf(),
    reply: await detail.locator("#inboxreply").count(),
    dismiss: await detail.locator("[data-dismiss]").count(),
  }, { labels: ["1 <i>Drop</i> it", "2 Keep it"], reply: 1, dismiss: 1 });
  // **What would make this fail:** the question drawn without `esc` — `<b>` becomes an element,
  // and the text reads "drop" rather than "<b>drop</b>"; a label likewise.
  check("`<b>` in a question is shown as the characters, not as bold, and a label is escaped too", {
    text: await detail.locator(".idask").innerText(),
    bold: await detail.locator(".idask b").count(),
    italic: await detail.locator(".opt i").count(),
  }, { text: "Should I <b>drop</b> the old fixtures table?", bold: 0, italic: 0 });

  // Answering with a label: the host records it, the box's inbox gets the approved line, and the
  // question leaves the list. **What would make this fail:** the label's text changed on the way,
  // or the queue's cache serving the answered question (`queue::forget_decisions` not called).
  await detail.locator(".opt", { hasText: "Drop" }).click();
  const first = path.join(fx.home, "asks", BOX, "q-00000001.json");
  check("pressing an offered answer answers it, and the question leaves the list", {
    gone: await gone("fixtures table"),
    answer: fs.existsSync(first) && JSON.parse(fs.readFileSync(first, "utf8")).answer,
  }, { gone: true, answer: "<i>Drop</i> it" });

  // No options: the reply field and Send, and nothing else to press.
  await open("dev server");
  check("a question with no options offers a reply field and Send answer",
    { field: await detail.locator("#inboxreply").count(), labels: await labelsOf(), send: await detail.locator("[data-reply]").innerText() },
    { field: 1, labels: [], send: "Send" });
  await detail.locator("#inboxreply").fill("7979");
  await detail.locator("[data-reply]").click();
  await gone("dev server");

  // Options offered, and the owner answers in their own words instead (SKEIN-1466).
  // **What would make this fail:** `inboxAnswers` offering the reply field only when there are no
  // options, or `asks::answer` refusing a label the question did not offer.
  await open("config files");
  await detail.locator("#inboxreply").fill("Merge them, but keep a backup");
  await detail.locator("[data-reply]").click();
  await gone("config files");
  const recorded = path.join(fx.home, "asks", BOX, "q-00000004.json");
  check("an answer typed on a question that offered options is recorded as typed", {
    state: fs.existsSync(recorded) && JSON.parse(fs.readFileSync(recorded, "utf8")).state,
    answer: fs.existsSync(recorded) && JSON.parse(fs.readFileSync(recorded, "utf8")).answer,
  }, { state: "answered", answer: "Merge them, but keep a backup" });

  // Dismiss frees the slot, and says so to the box.
  await open("still wanted");
  await detail.locator("[data-dismiss]").click();
  const third = path.join(fx.home, "asks", BOX, "q-00000003.json");
  check("a dismissed question is recorded as dismissed and leaves the list", {
    gone: await gone("still wanted"),
    state: fs.existsSync(third) && JSON.parse(fs.readFileSync(third, "utf8")).state,
  }, { gone: true, state: "dismissed" });

  // **What would make this fail:** the list not refreshed after an answer, or the queue's cache
  // serving the answered questions for its window.
  check("once all four are answered the Inbox has nothing waiting",
    await until(async () => (await page.locator(".icalm").count()) === 1, 3000), true);

  await until(async () => inbox().length === 4);
  check("each answer reached the box's inbox once, quoting its question", inbox().sort(), [
    'answer: question q-00000001 "Should I <b>drop</b> the old fixtures table?", answered "<i>Drop</i> it"',
    'answer: question q-00000002 "Which port should the dev server use?", answered "7979"',
    'answer: question q-00000003 "Is this still wanted?" was dismissed without an answer',
    'answer: question q-00000004 "Merge the two config files?", answered "Merge them, but keep a backup"',
  ]);
  // **What would make this fail:** the decisions sorted oldest first, or by when they were asked
  // rather than when they were decided; or yesterday's answer listed as today's.
  const today = page.locator("#inboxtoday .irow .ib-what");
  await until(async () => (await today.count()) === 4);
  check("Answered today lists today's four, the newest first, and not the one from yesterday",
    (await today.allTextContents()).map(t => t.trim()), [
      "Dismissed Is this still wanted?",
      'Answered "Merge them, but keep a backup" Merge the two config files?',
      'Answered "7979" Which port should the dev server use?',
      'Answered "<i>Drop</i> it" Should I <b>drop</b> the old fixtures table?',
    ]);

  sayBlips();
  check("neither page raised an error", errors, []);
} catch (e) {
  check("the suite could run at all", String((e && e.message) || e), "it ran");
}

await browser.close();
const failed = report();
if (failed.length) console.log(`\nserver log:\n${log()}`);
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 });
process.exit(failed.length || leftRunning.length ? 1 : 0);

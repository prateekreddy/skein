// Searching a box's transcript on /next, the way a person does it (SKEIN-1323, carried to /next by
// SKEIN-1722): type in the Transcript tab, narrow by whose words, widen to every session, and click
// a result — one older than the window the tab has loaded, and one in another session — to land on
// that message with the match marked. And ⌘F / Ctrl+F, which opens that search from anywhere a box
// is open, the box's own terminal included.
//
// The server and the records are real: `skein-server` reads a fleet box's `claude-projects/` off
// the fixture's host state, exactly as it reads a real box's. Only the terminal socket is
// Playwright's (`routeWebSocket`), because what is asserted there is the bytes the page sends —
// that Ctrl+F is NOT one of them.
//
// # How each check is made to fail
//
// Planted, the page rebuilt, run and restored, each turning the named check red:
//
// - `txFindQuery` sending `who: "both"` always: "you", "agent" each fail.
// - `txFindQuery` sending `scope: "session"` always: "all sessions finds the earlier session's message too".
// - `showTranscript` dropping `&session=&at=`: "a result older than the loaded window opens at that
//   message, marked", "the way back…" and "a result in another session…".
// - `txMark` returning at once: the same check, on its mark.
// - The field's Escape branch removed: "Escape in the field clears the search".
// - `.txfind` with `flex-wrap:nowrap`: "in a narrow window the choice and toggle wrap under the field".
// - The capture-phase ⌘F listener in box-transcript.js made a bubble-phase one: "Ctrl+F from inside
//   the terminal…" (the terminal sees ^F first).
// - Its `boxOpen` test dropped: "with no box open, Ctrl+F is left to the browser".
// - `saidBy` answering "you" for all but the agent: "a subagent's end is by the system…".
// - `parse_line` not reading a `queued_command`, or leaving a notice as it is: the same check.
// - Its `dialogOpen` test dropped: "with the palette open, Ctrl+F does nothing".
//
//   node tests/ui/txsearch.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const BOX = "txs-box";
const API_TOKEN = "s".repeat(64);

const user = (ts, text) => JSON.stringify({ type: "user", timestamp: ts, message: { role: "user", content: text } });
const claude = (ts, text, extra = []) => JSON.stringify({ type: "assistant", timestamp: ts,
  message: { role: "assistant", content: [{ type: "text", text }, ...extra] } });

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "skein-txsearch-ui");
  const home = path.join(root, "home");
  fs.mkdirSync(path.join(home, "places"), { recursive: true });
  fs.mkdirSync(path.join(root, "fleet"), { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), "{}");
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  // A placement record is what makes this a fleet box whose record skein reads off the host.
  fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({
    sandbox: "skein-fleet", ns_pid: 0, ns_start: 1, generation: "test-boot", home: "",
    tree: path.join(root, "tree"), sock: path.join(root, "fleet", BOX, "session.sock"),
  }));
  const slug = path.join(home, "boxes", BOX, "claude-projects", "-fixture");
  fs.mkdirSync(slug, { recursive: true });
  fs.writeFileSync(path.join(slug, "older.jsonl"), [
    user("2026-10-01T09:00:00Z", "is the gearbox from the earlier session fixed?"),
    claude("2026-10-01T09:00:05Z", "Not yet."),
  ].join("\n") + "\n");
  const hour = new Date(Date.now() - 3600_000);
  fs.utimesSync(path.join(slug, "older.jsonl"), hour, hour);
  // The current session: its first message sits behind 400K of bookkeeping, past the 256K the view
  // loads first, so it is outside the loaded window. The tool call mentions the gearbox too, and
  // search does not read tool calls.
  const filler = Array.from({ length: 4000 }, (_, i) =>
    JSON.stringify({ type: "mode", mode: "default", n: i, pad: "y".repeat(80) })).join("\n");
  const late = Array.from({ length: 60 }, (_, i) => user(`2026-10-02T10:${String(i).padStart(2, "0")}:00Z`, `status line ${i}, nothing to see`));
  fs.writeFileSync(path.join(slug, "current.jsonl"), [
    user("2026-10-02T08:00:00Z", "find the gearbox early on, before anything else"),
    filler,
    claude("2026-10-02T09:00:00Z", "The **gearbox** is in `src/gear.rs`.", [
      { type: "tool_use", name: "Grep", input: { pattern: "gearbox" } }]),
    ...late,
    JSON.stringify({ type: "user", timestamp: "2026-10-02T10:59:00Z", origin: { kind: "task-notification" },
      message: { role: "user", content: "<task-notification>\n<task-id>a1</task-id>\n<summary>a helper finished</summary>\n</task-notification>" } }),
    JSON.stringify({ type: "attachment", timestamp: "2026-10-02T10:59:30Z", attachment: { type: "queued_command",
      prompt: "typed while it worked", commandMode: "prompt", origin: { kind: "human" } } }),
    user("2026-10-02T11:00:00Z", "the newest ask"),
  ].join("\n") + "\n");
  return { root, home };
}

const { check, report } = ledger();
const fx = makeFixture();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
page.setDefaultTimeout(5000);
const noise = [];
page.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));
const sent = { agent: [], shell: [] };
await page.routeWebSocket(/\/api\/boxes\/[^/]+\/terminal/, ws => {
  const kind = new URL(ws.url()).searchParams.get("shell") === "1" ? "shell" : "agent";
  ws.onMessage(m => { sent[kind].push(typeof m === "string" ? m : Buffer.from(m).toString("latin1")); });
});

const until = async (what, f, ms = 6000) => {
  const deadline = Date.now() + ms;
  for (;;) {
    const got = await f();
    if (got) return got;
    if (Date.now() > deadline) throw new Error(`waited ${ms / 1000}s for ${what}`);
    await page.waitForTimeout(100);
  }
};
const P = "#bp-transcript";
const hits = () => page.$$eval(`${P} .txhit`, bs => bs.map(b => ({
  who: b.querySelector(".txhitwho span").textContent,
  mark: b.querySelector("mark")?.textContent || "",
  text: b.querySelector(".txsnip").textContent,
  where: b.querySelectorAll(".txhitwho span")[2]?.textContent || "",
})));
const count = () => page.$eval(`${P} #txcount`, e => e.textContent).catch(() => "");
// A search has answered once the header is no longer "searching…".
const answered = () => until("the search to answer", async () => { const c = await count(); return c && c !== "searching…" ? c : null; });
const openTx = async () => {
  await page.evaluate(b => { openBox(b); setPane(b, "transcript"); showBox(b); }, BOX);
  await until("the transcript", () => page.$(`${P} .txmsg`));
};
// Whether `sel` is drawn inside the conversation's scrolling area and on top.
const onScreen = sel => page.evaluate(sel => {
  const el = document.querySelector(sel), conv = document.querySelector("#txconv");
  if (!el || !conv) return false;
  const r = el.getBoundingClientRect(), c = conv.getBoundingClientRect();
  const y = Math.min(r.bottom - 2, Math.max(r.top + 2, c.top + 2));
  const hit = document.elementFromPoint(r.left + Math.min(20, r.width / 2), y);
  return r.bottom > c.top && r.top < c.bottom && !!hit && el.contains(hit);
}, sel);

await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await page.waitForFunction(() => typeof openBox === "function" && typeof showTranscript === "function");

console.log("\nthe search row");
await openTx();
await check("the loaded window does not reach the session's first message (the control)", async () => {
  const body = await page.textContent("#txconv");
  if (body.includes("find the gearbox early on")) throw new Error("the first message is already loaded; the fixture is not testing the older window");
  if (!body.includes("the newest ask")) throw new Error("the transcript did not render");
});
await check("a subagent's end is by the system, in a sentence, and what was typed by you, mid-turn too", async () => {
  const by = (await page.$$eval(`${P} .txmsg`, ms => ms.map(m => [m.querySelector(".txwho").firstChild.textContent, m.querySelector(".txtext").textContent]))).slice(-3);
  const want = [["system", "a helper finished"], ["you", "typed while it worked"], ["you", "the newest ask"]];
  if (JSON.stringify(by) !== JSON.stringify(want)) throw new Error(JSON.stringify(by));
});
await check("the search row is there, with the field, the three-way choice and the scope toggle", async () => {
  const got = await page.evaluate(() => ({
    placeholder: document.querySelector("#txq")?.placeholder,
    who: [...document.querySelectorAll("#txwho button")].map(b => `${b.textContent}${b.getAttribute("aria-pressed") === "true" ? "*" : ""}`),
    all: document.querySelector("#bp-transcript .txall")?.textContent.trim(),
  }));
  const want = { placeholder: "Search this conversation", who: ["you", "agent", "both*"], all: "all sessions" };
  if (JSON.stringify(got) !== JSON.stringify(want)) throw new Error(`got ${JSON.stringify(got)}`);
});
await check("the search row stays put while the conversation scrolls", async () => {
  const at = () => page.evaluate(() => {
    const q = document.querySelector("#txq").getBoundingClientRect();
    const hit = document.elementFromPoint(q.left + 10, q.top + q.height / 2);
    return { top: Math.round(q.top), onTop: hit?.id === "txq" };
  });
  const conv = await page.evaluate(() => { const c = document.querySelector("#txconv"); return c.scrollHeight > c.clientHeight + 200; });
  if (!conv) throw new Error("the conversation does not scroll, so this proves nothing");
  await page.evaluate(() => { document.querySelector("#txconv").scrollTop = 0; });
  const top = await at();
  await page.evaluate(() => { const c = document.querySelector("#txconv"); c.scrollTop = c.scrollHeight / 2; });
  const middle = await at();
  await page.evaluate(() => { const c = document.querySelector("#txconv"); c.scrollTop = c.scrollHeight; });
  const bottom = await at();
  if (!(top.onTop && middle.onTop && bottom.onTop) || top.top !== middle.top || top.top !== bottom.top)
    throw new Error(`the field moved or was covered: ${JSON.stringify({ top, middle, bottom })}`);
});

console.log("\nsearching");
await page.fill("#txq", "GEARBOX");
await check("typing searches the whole session, and a list replaces the conversation", async () => {
  const c = await answered();
  if (c !== "2 matches") throw new Error(`header ${JSON.stringify(c)}, want "2 matches"`);
  const shown = await page.evaluate(() => ({ conv: document.querySelector("#txconv").hidden, list: document.querySelector("#txresults").hidden }));
  if (!shown.conv || shown.list) throw new Error(`conversation hidden ${shown.conv}, list hidden ${shown.list}`);
  if (!(await page.isVisible("#txresults .txhit")) || await page.isVisible("#txconv")) throw new Error("the list is not what is on screen");
  const h = await hits();
  if (JSON.stringify(h.map(x => [x.who, x.mark])) !== JSON.stringify([["agent", "gearbox"], ["you", "gearbox"]]))
    throw new Error(`results ${JSON.stringify(h)}`);
});
for (const [label, want] of [["you", [["you", "gearbox"]]], ["agent", [["agent", "gearbox"]]], ["both", [["agent", "gearbox"], ["you", "gearbox"]]]]) {
  await check(`"${label}" lists only ${label === "both" ? "both sides" : "that side's"} messages`, async () => {
    await page.click(`#txwho button:text-is("${label}")`);
    await answered();
    const h = (await hits()).map(x => [x.who, x.mark]);
    if (JSON.stringify(h) !== JSON.stringify(want)) throw new Error(`results ${JSON.stringify(h)}`);
  });
}
await check("a result older than the loaded window opens at that message, marked", async () => {
  await page.click("#txresults .txhit:has-text('early on')");
  await until("the message", () => page.evaluate(() =>
    document.querySelector("#bp-transcript .txmsg.txfound .txtext")?.textContent.includes("early on")));
  const got = await page.evaluate(() => ({
    text: document.querySelector("#bp-transcript .txmsg.txfound .txtext").textContent,
    mark: [...document.querySelectorAll("#bp-transcript .txmsg.txfound mark.txmark")].map(m => m.textContent),
    query: document.querySelector("#txq").value,
    listHidden: document.querySelector("#txresults").hidden,
  }));
  if (got.text !== "find the gearbox early on, before anything else" || JSON.stringify(got.mark) !== '["gearbox"]'
      || got.query !== "GEARBOX" || !got.listHidden) throw new Error(JSON.stringify(got));
  if (!(await onScreen("#bp-transcript .txmsg.txfound"))) throw new Error("the message is not on screen");
  if ((await page.textContent("#txback").catch(() => "")) !== "back to the latest") throw new Error("no way back to the latest");
});
await check("the way back returns to the latest messages", async () => {
  await page.click("#txback");
  await until("the latest", async () => (await page.textContent("#txconv").catch(() => "")).includes("the newest ask") && !(await page.$("#txback")));
});
await check("coming back to the field brings the list back", async () => {
  await page.focus("#txq");
  await until("the list", () => page.evaluate(() => !document.querySelector("#txresults").hidden && !!document.querySelector("#txresults .txhit")));
});
await check("all sessions finds the earlier session's message too, and says which session", async () => {
  await page.check("#txall");
  await until("three matches", async () => (await count()).startsWith("3 matches"));
  const where = (await hits()).map(x => x.where);
  if (JSON.stringify(where) !== JSON.stringify(["this session", "this session", "session older"])) throw new Error(JSON.stringify(where));
  if ((await count()) !== "3 matches in 2 sessions") throw new Error(`header ${await count()}`);
});
await check("a result in another session opens that session at the message, marked", async () => {
  await page.click("#txresults .txhit:has-text('earlier session')");
  await until("the earlier session's message", () => page.evaluate(() =>
    document.querySelector("#bp-transcript .txmsg.txfound .txtext")?.textContent.includes("earlier session")));
  const got = await page.evaluate(() => ({
    text: document.querySelector("#bp-transcript .txmsg.txfound .txtext").textContent,
    mark: [...document.querySelectorAll("#bp-transcript .txmsg.txfound mark.txmark")].map(m => m.textContent),
    meta: document.querySelector("#txmeta").textContent,
    back: document.querySelector("#txback")?.textContent,
  }));
  if (got.text !== "is the gearbox from the earlier session fixed?" || JSON.stringify(got.mark) !== '["gearbox"]'
      || !got.meta.includes("an earlier session") || got.back !== "back to the current session") throw new Error(JSON.stringify(got));
  if (!(await onScreen("#bp-transcript .txmsg.txfound"))) throw new Error("the message is not on screen");
});
await check("no matches says so, and how many sessions it read", async () => {
  await page.fill("#txq", "nothing-like-this-anywhere");
  await until("no matches", async () => (await count()) === "no matches in 2 sessions");
});
await check("Escape in the field clears the search and shows the conversation", async () => {
  await page.focus("#txq");
  await page.keyboard.press("Escape");
  const got = await page.evaluate(() => ({
    value: document.querySelector("#txq").value,
    list: document.querySelector("#txresults").hidden,
    conv: document.querySelector("#txconv").hidden,
    marks: document.querySelectorAll("#bp-transcript mark.txmark").length,
  }));
  if (JSON.stringify(got) !== JSON.stringify({ value: "", list: true, conv: false, marks: 0 })) throw new Error(JSON.stringify(got));
});
await check("Clear on the list clears it too", async () => {
  await page.fill("#txq", "gearbox");
  await answered();
  await page.click("#txclear");
  const got = await page.evaluate(() => ({ value: document.querySelector("#txq").value, conv: document.querySelector("#txconv").hidden }));
  if (got.value !== "" || got.conv) throw new Error(JSON.stringify(got));
});

console.log("\nin a narrow window");
await check("in a narrow window the choice and toggle wrap under the field, and nothing scrolls sideways", async () => {
  // A view 504px wide, narrow enough that the field and its options do not fit on one line. Under
  // 720px the rail is a screen of its own, so the view is the window's width; between 721 and 900 the
  // rail is a 52px strip (screen 16), which leaves the view 669px or more, and there the row fits.
  await page.setViewportSize({ width: 504, height: 844 });
  await page.waitForTimeout(300);
  const got = await page.evaluate(() => {
    const q = document.querySelector("#txq").getBoundingClientRect();
    const o = document.querySelector("#bp-transcript .txopts").getBoundingClientRect();
    const pane = document.querySelector("#bp-transcript");
    return { wrapped: o.top >= q.bottom, inside: o.right <= innerWidth && q.right <= innerWidth && q.width > 150,
             page: document.documentElement.scrollWidth <= innerWidth, pane: pane.scrollWidth <= pane.clientWidth };
  });
  if (!got.wrapped || !got.inside || !got.page || !got.pane) throw new Error(JSON.stringify(got));
});
await page.setViewportSize({ width: 1400, height: 900 });

console.log("\n⌘F / Ctrl+F");
const openAgent = async () => {
  await page.evaluate(b => { setPane(b, "agent"); showBox(b); }, BOX);
  await page.waitForFunction(b => terms.get(b)?.ws.readyState === 1, BOX);
};
const searchFocused = () => page.evaluate(() => paneOf(NX.box) === "transcript" && document.activeElement?.id === "txq");
await check("Ctrl+F from inside the terminal opens the search, with the last query selected, and sends the terminal nothing", async () => {
  await openTx();
  await page.fill("#txq", "gearbox");
  await answered();
  await openAgent();
  await page.evaluate(b => terms.get(b).term.focus(), BOX);
  sent.agent.length = 0;
  await page.keyboard.press("Control+f");
  await until("the focused search", searchFocused);
  const sel = await page.evaluate(() => { const q = document.activeElement; return [q.value, q.selectionStart, q.selectionEnd]; });
  if (JSON.stringify(sel) !== JSON.stringify(["gearbox", 0, 7])) throw new Error(`field ${JSON.stringify(sel)}`);
  await page.waitForTimeout(300);
  if (sent.agent.join("").includes("\x06")) throw new Error("the terminal was sent ^F");
});
await check("Cmd+F opens the search too", async () => {
  await openAgent();
  await page.evaluate(() => document.activeElement?.blur());
  await page.keyboard.press("Meta+f");
  await until("the focused search", searchFocused);
});
// Whether the page took the key from the browser: a listener after every one of the page's.
await page.evaluate(() => { window.__lastF = null; window.addEventListener("keydown", e => { if (e.key === "f") window.__lastF = e.defaultPrevented; }); });
await check("with no box open, Ctrl+F is left to the browser", async () => {
  await page.evaluate(() => { go("inbox"); document.activeElement?.blur(); });
  await page.keyboard.press("Control+f");
  const got = await page.evaluate(() => [window.__lastF, NX.place]);
  if (JSON.stringify(got) !== JSON.stringify([false, "inbox"])) throw new Error(`defaultPrevented, place: ${JSON.stringify(got)}`);
});
await check("with the palette open, Ctrl+F does nothing", async () => {
  await page.evaluate(b => openBox(b), BOX);
  await openAgent();
  await page.evaluate(() => openPalette());
  await page.keyboard.press("Control+f");
  await page.waitForTimeout(300);
  const got = await page.evaluate(() => [paneOf(NX.box), document.getElementById("pal").classList.contains("open")]);
  await page.evaluate(() => closePalette());
  if (JSON.stringify(got) !== JSON.stringify(["agent", true])) throw new Error(`pane, palette open: ${JSON.stringify(got)}`);
});

await check("no page errors", () => { if (noise.length) throw new Error(noise.slice(0, 5).join(" | ")); });

const failed = report({ log });
if (failed.length) console.log(`fixture kept for inspection: ${fx.root}`);
await browser.close();
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

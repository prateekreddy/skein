// Typing on /next while the stream redraws the page under it (SKEIN-2030), in a real browser
// against a real `skein-server`.
//
// Every stream event redraws the page (`renderAll`, boot.js), and a part drawn by writing its
// markup whole used to replace the field being typed in: the caret left it, the keys after went
// nowhere, and text the page does not keep was lost. Every redrawn part now goes through
// `redraw` (redraw.js). Here boxes and questions arrive in the fixture's files while keys are
// typed one at a time, and each check first sees that the part was in fact rebuilt during the
// typing, so a run where nothing arrived cannot pass.
//
// # How each check was made to fail
//
// - `redraw` not putting back what was typed (its `f.value = was.now` gone), on CI: "a repo's
//   setting being typed keeps its text and its caret while boxes arrive" and "an answer being
//   typed keeps its text and its caret while questions arrive" (the field reads the keys typed
//   after the last redraw).
// - `redraw` carrying values whatever the subject: "an answer typed for one question is not in
//   the next one's field, and is there on going back".
// - the `<select>` deferral gone: "a focused select is not rebuilt until it is left".
//
//   node tests/ui/next-keeptyping.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "k".repeat(64);
const FLEET = "skein-next-keeptyping";
const BOX = "alpha-main";
const min = 60 * 1000;
const now = Date.now();
const iso = ms => new Date(ms).toISOString();

const root = freshFixture(fixtureRoot(), "skein-next-keeptyping-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "https://github.com/acme/alpha.git", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
const listeners = [];
const place = async name => {
  fs.writeFileSync(path.join(home, "places", `${name}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  fs.mkdirSync(path.join(fleet, name), { recursive: true });
  const l = net.createServer(c => c.destroy());
  await new Promise(res => l.listen(path.join(fleet, name, "session.sock"), res));
  listeners.push(l);
};
await place(BOX);
const outbox = path.join(fleet, ".skein", "outbox", BOX);
fs.mkdirSync(outbox, { recursive: true });
const ask = (id, question, ago) => fs.writeFileSync(path.join(outbox, `${id}.json`),
  JSON.stringify({ schema: 1, id, kind: "question", at: iso(now - ago), body: { question, options: [], asked: iso(now - ago) } }));
const FIRST = "Which branch should the release cut from?";
const SECOND = "May I drop the old fixtures?";
ask("q-00000001", FIRST, 9 * min);
ask("q-00000002", SECOND, 8 * min);

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet, SKEIN_ATTACH_CMD: "exec cat", SKEIN_SHELL_CMD: "exec cat" },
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
// How many times the part's children were replaced since the last call, by a MutationObserver
// the page carries.
const watch = sel => page.evaluate(s => {
  window.__rebuilt = 0;
  window.__watch?.disconnect();
  window.__watch = new MutationObserver(ms => { if (ms.some(m => m.type === "childList" && m.removedNodes.length)) window.__rebuilt++; });
  window.__watch.observe(document.querySelector(s), { childList: true });
}, sel);
const rebuilt = () => page.evaluate(() => window.__rebuilt);
// Types `text` a key at a time, `arrive(i)` called between keys so the page is redrawn under it.
const typeWhile = async (text, arrive) => {
  for (let i = 0; i < text.length; i++) {
    await page.keyboard.type(text[i]);
    if (i % 3 === 0) await arrive(i);
    await page.waitForTimeout(120);
  }
  await page.waitForTimeout(600);
};
// The Inbox's row for a question; the fixture's failed checks are listed beside them.
const question = text => page.locator("#inboxlist .qrow").filter({ has: page.locator(".qtext", { hasText: text }) });
const focusedId = () => page.evaluate(() => document.activeElement && document.activeElement.id);
const caret = () => page.evaluate(() => [document.activeElement.selectionStart, document.activeElement.selectionEnd]);

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

console.log("\na repo's page");
await check("a repo's setting being typed keeps its text and its caret while boxes arrive", async () => {
  await page.locator('#railbody .rrepo[data-repo="alpha"] .rn').click();
  if (!(await until(() => page.locator("#rpbase").isVisible()))) throw new Error("no base branch field");
  await page.locator("#rpbase").click();
  await watch("#repopage");
  let n = 0;
  const text = "release/2026-12";
  await typeWhile(text, async () => { await place(`alpha-${++n}`); });
  const times = await rebuilt();
  if (!times) throw new Error("the repo's page was not redrawn while typing, so this proves nothing");
  const got = await page.locator("#rpbase").inputValue();
  if (got !== text) throw new Error(`after ${times} redraw(s) the field reads ${JSON.stringify(got)}`);
  if ((await focusedId()) !== "rpbase") throw new Error(`the focus is on ${JSON.stringify(await focusedId())}`);
  const [a, b] = await caret();
  if (a !== text.length || b !== text.length) throw new Error(`the caret is at ${a}-${b}`);
});

console.log("\nthe Inbox");
await check("an answer being typed keeps its text and its caret while questions arrive", async () => {
  await page.locator("#nav-inbox").click();
  if (!(await until(async () => (await question(SECOND).count()) === 1))) throw new Error("the two questions are not listed");
  await question(FIRST).click();
  if (!(await until(() => page.locator("#inboxreply").isVisible()))) throw new Error("no reply field");
  await page.locator("#inboxreply").click();
  await watch("#inboxlist");
  let n = 10;
  const text = "cut it from main";
  await typeWhile(text, async () => { ++n; ask(`q-000000${n}`, `Question ${n}?`, (20 - n) * min); });
  const times = await rebuilt();
  if (!times) throw new Error("the Inbox was not redrawn while typing, so this proves nothing");
  const got = await page.locator("#inboxreply").inputValue();
  if (got !== text) throw new Error(`after ${times} redraw(s) the field reads ${JSON.stringify(got)}`);
  if ((await focusedId()) !== "inboxreply") throw new Error(`the focus is on ${JSON.stringify(await focusedId())}`);
  const [a, b] = await caret();
  if (a !== text.length || b !== text.length) throw new Error(`the caret is at ${a}-${b}`);
});
await check("an answer typed for one question is not in the next one's field, and is there on going back", async () => {
  await question(SECOND).click();
  if (!(await until(async () => (await page.locator("#inboxdetail").innerText()).includes(SECOND)))) throw new Error("the second question is not shown");
  const other = await page.locator("#inboxreply").inputValue();
  if (other !== "") throw new Error(`the second question's field reads ${JSON.stringify(other)}`);
  await question(FIRST).click();
  if (!(await until(async () => (await page.locator("#inboxreply").inputValue()) === "cut it from main"))) {
    throw new Error(`back on the first, its field reads ${JSON.stringify(await page.locator("#inboxreply").inputValue())}`);
  }
});

console.log("\nan open menu");
await check("a focused select is not rebuilt until it is left", async () => {
  const got = await page.evaluate(async () => {
    const part = document.createElement("div");
    document.body.appendChild(part);
    const menu = n => `<select data-pick="x"><option value="a">a</option><option value="b">b</option></select><span>${n}</span>`;
    redraw(part, menu(1));
    const first = part.querySelector("select");
    first.focus();
    redraw(part, menu(2));
    const kept = part.querySelector("select") === first && part.querySelector("span").textContent === "1";
    first.blur();
    const after = part.querySelector("span").textContent;
    part.remove();
    return { kept, after };
  });
  if (!got.kept) throw new Error("the select was rebuilt while it had the focus");
  if (got.after !== "2") throw new Error(`once left the part reads ${JSON.stringify(got.after)}, not the last redraw`);
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-keeptyping-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
for (const l of listeners) l.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

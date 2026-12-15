// The mailbox at /next, read only (SKEIN-1726), in a real browser against a real `skein-server`.
//
// Real, all of it: a repo record whose store is a directory in this fixture, the messages boxes
// wrote into that store's `mailbox/`, the one skein delivered into a box's own inbox under the
// fixture's `$SKEIN_HOME`, and `GET /api/mailbox` reading both. One check replaces the route's
// answer with a failure, to see the page say so. What is asserted is the page, and the requests it
// made.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - palette.js without its `mailboxCommands()` line: "the palette opens the mailbox".
// - `mailboxRows` reversing the server's order: "every message is listed newest first, ...".
// - `mailboxRows` reading who a message is from out of `from`, which a box writes, rather than the
//   server's `sender`: "who each is from: skein's own marked as yours and a box's as its unchecked
//   claim".
// - the `/api/mailbox` entry gone from `NX_STALE` (boot.js), or the producer's look at the mailbox
//   gone (src/bin/skein-server/events.rs): "a message a box posts while it is open appears without
//   asking" (SKEIN-1523: the stream names the route when the mailbox's files move, in place of the
//   reader's five-second poll).
// - that entry reading again whether or not the reader is open: "Escape closes it and a message
//   posted after is not read".
// - `loadMailboxReader` replacing what was shown on a failed read: "a failed read is said, and
//   what was shown stays".
//
//   node tests/ui/next-mailbox.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "e".repeat(64);
const FLEET = "skein-next-mailbox";

const root = freshFixture(fixtureRoot(), "skein-next-mailbox-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
const store = path.join(root, "store", "alpha");
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "https://github.com/acme/alpha.git", work: path.join(root, "work", "alpha"), store,
  check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
// Each box's own reports, which is what marks a message to a box skein no longer has (SKEIN-1948).
fs.mkdirSync(path.join(store, "mailbox"), { recursive: true });
for (const name of ["alpha-1", "alpha-2"]) fs.mkdirSync(path.join(fleet, ".skein", "reports", name), { recursive: true });
const post = (dir, name, m) => { fs.mkdirSync(dir, { recursive: true }); fs.writeFileSync(path.join(dir, `${name}.json`), JSON.stringify(m)); };
post(path.join(store, "mailbox"), "m1", {
  from: "alpha-1", to: "broadcast", kind: "note", body: "the gates are slow today", ts: "2026-12-10T09:00:00Z", seenBy: ["alpha-2"],
});
post(path.join(store, "mailbox"), "m2", {
  // A box may write any `from` it likes; the page must not believe it.
  from: "skein", to: "ghost-9", kind: "handoff", branch: "fix/slow-gates", body: "yours now", ts: "2026-12-10T11:00:00Z",
});
post(path.join(home, "boxes", "alpha-2", "inbox"), "m3", {
  from: "skein", to: "alpha-2", kind: "answer", body: "Yes, push it.", ts: "2026-12-10T10:00:00Z",
});
const bin = path.join(root, "bin");
fs.mkdirSync(bin);
const sbx = path.join(bin, "sbx");
writeExecutable(sbx, "#!/bin/bash\ncase \"$1\" in\n  ls) echo '[]'; exit 0 ;;\nesac\nexit 0\n");

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_LS_CMD: `${sbx} ls --json`,
    SKEIN_ATTACH_CMD: "exec cat",
    SKEIN_SHELL_CMD: "exec cat",
    PATH: `${bin}:${process.env.PATH}`,
    SKEIN_SELF: "",
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const asked = [];
page.on("request", r => { if (new URL(r.url()).pathname === "/api/mailbox") asked.push(r.method()); });

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const visible = async sel => (await page.locator(sel).count()) > 0 && page.locator(sel).first().isVisible();
const bodies = () => page.locator("#mailbox .mbmsg .mbbody").allInnerTexts();
const open = async () => {
  await page.locator("#palbtn").click();
  await page.locator("#pal-input").fill("mailbox");
  await page.keyboard.press("Enter");
};

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

console.log("\nthe mailbox, read only");
await check("the palette opens the mailbox", async () => {
  await open();
  if (!(await until(() => visible('#mailbox [role=dialog][aria-label="Mailbox"]')))) throw new Error("no mailbox dialog");
});
await check("every message is listed newest first, across the store and a box's own inbox", async () => {
  if (!(await until(async () => (await bodies()).length === 3))) throw new Error(`the list is ${JSON.stringify(await bodies())}`);
  const got = await bodies();
  if (JSON.stringify(got) !== JSON.stringify(["yours now", "Yes, push it.", "the gates are slow today"])) throw new Error(`the order is ${JSON.stringify(got)}`);
  if ((await page.locator("#mbcount").innerText()) !== "3 messages") throw new Error(`the count reads ${await page.locator("#mbcount").innerText()}`);
});
await check("who each is from: skein's own marked as yours and a box's as its unchecked claim", async () => {
  const from = await page.locator("#mailbox .mbmsg .mbfrom").allInnerTexts();
  if (from[1] !== "you") throw new Error(`skein's delivery reads as from ${JSON.stringify(from[1])}`);
  if (from[0] !== "skein (a box; this name is not checked)") throw new Error(`a box claiming to be skein reads ${JSON.stringify(from[0])}`);
  if (from[2] !== "alpha-1 (a box; this name is not checked)") throw new Error(`a box's message reads ${JSON.stringify(from[2])}`);
});
await check("who each was for, its kind and branch, a recipient that is gone, and who has seen it", async () => {
  const to = await page.locator("#mailbox .mbmsg .mbto").allInnerTexts();
  if (JSON.stringify(to) !== JSON.stringify(["ghost-9", "alpha-2", "every box"])) throw new Error(`the recipients read ${JSON.stringify(to)}`);
  const kinds = (await page.locator("#mailbox .mbmsg .mbkind").allInnerTexts()).map(k => k.toLowerCase());
  if (JSON.stringify(kinds) !== JSON.stringify(["handoff", "answer", "note"])) throw new Error(`the kinds read ${JSON.stringify(kinds)}`);
  const msgs = page.locator("#mailbox .mbmsg");
  if ((await msgs.nth(0).locator(".mbbranch").innerText()) !== "fix/slow-gates") throw new Error("the hand-off's branch is not shown");
  if (!(await msgs.nth(0).locator(".mbgone").count())) throw new Error("a message to a box the store no longer has is not marked");
  if (await msgs.nth(1).locator(".mbgone").count()) throw new Error("a message to a live box is marked gone");
  if ((await msgs.nth(2).locator(".mbseen").innerText()) !== "seen by alpha-2") throw new Error("who has seen the broadcast is not shown");
});
await check("nothing on it sends: no field, no Send, and no request but reads", async () => {
  const fields = await page.locator("#mailbox textarea, #mailbox input, #mailbox select").count();
  if (fields) throw new Error(`the mailbox has ${fields} field(s)`);
  const buttons = await page.locator("#mailbox button").allInnerTexts();
  if (JSON.stringify(buttons) !== JSON.stringify(["×"])) throw new Error(`the mailbox's buttons are ${JSON.stringify(buttons)}`);
  if (asked.some(m => m !== "GET")) throw new Error(`the page sent ${JSON.stringify(asked)} to the mailbox`);
});
await check("a message a box posts while it is open appears without asking", async () => {
  // The stream's producer looks at the mailbox from its first turn, before it sends the loops
  // skein runs (src/bin/skein-server/events.rs); a box that writes before that first look is
  // taken in as already there. So the loops arriving is the producer having looked.
  if (!(await until(() => page.evaluate(() => Array.isArray(NX.reconcilers)), 20000))) throw new Error("the stream never sent the loops skein runs");
  post(path.join(store, "mailbox"), "m4", { from: "alpha-1", to: "alpha-2", kind: "note", body: "rebased", ts: "2026-12-10T12:00:00Z" });
  if (!(await until(async () => (await bodies())[0] === "rebased", 9000))) throw new Error(`the list is ${JSON.stringify(await bodies())}`);
});
await check("a failed read is said, and what was shown stays", async () => {
  await page.route("**/api/mailbox", r => r.fulfill({ status: 500, body: "the store is not readable" }));
  try {
    // A read happens when the mailbox moves, so a box posts and the read that follows fails.
    post(path.join(store, "mailbox"), "m5", { from: "alpha-1", to: "alpha-2", kind: "note", body: "again", ts: "2026-12-10T12:01:00Z" });
    if (!(await until(() => visible("#mailbox .mberr"), 9000))) throw new Error("a failed read is not said");
    const err = await page.locator("#mailbox .mberr").innerText();
    if (!err.includes("the store is not readable")) throw new Error(`the failure reads ${JSON.stringify(err)}`);
    if ((await bodies()).length !== 4) throw new Error(`the list became ${JSON.stringify(await bodies())}`);
  } finally {
    await page.unroute("**/api/mailbox");
  }
});
await check("Escape closes it and a message posted after is not read", async () => {
  await page.keyboard.press("Escape");
  if (!(await until(async () => !(await visible("#mailbox [role=dialog]"))))) throw new Error("the mailbox is still open");
  const before = asked.length;
  post(path.join(store, "mailbox"), "m6", { from: "alpha-2", to: "alpha-1", kind: "note", body: "closed", ts: "2026-12-10T12:02:00Z" });
  await page.waitForTimeout(6000);
  if (asked.length !== before) throw new Error(`${asked.length - before} read(s) after it was closed`);
});
await check("a click outside it closes it too", async () => {
  await open();
  if (!(await until(() => visible("#mailbox [role=dialog]")))) throw new Error("it did not open again");
  await page.mouse.click(5, 5);
  if (!(await until(async () => !(await visible("#mailbox [role=dialog]"))))) throw new Error("a click outside left it open");
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-mailbox-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

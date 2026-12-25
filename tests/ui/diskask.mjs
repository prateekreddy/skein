// A box's ask for a bigger disk allowance, decided in the Inbox at /next, against the real server
// reading a real outbox (SKEIN-1425, moved to /next by SKEIN-1634).
//
// The box filed one `disk` envelope in its own outbox: a size and a reason. The
// Inbox lists it as "asks for 20 GB disk (now 10 GB, …)" from the box, the reason as plain text
// beside it, with Approve and Deny as its answers. Approve raises the box's allowance at once — the
// same setting the box-settings field writes — the box's inbox gets the approved line, and the
// decision is listed under "Answered today" (`GET /api/fleet/disk-asks`).
//
// Every check here had its counterpart on /next, so none is left on the current cockpit's Decisions
// strip: the card, its reason, its two buttons and the strip going once it is answered are the
// Inbox's row, its detail, its two answers and the calm page.
//
//   node tests/ui/diskask.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
const API_TOKEN = "skein-test-" + "t".repeat(53);
const BOX = "web-main";
const ID = "d-0000aaaa";

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "ui-diskask");
  const home = path.join(root, "home");
  const fleet = path.join(root, "fleet");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "example" }));
  fs.writeFileSync(path.join(home, "repos.json"), "[]");
  // The box's ask, where `diskask` reads it: a `disk` envelope in its own outbox.
  const outbox = path.join(fleet, ".skein", "outbox", BOX);
  fs.mkdirSync(outbox, { recursive: true });
  fs.writeFileSync(path.join(outbox, `${ID}.json`), JSON.stringify({
    schema: 1, id: ID, kind: "disk", at: "2026-10-31T10:00:00Z",
    // What the box says about itself, which is nobody's answer.
    state: "approved",
    body: { size: "20g", why: "the search index is <b>14G</b> and grows" },
  }));
  fs.mkdirSync(path.join(fleet, BOX, "tree"), { recursive: true });
  return { root, home, fleet };
}

const fx = makeFixture();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: fx.fleet,
    // The disk every reading answers with, instead of `df` on the fixture's directories — which
    // are on the real disk, so on a machine past 85% the server's own disk watch mailed a real
    // fleet-disk warning into this box's inbox beside the line checked below (SKEIN-1632). Room to
    // spare, in MiB (`util::test_disk`), and honoured only by a skein that is under test, which a
    // suite run by hand rather than by `cargo test` has to say.
    SKEIN_TEST: "1",
    SKEIN_TEST_DISK: "1000000 500000 480000",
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
const inbox = () => {
  const dir = path.join(fx.home, "boxes", BOX, "inbox");
  if (!fs.existsSync(dir)) return [];
  return fs.readdirSync(dir).sort().map(f => JSON.parse(fs.readFileSync(path.join(dir, f), "utf8")))
    .map(m => `${m.kind}: ${m.body}`);
};
const allowance = () => page.evaluate(async box => {
  const r = await fetch(`/api/boxes/${box}/settings`);
  return r.ok ? (await r.json()).settings.find(s => s.key === "disk").placeholder : `HTTP ${r.status}`;
}, BOX);

try {
  await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  // This fixture has no boxes, so first run opens its walk over the Inbox once the boxes are read
  // (`frAfterBoxes`); wait for that, then open the Inbox as a person would.
  await page.waitForFunction(() => FR.opened, null, { timeout: 15000 });
  await page.locator("#nav-inbox").click();
  const row = page.locator("#inboxlist .qrow", { has: page.locator(".tag", { hasText: "Disk" }) });
  const detail = page.locator("#inboxdetail");
  // **What would make this fail:** the ask not read from the box's outbox, a box's own `state`
  // believed, or the row not one of the Inbox's items.
  check("the Inbox lists the box's disk ask, its own `approved` notwithstanding",
    await until(async () => (await row.count()) === 1), true);
  check("before anything is pressed the box has the fleet's 10 GB", await allowance(), "10 GB");

  // **What would make this fail:** the headline not `diskask::headline`'s, the box not named, or
  // the reason drawn without `esc` — `<b>` then becomes bold.
  await row.click();
  await until(async () => (await detail.locator(".opt").count()) === 2);
  check("the item reads as the owner approves it, the box's reason as plain text", {
    from: (await row.locator(".from").innerText()).trim(),
    shape: /^asks for 20 GB disk \(now 10 GB(, using [0-9.]+ GB)?\)$/.test((await row.locator(".qtext").innerText()).trim()),
    why: (await detail.locator(".idwhy", { hasText: "Its reason" }).locator("span").nth(1).innerText()).trim(),
    bold: await detail.locator(".idwhy b").count(),
  }, { from: BOX, shape: true, why: "the search index is <b>14G</b> and grows", bold: 0 });
  // Read in one step: a locator finds them and reads them in two, and one the page drew again in between
  // reads without its layout, as "1Deny".
  check("its answers are Approve and Deny",
    await detail.evaluate(d => [...d.querySelectorAll(".opt .ot")].map(o => o.innerText.replace(/\s+/g, " ").trim())), ["1 Approve", "2 Deny"]);

  // **What would make this fail:** the press not reaching the reply path (`/api/queue/:ref`), the
  // server not going through `set_box_disk_limit`, or the Inbox not redrawn once it has
  // (`queue::forget_decisions` not called, so the cached row would linger for its window).
  await detail.locator(".opt", { hasText: "Approve" }).click();
  check("once approved the Inbox has nothing waiting",
    await until(async () => (await page.locator(".icalm").count()) === 1, 5000), true);
  check("the box's allowance is 20 GB at once", await allowance(), "20 GB");
  await until(async () => inbox().length === 1);
  check("the box's inbox got the approved line once", inbox(), [`answer: disk request ${ID} "a disk allowance of 20g", approved`]);

  // SKEIN-1634. **What would make this fail:** the page not reading `/api/fleet/disk-asks`, the
  // route listing only waiting asks, or `inboxDecided` leaving disk asks out.
  const today = page.locator("#inboxtoday .irow", { hasText: "disk allowance" });
  check("the approved ask is listed under Answered today, with its size",
    await until(async () => (await today.count()) === 1) && {
      box: await today.locator(".ib-box").textContent(), what: await today.locator(".ib-what").textContent(),
    }, { box: BOX, what: "Approved a disk allowance of 20 GB" });

  sayBlips();
  check("the page raised no errors", errors, []);
} catch (e) {
  check("the suite could run at all", String((e && e.message) || e), "it ran");
}

await browser.close();
const failed = report();
if (failed.length) console.log(`\nserver log:\n${log()}`);
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 });
process.exit(failed.length || leftRunning.length ? 1 : 0);

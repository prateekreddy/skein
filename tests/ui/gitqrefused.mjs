// A write request answered twice, from the Inbox at /next, where a person actually presses it
// (SKEIN-1034, moved to /next by SKEIN-1732).
//
// `gitgate::decide` answers a request once: a second answer is refused with a sentence that says
// what the first answer was and when (`mailbox::answered_first`, SKEIN-1564) — "web-main's write
// request was already answered, at 2026-09-23T09:05:00Z: granted. Yours came second, so it changed
// nothing."
// The refusal is the server's half and `gitgate::tests::a_request_is_answered_once_and_a_second_
// answer_changes_nothing` holds it. This is the page's half, and it lives in the wiring between a
// POST, its body, what the page then says and a redraw — `ibSend` in src/web/next/inbox.js, whose
// own note is that a refusal is said in the server's words "because it is the only way the person
// learns the card was stale". `next-inbox.mjs` drives the Inbox's write requests against faked
// answers; here the real server answers, so the refusal is the server's own.
//
// The state is the one that produces a second answer in life: a row drawn as pending, then
// answered somewhere else (another tab, another person) before this one is pressed.
//
//   node tests/ui/gitqrefused.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
const API_TOKEN = "t".repeat(64);
const BOX = "web-main";
const ID = "r1";

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "ui-gitqrefused");
  const home = path.join(root, "home");
  const fleet = path.join(root, "fleet");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "example" }));
  // The box's own repository, with an identity: a box of a repository with no identity is given no
  // GitHub access at all (SKEIN-1643), and its Grant would be drawn disabled for that reason.
  fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([
    { id: "web", source: "https://github.com/acme/web.git", store: "/nonexistent", agent: "claude", identity: "me" },
  ]));
  fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
  // A stored token for the repository asked for, as `gitgate::store_repo_token` writes one, so the
  // row is grantable: with no token and no App the host draws Grant disabled (`token_blocker`).
  fs.writeFileSync(path.join(home, "identities.json"), JSON.stringify({
    identities: [{ id: "me", name: "Personal", credentials: [
      { id: "acme-thing", label: "acme/thing", kind: "fine_grained", repos: ["acme/thing"] },
    ] }],
  }));
  fs.mkdirSync(path.join(home, "private", "github-pats"), { recursive: true });
  fs.writeFileSync(path.join(home, "private", "github-pats", "acme-thing"), "skein-test-pat", { mode: 0o600 });
  // The box's ask, in its old drop-box (`gitgate::requests_dir`), which skein carries into its outbox.
  const asked = path.join(fleet, ".skein", "gitgate", "requests", BOX);
  fs.mkdirSync(asked, { recursive: true });
  fs.writeFileSync(path.join(asked, `${ID}.json`), JSON.stringify({
    id: ID, box: BOX, repo: "acme/thing", reason: "fix the shared type",
    asked: "2026-09-23T09:00:00Z", state: "pending",
  }));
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
    // /next reads the fleet's health and first run's GitHub step, which ask GitHub; nothing listens
    // here, so they are refused rather than reaching github.com, which a test process may not.
    SKEIN_GITHUB_API: "http://127.0.0.1:9",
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
const row = () => page.locator("#inboxlist .qrow", { hasText: "acme/thing" });
const detail = page.locator("#inboxdetail");
const grant = () => detail.locator(".opt", { hasText: "For a day" });

try {
  await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  // This fixture has no boxes, so first run opens its walk over the Inbox once the boxes are read
  // (`frAfterBoxes`); wait for that, then open the Inbox as a person would.
  await page.waitForFunction(() => FR.opened, null, { timeout: 15000 });
  await page.locator("#nav-inbox").click();
  await until(async () => (await row().count()) === 1);
  await row().click();
  check("the request is an Inbox item, with a grant to press",
    await until(async () => (await grant().count()) === 1), true);

  // Answered elsewhere while this row was on screen — the host's own record of it, exactly as
  // `gitgate::write_decision` would have written it (`decision_path`: <home>/gitgate/<box>/<id>.json).
  const decided = path.join(fx.home, "gitgate", BOX);
  fs.mkdirSync(decided, { recursive: true });
  fs.writeFileSync(path.join(decided, `${ID}.json`), JSON.stringify({
    id: ID, box: BOX, repo: "acme/thing", reason: "fix the shared type",
    asked: "2026-09-23T09:00:00Z", state: "granted", decided: "2026-09-23T09:05:00Z",
  }));

  await grant().click();

  // **What would make this fail:** `ibSend` putting its own "Not recorded (HTTP 409)" where the
  // body's sentence goes, or saying it only on an item the redraw that follows has taken away — the
  // server's sentence would never reach the person. It is looked for on the item and in a notice,
  // since either is the page saying it.
  const said = "web-main's write request was already answered, at 2026-09-23T09:05:00Z: granted. " +
    "Yours came second, so it changed nothing.";
  let shown = "";
  await until(async () => {
    shown = (await page.locator("#inboxdetail .idsaid, #notices .ntext").allTextContents().catch(() => []))
      .map(t => t.trim()).find(t => t === said) || "";
    return shown === said;
  });
  check("a refused answer shows the server's reason, not a generic failure", shown, said);

  // **What would make this fail:** no `loadQueue()` and `loadInboxLists()` after the answer, or a
  // refusal that leaves the server's cached decision lists in place (SKEIN-1769): the re-read would
  // get the request as pending, and the item would go on offering grants that can only ever be
  // refused again until the next event or the Inbox's 20-second re-read. 3 s is well inside both,
  // and the cache's own 5-second window.
  await until(async () => (await grant().count()) === 0, 3000);
  check("and the request is redrawn in its real state, with nothing left to press",
    { grants: await grant().count(), rows: await row().count() }, { grants: 0, rows: 0 });

  sayBlips();
  check("the Inbox raised no page errors", errors, []);
} catch (e) {
  check("the suite could run at all", String((e && e.message) || e), "it ran");
}

await browser.close();
const failed = report();
if (failed.length) console.log(`\nserver log:\n${log()}`);
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 });
process.exit(failed.length || leftRunning.length ? 1 : 0);

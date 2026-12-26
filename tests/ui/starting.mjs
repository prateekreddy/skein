// The page while skein is still starting, in a real browser against a real server whose repair of the
// fleet is held (SKEIN-2120).
//
// A page loaded then is covered by which step it is on and becomes the ordinary one by itself, still
// signed in by the `?t=` it was opened with; a page already open says so across its top at once and
// goes on; and a step that has taken too long is shown with the command to run.
//
// The command and the log's place are the owner's: every page above is told them, by the link's token
// before it is traded and by the browser's own two values after, and a request without either is not.
//
// What fails it: the command sent to whoever asks, or the link's token not sent (noauth.js);
// the port served only after the repairs (nothing loads); the cover or the line not
// asking what the server says; the reload dropped (the cover stays); the token spent on a server that
// cannot take it (the page comes back signed out).
//
//   node tests/ui/starting.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "t".repeat(64);
const root = freshFixture(fixtureRoot(), "ui-starting");
const home = path.join(root, "home");
const shims = path.join(root, "bin");
for (const dir of [path.join(home, "private"), shims, path.join(root, "fleet", ".skein")]) fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "VERSION"), "1\n");
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "example" }));
fs.writeFileSync(path.join(home, "repos.json"), "[]");
// Every command the server runs in its fleet starts with `env`, found on its PATH.
const hold = path.join(root, "hold");
fs.writeFileSync(path.join(shims, "env"), `#!/bin/sh\nwhile [ -e '${hold}' ]; do sleep 0.1; done\nexit 1\n`, { mode: 0o755 });
const release = () => fs.rmSync(hold, { force: true });

const { value, check, report } = ledger();
const browser = await chromium.launch();
let log = () => "";
const visible = (page, sel) => page.locator(sel).first().isVisible().catch(() => false);
const text = (page, sel) => page.locator(sel).first().textContent({ timeout: 3000 }).catch(() => "");
const until = async (page, f, ms = 10000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const start = async (port, ready) => {
  const door = await openDoor(port);
  const started = await startServer({
    door, token: API_TOKEN, ready,
    env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: path.join(root, "fleet"), PATH: `${shims}:${process.env.PATH}` },
  });
  log = started.log;
  return { port: door.port, srv: started.srv };
};
const signedIn = page => page.evaluate(() => fetch("/api/boxes").then(r => r.ok)).catch(() => false);

async function suite() {
  fs.writeFileSync(hold, "");
  const began = Date.now();
  let { port, srv } = await start(0, "/");
  const page = await browser.newPage({ viewport: { width: 1200, height: 800 } });
  await page.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  value("a page loaded while skein starts says so", await until(page, () => visible(page, "#starting-step"), 5000), true);
  console.log(`  the cover was up ${Date.now() - began} ms after the server was started`);
  value("under that title", await text(page, "#fence-title"), "skein is starting");
  value("and says the step", await until(page, async () => (await text(page, "#starting-step")).includes("getting the fleet ready to run boxes"), 5000), true);
  value("with no command to run yet", await visible(page, "#starting-command"), false);
  if (process.env.SKEIN_UI_SHOT) await page.screenshot({ path: `${process.env.SKEIN_UI_SHOT}/cover.png` });
  const told = () => page.evaluate(() => fetch("/api/fleet/owner").then(r => r.json()).then(said => said.command || ""));
  value("a page opened by its link is told what starts skein again", (await told()).includes("start-door.sh"), true);
  const stranger = async headers => JSON.stringify(Object.keys(await (await fetch(`http://127.0.0.1:${port}/api/fleet/owner`, { headers })).json()).sort());
  value("a request without the token is told the step alone", await stranger({}), '["error","starting"]');
  value("and so is one with another token", await stranger({ authorization: "Bearer nope" }), '["error","starting"]');
  release();
  value("it becomes the ordinary page by itself", await until(page, async () => !(await visible(page, "#fence-banner")) && await signedIn(page), 30000), true);

  // The same page, open while the server is started again.
  value("the open page shows no line", await visible(page, "#lost"), false);
  fs.writeFileSync(hold, "");
  const gone = new Promise(resolve => srv.once("exit", resolve));
  srv.kill();
  await gone;
  ({ srv } = await start(port, "/"));
  value("an open page says it across the top", await until(page, async () => await visible(page, "#lost")
    && (await text(page, "#lost")).includes("skein is starting. It is getting the fleet ready to run boxes."), 12000), true);
  value("and is not covered", await visible(page, "#fence-banner"), false);
  value("a browser already let in is told what starts skein again", (await told()).includes("start-door.sh"), true);
  if (process.env.SKEIN_UI_SHOT) await page.screenshot({ path: `${process.env.SKEIN_UI_SHOT}/line.png` });
  release();
  value("and goes on by itself", await until(page, async () => !(await visible(page, "#lost")) && await signedIn(page), 30000), true);
  await page.close();

  // A step that has taken too long, in the server's words (`starting.rs` has the test of those).
  const slow = await browser.newPage();
  await slow.route("**/api/fleet/owner", route => route.fulfill({
    status: 503, json: { error: "skein is starting. It is stuck.", starting: true, slow: true, command: "run-this-one" },
  }));
  await slow.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  value("a step that took too long is shown with what to run",
    await until(slow, async () => await text(slow, "#starting-command") === "run-this-one"), true);
  if (process.env.SKEIN_UI_SHOT) await slow.screenshot({ path: `${process.env.SKEIN_UI_SHOT}/slow.png` });
  await slow.close();
}

// Bounded, so a page that never reaches a state fails by name instead of hanging the run.
const after = (ms, then) => new Promise((resolve, reject) => setTimeout(() => then(resolve, reject), ms).unref());
try {
  await Promise.race([suite(), after(110000, (_, reject) => reject(new Error("the suite did not finish in 110 s")))]);
} catch (e) {
  await check("the suite could run at all", () => { throw e; });
}
release();

await Promise.race([browser.close(), after(5000, resolve => resolve())]);
const failed = report();
if (failed.length) console.log(`\nserver log:\n${log()}`);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 });
process.exit(failed.length || leftRunning.length ? 1 : 0);

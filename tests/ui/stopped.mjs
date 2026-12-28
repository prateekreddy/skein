// The page while skein is stopped, in a real browser against a real doorway whose build does not
// start (SKEIN-2135).
//
// The doorway first runs this tree's own server, a browser is let in by its link, and then the build
// is replaced by one that exits and the doorway told to start it. The owner is told what starts skein
// again in the page that was open, in a new tab of that browser, and in a browser that has only the
// link; a browser with none of these is told that it is stopped and where its owner looks. Each goes
// on by itself once the build is mended. Then that build, which has answered, keeps crashing
// (SKEIN-2141): the open page and a new tab say so, and the tab's Roll back starts the build before it
// (SKEIN-2181), on which both go on by themselves.
//
// What fails it: the command in the page itself or told to whoever asks; the browser's key or the
// link's token not sent by the page (src/server-doorway.py); the open page's line saying only that
// skein does not answer (`whyLost`); or a stopped page that stays once skein is back.
//
//   node tests/ui/stopped.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fixtureRoot, freshFixture, openDoor, serverBinary } from "./lift.mjs";
import { ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "t".repeat(64);
const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const root = freshFixture(fixtureRoot(), "ui-stopped");
const home = path.join(root, "home"), fleet = path.join(root, "fleet"), dot = path.join(fleet, ".skein");
const build = path.join(dot, "releases", "one");
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.mkdirSync(build, { recursive: true });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "example" }));
fs.writeFileSync(path.join(home, "repos.json"), "[]");
const doorway = path.join(dot, "server-doorway.py"), stamp = path.join(dot, "server.door");
fs.writeFileSync(doorway, fs.readFileSync(path.join(REPO, "src", "server-doorway.py")));
fs.symlinkSync("releases/one", path.join(dot, "current"));
fs.symlinkSync("current/skein-server", path.join(dot, "skein-server"));
const put = (name, bytes) => {
  fs.writeFileSync(path.join(build, `${name}.new`), bytes, { mode: 0o755 });
  fs.renameSync(path.join(build, `${name}.new`), path.join(build, name));
};
const works = serverBinary();
put("skein-server", fs.readFileSync(works));
put("skein", fs.readFileSync(path.join(path.dirname(works), "skein")));

const { check, value, report } = ledger();
const browser = await chromium.launch();
let log = () => "";
const until = async (page, f, ms = 20000) => {
  for (let t = 0; t < ms; t += 200) { if (await f().catch(() => false)) return true; await page.waitForTimeout(200); }
  return false;
};
const body = page => page.evaluate(() => document.body.innerText);

async function suite() {
  const door = await openDoor();
  const base = `http://127.0.0.1:${door.port}`;
  ({ log } = await startServer({
    door, token: API_TOKEN,
    env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet, SKEIN_SERVER_PORT: String(door.port), SKEIN_DOORWAY_TRY_AGAIN_SECONDS: "4" },
    program: ["python3", doorway, String(door.port), path.join(dot, "skein-server"), stamp],
  }));
  const reload = () => process.kill(Number(fs.readFileSync(stamp, "utf8").split(" ")[0]), "SIGUSR1");
  const owner = await browser.newContext(), linked = await browser.newContext(), other = await browser.newContext();
  const open = await owner.newPage();
  await open.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  const isIn = page => page.evaluate(() => fetch("/api/repos").then(r => r.status === 200 && typeof go === "function"));
  value("a browser is let in by its link", await until(open, () => isIn(open)), true);

  fs.rmSync(path.join(build, "answered"), { force: true });
  put("skein-server", "#!/bin/sh\nexit 3\n");
  reload();
  value("the page that was open says so, with what starts skein again",
    await until(open, async () => /not running.*run this on your host: .*start-door\.sh/.test(await open.locator("#lost").innerText()), 45000), true);

  const tab = await owner.newPage(), link = await linked.newPage(), stranger = await other.newPage();
  await tab.goto(base);
  await link.goto(`${base}/?t=${API_TOKEN}`);
  await stranger.goto(base);
  for (const [who, page] of [["a new tab of that browser", tab], ["a browser with only the link", link]]) {
    value(`${who} is told the build, why, and the command`, await until(page, async () => {
      const said = await body(page);
      return said.includes("one: it exited with status 3") && said.includes("start-door.sh") && said.includes(path.join(home, "server.log"));
    }), true);
  }
  if (process.env.SKEIN_UI_SHOT) await tab.screenshot({ path: `${process.env.SKEIN_UI_SHOT}/stopped-owner.png` });
  // After its own first question has been answered, and no sooner.
  await stranger.evaluate(() => look());
  if (process.env.SKEIN_UI_SHOT) await stranger.screenshot({ path: `${process.env.SKEIN_UI_SHOT}/stopped-other.png` });
  value("anybody else is told it is stopped and where its owner looks", (await body(stranger)).replace(/\s+/g, " ").trim(),
    "skein is not running skein is stopped. If it is yours, the end of ~/.skein/server.log, on the computer it runs on, says how to start it.");

  put("skein-server", fs.readFileSync(works));
  reload();
  for (const [who, page] of [["the open page", open], ["the new tab", tab], ["the link", link]]) {
    value(`${who} goes on by itself once skein runs`, await until(page, () => isIn(page), 45000), true);
  }

  put("skein-server", "#!/bin/sh\nexit 3\n");
  const doorPid = fs.readFileSync(stamp, "utf8").split(" ")[0];
  process.kill(Number(fs.readFileSync(`/proc/${doorPid}/task/${doorPid}/children`, "utf8").trim()), "SIGKILL");
  value("a server that keeps crashing is said in the page that was open",
    await until(open, async () => /keeps stopping.*run this on your host: .*start-door\.sh/.test(await open.locator("#lost").innerText()), 45000), true);
  await tab.goto(base);
  value("and in a new tab, with why", await until(tab, async () => {
    const said = await body(tab);
    return said.includes("keeps stopping") && said.includes("one: it exited with status 3.") && said.includes("start-door.sh");
  }), true);
  value("which says there is no earlier build", (await body(tab)).includes("There is no earlier build to go back to."), true);

  // An earlier build that works is kept beside it (SKEIN-2181): the page offers it, and the press
  // is all it takes. The doorway reads what is kept as each page goes up, so at the next one.
  const before = path.join(dot, "releases", "before");
  fs.mkdirSync(before);
  for (const name of ["skein-server", "skein"]) fs.writeFileSync(path.join(before, name), fs.readFileSync(name === "skein" ? path.join(build, name) : works), { mode: 0o755 });
  fs.writeFileSync(path.join(before, "build"), "before0\n");
  fs.utimesSync(path.join(before, "skein-server"), 1700000000, 1700000000);
  fs.symlinkSync("releases/before", path.join(dot, "previous"));
  const press = tab.getByRole("button", { name: "Roll back", exact: true });
  value("the build before it is offered, by name", await until(tab, async () => await press.isVisible() && (await body(tab)).includes("The build before this one is kept: before0."), 30000), true);
  if (process.env.SKEIN_UI_SHOT) for (const width of [1440, 390]) {
    await tab.setViewportSize({ width, height: 900 });
    await tab.screenshot({ path: `${process.env.SKEIN_UI_SHOT}/stopped-roll-${width}.png` });
  }
  value("and the page that was open says to load it again", await until(open, async () => /build before it is kept: reload this page/.test(await open.locator("#lost").innerText())), true);
  await press.click();
  for (const [who, page] of [["the tab it was pressed in", tab], ["the open page", open]]) {
    value(`${who} goes on by itself on the build before`, await until(page, () => isIn(page), 60000) || await body(page), true);
  }
  value("which is the one skein runs now", fs.readlinkSync(path.join(dot, "current")), "releases/before");
}

const after = (ms, then) => new Promise((resolve, reject) => setTimeout(() => then(resolve, reject), ms).unref());
try {
  await Promise.race([suite(), after(170000, (_, reject) => reject(new Error("the suite did not finish in 170 s")))]);
} catch (e) {
  await check("the suite could run at all", () => { throw e; });
}
await Promise.race([browser.close(), after(5000, resolve => resolve())]);
const failed = report();
if (failed.length) console.log(`\nserver log:\n${log().split("\n").slice(-12).join("\n")}`);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 });
process.exit(failed.length || leftRunning.length ? 1 : 0);

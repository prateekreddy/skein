// Settings → System packages (SKEIN-2183), in a real browser against a real `skein-server`: the
// approved packages with who asked, when, and whether each is installed; Remove asked in the row,
// kept, then done, with the name gone from the list on disk that a rebuilt sandbox installs from.
// Nothing is faked: the list, the requests and what the last start said are files written here.
//
// # What makes each check fail
//
// - `pkgRowHtml` not saying `not_installed`, or `substrate::approved` listing jq: "each package says
//   who asked, when, and whether it is installed".
// - Remove's click calling `pkgRemove` at once: "Remove asks first, and Keep it changes nothing".
// - `forget_approved` not writing the list, or `pkgRemove` not drawing the answer: "Remove takes it
//   out of the list a rebuilt sandbox installs from".
// - `approved` reading an unreadable list as an empty one: "a list that cannot be read says so".
//
//   node tests/ui/next-packages.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "c".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-next-packages-ui");
const home = path.join(root, "home"), fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ github_app_id: "123" }));
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), "[]");
const LIST = path.join(home, "substrate.json");
fs.writeFileSync(LIST, JSON.stringify({
  apt: ["figlet", "jq", "libnss3"], npm: ["@acme/lint"],
  asked: [
    { kind: "apt", name: "figlet", boxes: ["web-main", "web-two"], at: "2026-12-20T12:00:00Z" },
    { kind: "npm", name: "@acme/lint", boxes: ["web-main"], at: "2026-12-21T12:00:00Z" },
  ],
}));
fs.writeFileSync(path.join(home, "substrate-failed.json"),
  JSON.stringify([{ kind: "apt", name: "libnss3", why: "E: Unable to locate package libnss3" }]));
const stored = () => JSON.parse(fs.readFileSync(LIST, "utf8"));

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({ door, token: API_TOKEN, env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet } });
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const until = async (f, ms = 6000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(80); }
  return !!(await f());
};
const row = key => page.locator(`#syspackages [data-pkg="${key}"]`);
const want = (got, w, what) => { if (!got.includes(w)) throw new Error(`${what} has no ${JSON.stringify(w)}: ${JSON.stringify(got)}`); };
const open = async () => {
  await page.locator('.setnav [data-setting="cost"]').click();
  await page.locator('.setnav [data-setting="packages"]').click();
};
const shot = async name => {
  if (process.env.SKEIN_NEXT_SHOT) await page.screenshot({ path: `${process.env.SKEIN_NEXT_SHOT}-${name}.png`, fullPage: true });
};
await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await page.locator("#nav-settings").click();

console.log("\nSettings → System packages");
await check("each package says who asked, when, and whether it is installed", async () => {
  await open();
  if (!(await until(async () => (await row("apt:figlet").count()) === 1))) throw new Error(`the page never drew: ${await page.locator("#syspackages").innerText()}`);
  const figlet = await row("apt:figlet").innerText();
  want(figlet, "Asked for by web-main, web-two, approved ", "figlet's row");
  if (figlet.includes("not installed")) throw new Error(`figlet reads as not installed: ${figlet}`);
  const nss = await row("apt:libnss3").innerText();
  want(nss, "not installed", "libnss3's row");
  want(nss, "E: Unable to locate package libnss3", "libnss3's row");
  want(nss, "The box that asked for it is gone.", "libnss3's row");
  if (await row("apt:jq").count()) throw new Error("jq, which skein needs itself, is listed");
  want(await page.locator("#syspackages .idbanner").innerText(), "stays installed for every box until the fleet’s sandbox is made again", "the page");
  await shot("1440");
});
await check("Remove asks first, and Keep it changes nothing", async () => {
  await row("npm:@acme/lint").getByRole("button", { name: "Remove @acme/lint" }).click();
  want(await row("npm:@acme/lint").innerText(), "Take back your approval of @acme/lint?", "the question");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(200);
  const wide = await page.evaluate(() => document.getElementById("syspackages").scrollWidth - document.getElementById("syspackages").clientWidth);
  await shot("390");
  await page.setViewportSize({ width: 1440, height: 1000 });
  if (wide > 0) throw new Error(`the page is ${wide} px wider than a phone`);
  await page.locator("#syspackages [data-pkgkeep]").click();
  if (await page.locator("#syspackages .idform").count()) throw new Error("the question is still there");
  want(stored().npm.join(), "@acme/lint", "the list on disk");
});
await check("Remove takes it out of the list a rebuilt sandbox installs from", async () => {
  await page.locator('[data-pkgask="npm:@acme/lint"]').click();
  await page.locator('[data-pkggo="npm:@acme/lint"]').click();
  if (!(await until(async () => (await row("npm:@acme/lint").count()) === 0))) throw new Error(`it is still listed: ${await page.locator("#syspackages").innerText()}`);
  want(await page.locator("#pkgsaid").innerText(), "@acme/lint is removed.", "the page");
  const now = stored();
  if (now.npm.length || now.apt.join() !== "figlet,jq,libnss3") throw new Error(`on disk: ${JSON.stringify(now)}`);
});
await check("a list that cannot be read says so", async () => {
  const good = fs.readFileSync(LIST);
  fs.writeFileSync(LIST, "{");
  await open();
  const says = () => page.locator("#syspackages").innerText();
  if (!(await until(async () => (await says()).includes("skein could not read the packages you approved")))) throw new Error(await says());
  fs.writeFileSync(LIST, good);
  await page.locator("#syspackages [data-readagain]").click();
  if (!(await until(async () => (await row("apt:figlet").count()) === 1))) throw new Error(`Try again did not read it: ${await says()}`);
});
await check("the page raised no errors", () => {
  page.seen.sayBlips();
  const errors = page.seen.errors.filter(e => !/500 \(Internal Server Error\)/.test(e)); // the unreadable list's own answer
  if (errors.length) throw new Error(errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) console.log(`fixture kept for inspection: ${root}`);
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

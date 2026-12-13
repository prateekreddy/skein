// Setting up the GitHub App from Settings → GitHub identities at /next (SKEIN-1683), in a real
// browser against a real `skein-server` and a fake GitHub.
//
// Nothing of skein is faked: `identities.json` holds one identity with nothing in it and no App is
// set up, so the page draws what `GET /api/fleet/git-grants` really serves; the form posts to the
// real `POST /api/fleet/github-app`, which asks GitHub; and whether the App is installed is read
// from the real `GET /api/github/repos?identity=`, which asks GitHub where it is installed. GitHub
// is the stub below (`SKEIN_GITHUB_API`): it is App 123, `skein-test-app`, and it checks every JWT
// against the public half of a key made for this run, as GitHub checks it. It says the App is
// installed nowhere until the check that installs it says otherwise.
//
// Two keys are made here with node's crypto, `right` (the App's) and `wrong`. Neither is used
// anywhere else, and neither is a credential for anything.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - `idnApp` offering no setup when no App is set up (the old words, nothing to type into): "an
//   identity with no App set up offers the setup, and sends nothing until it is pressed".
// - `gitgate::set_up_app` keeping the key before GitHub is asked: "a key that is not the App's is
//   refused in GitHub's terms, and nothing is kept".
// - `drawIds` keeping the key by writing it into the field's `value` attribute, the page's HTML:
//   "the key chosen as a file is set up under the open identity, and is nowhere on the page".
// - `drawIds` replacing the key's file field with a copy on a redraw, so a file chosen in the one
//   the picker opened from reached nothing (the likely cause of this check failing now and then: a
//   redraw landing mid-choice): "the key chosen as a file is set up under the open
//   identity, and is nowhere on the page".
// - `idsWatchInstall` asking once and stopping: "the App's line gives its install link and says
//   when it is installed, without a reload".
//
//   node tests/ui/next-appsetup.mjs
import { chromium } from "playwright";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { stub } from "./harness/github.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "c".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-next-appsetup-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "identities.json"), JSON.stringify({ identities: [{ id: "personal", name: "personal" }] }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
fs.writeFileSync(path.join(home, "repos.json"), "[]");

const pem = () => crypto.generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs1", format: "pem" });
const RIGHT = pem();
const WRONG = pem();
const RIGHT_PUBLIC = crypto.createPublicKey(RIGHT);
const keyFile = path.join(root, "skein-test-app.private-key.pem");
fs.writeFileSync(keyFile, RIGHT);
// A line from inside each key: what must appear nowhere it is said back.
const inside = k => k.split("\n")[3];

// GitHub. `asked` is every path, in order.
const asked = [];
let installed = false;
const signedByTheApp = req => {
  const jwt = String(req.headers.authorization || "").replace(/^Bearer /, "");
  const [h, p, s] = jwt.split(".");
  if (!s) return false;
  try { return crypto.verify("RSA-SHA256", Buffer.from(`${h}.${p}`), RIGHT_PUBLIC, Buffer.from(s, "base64url")); } catch { return false; }
};
const github = await stub(({ url, req, send }) => {
  asked.push(url);
  if (url === "/app") {
    return signedByTheApp(req)
      ? send(200, { id: 123, slug: "skein-test-app", name: "skein test app", owner: { login: "acme" } })
      : send(401, { message: "A JSON web token could not be decoded" });
  }
  if (url === "/app/installations") return signedByTheApp(req) ? send(200, installed ? [{ id: 7, account: { login: "acme" } }] : []) : send(401, { message: "Bad credentials" });
  if (url === "/app/installations/7/access_tokens") return signedByTheApp(req) ? send(201, { token: "skein-test-installation-token" }) : send(401, { message: "Bad credentials" });
  if (url === "/installation/repositories") return send(200, { repositories: [{ full_name: "acme/alpha", visibility: "private", pushed_at: "", clone_url: "" }] });
  return false;
});

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_REGISTRY: path.join(root, "sandboxes.json"),
    SKEIN_LS_CMD: "echo []",
    SKEIN_SELF: "",
    SKEIN_GITHUB_API: github.url,
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });

// Every setup the page sends, as it went out and as the real server answered.
const setups = [];
await page.route("**/api/fleet/github-app", async route => {
  const req = route.request();
  const real = await route.fetch();
  const text = await real.text();
  setups.push({ method: req.method(), body: JSON.parse(req.postData() || "null"), status: real.status(), text });
  route.fulfill({ response: real, body: text });
});
let listings = 0;
page.on("request", r => { if (r.url().includes("/api/github/repos?identity=personal")) listings++; });
// The page itself must never ask GitHub: the install link is the owner's to open.
const toGithub = [];
page.on("request", r => { if (/^https?:\/\/([^/]*\.)?github\.com\b/.test(r.url())) toGithub.push(r.url()); });

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const text = sel => page.locator(sel).innerText();
const visible = async sel => (await page.locator(sel).count()) > 0 && page.locator(sel).first().isVisible();
const said = () => text('#identities [data-said=":app"]');
const keyOnPage = async () => { const html = await page.content(); return [RIGHT, WRONG].some(k => html.includes(inside(k))); };

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await page.locator("#nav-settings").click();
await page.locator('.setnav [data-setting="identities"]').click();
await until(async () => (await page.locator("#identities .idrow").count()) === 1);

await check("an identity with no App set up offers the setup, and sends nothing until it is pressed", async () => {
  await page.locator('#identities [data-identity="personal"]').click();
  const offer = '#identities [data-open="personal"] [data-ids="app"]';
  if (!(await until(async () => await visible(offer)))) throw new Error("nothing offers the App");
  if ((await text(offer)) !== "Set up a GitHub App") throw new Error(`it offers ${await text(offer)}`);
  await page.locator(offer).click();
  if (!(await until(async () => await visible("#idsappid")))) throw new Error("no App ID field");
  if (!(await text("#idsappsays")).includes("give its App ID and that key here")) throw new Error(`it says ${await text("#idsappsays")}`);
  if ((await page.locator("#idsappkey").getAttribute("type")) !== "password") throw new Error("the key's field shows what is in it");
  await page.locator("#idsappid").fill("123");
  await page.locator('[data-ids="app-go"]').click();
  if (!(await until(async () => (await said()).startsWith("Paste the App's private key")))) throw new Error(`it says ${await said()}`);
  if (setups.length) throw new Error("a setup was sent with no key");
});

await check("a key that is not the App's is refused in GitHub's terms, and nothing is kept", async () => {
  await page.locator("#idsappkey").fill(WRONG);
  await page.locator('[data-ids="app-go"]').click();
  if (!(await until(() => setups.length === 1))) throw new Error("nothing was sent");
  const s = setups[0];
  if (s.method !== "POST" || s.body.app_id !== "123" || s.body.identity !== "personal") throw new Error(`it sent ${s.method} ${JSON.stringify({ ...s.body, key: "…" })}`);
  if (s.status !== 400) throw new Error(`the server answered ${s.status}`);
  if (s.text.includes(inside(WRONG))) throw new Error("the refusal carries the key");
  if (!(await until(async () => (await said()).startsWith("Not set up: GitHub did not accept App ID 123 with this private key")))) throw new Error(`it says ${await said()}`);
  if (fs.existsSync(path.join(home, "private", "github-app.pem"))) throw new Error("the refused key was kept");
  if (!asked.includes("/app")) throw new Error(`GitHub was not asked: ${asked.join(", ")}`);
  if (await keyOnPage()) throw new Error("the key is in the page's HTML");
});

await check("the key chosen as a file is set up under the open identity, and is nowhere on the page", async () => {
  await page.locator("#idsappkey").fill("");
  // The page redraws between the picker opening and the file being chosen, as it does when an
  // answer it asked for lands then: the choice is made on the field that was opened.
  const picker = await page.locator("[data-appfile]").elementHandle();
  await page.evaluate(() => drawIds());
  await picker.setInputFiles(keyFile);
  if (!(await until(async () => (await said()).startsWith("Read skein-test-app.private-key.pem.")))) throw new Error(`it says ${await said()}`);
  if (!(await page.locator("#idsappkey").inputValue()).includes("BEGIN RSA PRIVATE KEY")) throw new Error("the file was not read into the key's field");
  if (await keyOnPage()) throw new Error("the key is in the page's HTML");
  await page.locator('[data-ids="app-go"]').click();
  if (!(await until(() => setups.length === 2))) throw new Error("nothing was sent");
  if (setups[1].status !== 200) throw new Error(`the server answered ${setups[1].status} ${setups[1].text}`);
  if (setups[1].text.includes(inside(RIGHT))) throw new Error("the answer carries the key");
  if (!(await until(async () => (await said()).startsWith("GitHub knows this as skein test app, App 123 of acme. It is set up and under this identity.")))) throw new Error(`it says ${await said()}`);
  if (!(await until(async () => (await page.locator('#identities [data-open="personal"] .idcred[data-cred="app"]').count()) === 1))) throw new Error("the App is not listed under personal");
  if (await page.locator("#idsappkey").count()) throw new Error("the key's field is still open");
  const kept = fs.statSync(path.join(home, "private", "github-app.pem"));
  if ((kept.mode & 0o777) !== 0o600) throw new Error(`the key is kept at ${(kept.mode & 0o777).toString(8)}`);
  if (await keyOnPage()) throw new Error("the key is in the page's HTML");
});

await check("the App's line gives its install link and says when it is installed, without a reload", async () => {
  const line = "#idsappinstall";
  if (!(await until(async () => (await visible(line)) && (await page.locator(line).getAttribute("data-install")) === "waiting"))) throw new Error(`the App's line reads ${await page.locator(line).innerText().catch(() => "nothing")}`);
  const link = await page.locator(`${line} a`).evaluate(a => ({ href: a.href, target: a.target, rel: a.rel }));
  if (link.href !== "https://github.com/apps/skein-test-app/installations/new" || link.target !== "_blank" || !/noopener/.test(link.rel)) throw new Error(`the link is ${JSON.stringify(link)}`);
  const before = listings;
  if (!(await until(() => listings >= before + 1, 7000))) throw new Error("the page does not ask again while it waits");
  installed = true;
  if (!(await until(async () => (await page.locator(line).getAttribute("data-install")) === "installed", 12000))) throw new Error(`the App's line reads ${await text(line)}`);
  if (!(await text(line)).startsWith("Installed: it reaches 1 repo of acme.")) throw new Error(`it says ${await text(line)}`);
  const settled = listings;
  await page.waitForTimeout(5000);
  if (listings !== settled) throw new Error("the page goes on asking once the App is installed");
  if (toGithub.length) throw new Error(`the page asked GitHub itself: ${toGithub.join(", ")}`);
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-appsetup-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
github.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

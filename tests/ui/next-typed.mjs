// Words typed in the page's forms, over a reload of the tab (SKEIN-2186), in a real browser against
// a real `skein-server`. The Inbox's own answers are next-inbox.mjs's.
//
// Real: the settings, the identities, the connections and this machine's name, each through its
// route and read back from the fixture. Faked in the browser: one box's rules, whose shape is
// `box_rules::BoxRules`'s.
//
// # What makes each check fail
//
// - `twBack` not called by `redraw`, or `twKeep` storing nothing: every check that reloads.
// - `twSaysChange` gone, or `twBack` passing over a field a redraw made anew: "a setting typed before a reload is there after it, said to be unsaved, and
//   Enter saves it" (Enter saves nothing).
// - `data-keep` on a token's field and `twKeep` keeping password fields, or `arKeep` storing the
//   pasted address as typed: "no token, key, password or pairing line is ever stored".
// - the forms not forgetting: "... goes when it is cancelled" and "... once it is sent".
// - `twBack` leaving a field whose drawn value changed, or `again` gone from Settings' pages:
//   "Settings reads its values again when the tab gets the focus, and a changed field keeps its words".
//
//   node tests/ui/next-typed.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "d".repeat(64);
const FLEET = "skein-next-typed";
const BOX = "alpha-main";
// Typed into every field that takes a secret; none is a credential.
const SECRET = "skein-test-typed-secret";

const root = freshFixture(fixtureRoot(), "skein-next-typed-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.mkdirSync(path.join(fleet, BOX), { recursive: true });
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
const CONFIG = path.join(home, "config.json");
fs.writeFileSync(CONFIG, JSON.stringify({ fleet_sandbox: FLEET }));
const stored = () => JSON.parse(fs.readFileSync(CONFIG, "utf8"));
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "https://github.com/acme/alpha.git", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
fs.writeFileSync(path.join(home, "identities.json"), JSON.stringify({ identities: [{ id: "me", name: "Personal", credentials: [] }] }));
fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
const listener = net.createServer(c => c.destroy());
await new Promise(res => listener.listen(path.join(fleet, BOX, "session.sock"), res));

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet, SKEIN_ATTACH_CMD: "exec cat", SKEIN_SHELL_CMD: "exec cat", GH_TOKEN: "" },
});
const base = `http://127.0.0.1:${door.port}`;
const auth = { Authorization: `Bearer ${API_TOKEN}` };

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const ruleOf = (id, text) => ({ id, text, scope: "box", setBy: "owner", setAt: "2026-12-01T10:00:00Z", state: "active", history: [] });
let entries = [ruleOf("o-1", "never push to main"), ruleOf("o-2", "run the gates")];
await page.route(`**/api/boxes/${BOX}/rules`, route => {
  if (route.request().method() === "POST") entries = [...entries, ruleOf("o-3", route.request().postDataJSON().text)];
  route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({
    rules: entries.map(r => r.text), entries, proposals: [], path: "/x/rules.jsonl", boxRead: true, note: "" }) });
});

// Everything this tab has stored, read at every step a secret has been typed by.
const kept = () => page.evaluate(() => JSON.stringify([...Object.entries(sessionStorage), ...Object.entries(localStorage)]));
const leaked = [];
const secretTyped = async where => { if ((await kept()).includes(SECRET)) leaked.push(where); };
const visible = sel => page.locator(sel).first().isVisible();
const value = sel => page.locator(sel).first().inputValue();
const see = async sel => { if (!(await until(() => visible(sel)))) throw new Error(`${sel} is not on screen`); };
const holds = async (sel, want) => {
  if (!(await until(async () => (await visible(sel)) && (await value(sel)) === want))) {
    throw new Error(`${sel} holds ${JSON.stringify(await visible(sel) ? await value(sel) : null)}, not ${JSON.stringify(want)}`);
  }
};
const reload = () => page.reload({ waitUntil: "domcontentloaded" });
const settings = async key => { await page.evaluate(k => go("settings", k), key); };

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

await check("a name typed in Set up is there after a reload, and is kept no longer once it is sent", async () => {
  await page.evaluate(() => go("setup"));
  await see("#frmachine");
  await page.locator("#frmachine").fill("mac-studio");
  await reload();
  await holds("#frmachine", "mac-studio");
  await page.locator('[data-fr="machine"]').click();
  if (!(await until(async () => !(await visible("#frmachine"))))) throw new Error("the step did not go");
  if ((await kept()).includes("setup/machine")) throw new Error("the name is still kept");
});

const cap = '#fleetset [data-fs="box_memory_max"]', disk = '#fleetset [data-fs="box_disk_max"]';
await check("a setting typed before a reload is there after it, said to be unsaved, and Enter saves it", async () => {
  await settings("fleet");
  await see(cap);
  await page.locator(cap).click();
  await page.keyboard.press("ControlOrMeta+A");
  await page.keyboard.type("7g");
  await reload();
  await holds(cap, "7g");
  if (!(await page.locator('[data-fssaid="box_memory_max"]').innerText()).includes("not saved yet")) throw new Error("nothing says it is not saved");
  if (stored().box_memory_max) throw new Error("the reload saved it");
  // A redraw that makes the field anew leaves it as able to save.
  const anew = await page.evaluate(sel => {
    const was = document.querySelector(sel);
    FS.said.box_disk_max = { text: "a line that was not there", tone: "" };
    drawFleetSet();
    return document.querySelector(sel) !== was;
  }, cap);
  if (!anew) throw new Error("the field was not made anew, so this proves less than it says");
  await holds(cap, "7g");
  await page.locator(cap).press("Enter");
  if (!(await until(() => /^7g/i.test(stored().box_memory_max || "")))) throw new Error(`config.json has ${JSON.stringify(stored())}`);
  if (!(await until(async () => !(await kept()).includes("settings/box_memory_max")))) throw new Error("the saved value is still kept");
});

await check("Settings reads its values again when the tab gets the focus, and a changed field keeps its words", async () => {
  await page.locator(disk).click();
  await page.keyboard.press("ControlOrMeta+A");
  await page.keyboard.type("33g");
  const r = await fetch(`${base}/api/settings`, { method: "POST", headers: { ...auth, "Content-Type": "application/json" }, body: JSON.stringify({ box_memory_max: "9g", box_disk_max: "44g" }) });
  if (!r.ok) throw new Error(`the other tab's save was refused: ${await r.text()}`);
  const now = stored().box_memory_max;
  if ((await value(cap)) === now) throw new Error("the page has it already, so this proves nothing");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await holds(cap, now);
  await holds(disk, "33g");
  await page.locator(disk).press("Enter");
  if (!(await until(() => /^33g/i.test(stored().box_disk_max || "")))) throw new Error(`config.json has ${JSON.stringify(stored())}`);
});

await check("a connection being added is there after a reload without its token, and goes when it is cancelled", async () => {
  await settings("tracking");
  await page.locator("#trkadd").click();
  const card = '#tracking [data-conn=""]';
  await page.locator(`${card} [data-field="token"]`).fill(SECRET);
  await secretTyped("a connection's token");
  await page.locator(`${card} [data-field="label"]`).fill("Backlog");
  await reload();
  await holds(`${card} [data-field="label"]`, "Backlog");
  await holds(`${card} [data-field="token"]`, "");
  await page.locator(`${card} [data-trk="cancel-new"]`).click();
  await reload();
  await see("#trkadd");
});

await check("an identity's open form is there after a reload, with its words and an empty token", async () => {
  await settings("identities");
  await page.locator('#identities [data-identity="me"]').click();
  await page.locator('#identities [data-ids="add"]').click();
  await page.locator("#idslabel").fill("work-pat");
  await page.locator("#idsmore").fill("acme/web");
  await page.locator("#idstoken").fill(SECRET);
  await secretTyped("an identity's token");
  await reload();
  await holds("#idslabel", "work-pat");
  await holds("#idsmore", "acme/web");
  await holds("#idstoken", "");
  // Another form of the same identity is another subject: none of these words are in it.
  await page.locator('#identities [data-ids="edit"]').click();
  await holds("#idsname", "Personal");
  await page.locator("#idscemail").fill("me@example.com");
  await reload();
  await holds("#idscemail", "me@example.com");
  await page.locator('#identities .idform [data-ids="cancel"]').click();
  await reload();
  await page.locator('#identities [data-identity="me"]').click();
  await see('#identities [data-ids="edit"]');
  if (await visible("#idscemail")) throw new Error("the cancelled form came back");
  await page.locator('#identities [data-ids="edit"]').click();
  await holds("#idscemail", "");
  await page.locator('#identities .idform [data-ids="cancel"]').click();
});

await check("an App's id is there after a reload and its key is not, nor the read-only token", async () => {
  await page.locator('#identities [data-ids="app"]').click();
  await page.locator("#idsappid").fill("4242");
  await page.locator("#idsappkey").fill(SECRET);
  await secretTyped("an App's key");
  await reload();
  await holds("#idsappid", "4242");
  await holds("#idsappkey", "");
  await page.locator('#identities [data-ids="read"]').click();
  await page.locator("#idsreadtoken").fill(SECRET);
  await secretTyped("the read-only token");
});

await check("a box's rule being written is there after a reload, and is kept no longer once it is sent", async () => {
  const rules = async () => {
    await page.evaluate(b => openBox(b), BOX);
    await page.locator('#boxtabs .btab[data-pane="rules"]').click();
  };
  await rules();
  await page.locator('[data-edit="o-2"]').click();
  await page.locator("#ruledraft").fill("run the gates before a push");
  await reload();
  await rules();
  await holds("#ruledraft", "run the gates before a push");
  // The rule it would change goes: the words have nowhere to go, and the page is not left without Add.
  entries = entries.filter(r => r.id !== "o-2");
  await reload();
  await rules();
  await see("#ruleadd");
  await page.locator("#ruleadd").click();
  await page.locator("#ruledraft").fill("ask before deleting");
  await reload();
  await rules();
  await holds("#ruledraft", "ask before deleting");
  await page.locator("#rulego").click();
  await see("#ruleadd");
  await reload();
  await rules();
  await see("#ruleadd");
  if (!entries.some(r => r.text === "ask before deleting")) throw new Error("the rule was not sent");
});

await check("a rule for a repo being written on the Memory page is there after a reload, and goes when it is cancelled", async () => {
  await page.evaluate(() => openMemories("alpha"));
  await page.locator("#mradd").click();
  await page.locator("#mrdraft").fill("one PR per lane");
  await reload();
  await holds("#mrdraft", "one PR per lane");
  await page.locator("#mrcancel").click();
  await reload();
  await see("#mradd");
});

await check("what is typed in Add a repo is there at its next opening after a reload, but for an address with a credential, and goes with Cancel", async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="paste"]').click();
  await page.locator("#arpaste").fill("https://git.example.com/a/web.git");
  await page.locator("#arcalled").fill("web-two");
  await page.locator("#artask").fill("read the docs");
  await reload();
  await page.locator("#addrepobtn").click();
  await holds("#arpaste", "https://git.example.com/a/web.git");
  await holds("#arcalled", "web-two");
  await holds("#artask", "read the docs");
  await page.locator("#arpaste").fill("");
  await page.locator("#arpaste").pressSequentially(`https://me:${SECRET}@git.example.com/a/web.git`);
  await secretTyped("an address with a password");
  await page.locator("#arpaste").fill(`https://${SECRET}`);
  await secretTyped("an address half typed");
  await page.locator('#addrepo [data-ar="close"][data-drop]').click();
  await reload();
  await page.locator("#addrepobtn").click();
  await holds("#artask", "");
  await page.locator('#addrepo [data-ar="close"][data-drop]').click();
});

await check("no token, key, password or pairing line is ever stored", async () => {
  await settings("machines");
  await see("#omjoinline");
  await page.locator("#omjoinline").fill(`skein-pair://mini.example/${SECRET}`);
  await secretTyped("a pairing line");
  if (leaked.length) throw new Error(`stored: ${leaked.join(", ")}`);
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-typed-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await closeBrowser(browser);
listener.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

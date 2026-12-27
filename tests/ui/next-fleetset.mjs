// Settings → Fleet at /next (SKEIN-1729), in a real browser against a real `skein-server`.
//
// Real: `GET` and `POST /api/settings`, against a real `config.json` this suite reads back, so a
// save is held to what lands on disk and to what it leaves alone. Each settings request passes
// through the browser's route so what was sent is seen. Faked in the BROWSER: the sandbox's
// measured size (`/api/fleet/resources`), the plan (`/api/fleet/plan`), the browser store
// (`/api/fleet/browsers`) and applying the ceilings (`POST /api/fleet/limits`), which a fixture
// fleet has none of; the shapes are the routes' (`FleetResources`, `api_fleet_plan`, `StoreView`,
// `api_fleet_limits`). What is under test is what the PAGE asks, what it sends, and what it shows.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - the `loadView` wrap removed: "Fleet is a page of Settings, and a reload comes back to it".
// - `fleetSetWrite` sending every row's value: "a field is saved alone, and the rest of
//   config.json is left as it was".
// - `fleetSetRows` reading a day count with `||`: "a stored 0 day count shows as 0, and a word
//   typed for one is refused without sending it".
// - `fsApply` not waiting for `FS.pending`: "Apply waits for a save still on its way, then says
//   which box was left as it was".
//
// - the telemetry row left out of `FLEETSET_ROWS`, and `fleetTelemetrySaid` answering "" always:
//   "the telemetry plugin switch reads off, saves on alone into config.json, and says it reaches a
//   box at its next start" (SKEIN-1784).
//
// The two switches (SKEIN-1739), against the real routes, `GET /api/machine/status` among them:
//
// - `Config::holds_repos` defaulting off: "this machine's switches read as a fresh install has
//   them, under the name the status answer gives it". (`FLEETSET_DEFAULT_ON` without it does not
//   turn this red, since `GET /api/settings` always carries the field; the node test holds that.)
// - `fsSave` dropping the repos of a refused Holds off (`fsShowHeld([])` on the refusal): "Holds
//   off over a held repo is refused in the server's words, and its page is offered".
// - `repos::unless_holding` not asked by the settings route: the same check, as a 200 and a
//   written false.
// - `config::holds_refusal` not asked by `add_repo_with_token` or `admit_new_box`: "with none
//   held Holds turns off, and adding a repo and creating a box are then refused".
//
//   node tests/ui/next-fleetset.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, hintsCut, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "c".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-next-fleetset-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
// A field this page does not draw, which no save from it may touch, and a day count of 0.
const CONFIG = path.join(home, "config.json");
fs.writeFileSync(CONFIG, JSON.stringify({ github_app_id: "123", stale_build_days: 0 }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), "[]");
const stored = () => JSON.parse(fs.readFileSync(CONFIG, "utf8"));

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

const HOST_CMD = "sbx rm skein-fleet && sbx create skein-fleet";
const HOST_LINE = `skein cannot remake the sandbox it runs in: \`sbx rm -f\` deletes it.\n\nOn the host: \`${HOST_CMD}\`.\n\nIf you don't: nothing changes.`;
// The server's words about the size, which the page draws as they are (SKEIN-2079).
const SIZE = { title: "The VM's size", sub: "What the line gives the VM.", when: "When you run the line.", disk_when: "A disk only grows.", one_disk_when: "Not used.", memory_hint: "Shares of the VM.", cpus_hint: "Blank, it stays as it is.", host_title: "Changing its size is a job for the host", host_why: "The VM restarts to change size.", sized_by: "This line carries the sizes saved here." };
const G = 1024 ** 3;
await page.route("**/api/fleet/resources", route => route.fulfill(json({ cpus: 8, mem_total: 16384, disk_total: 40960 })));
await page.route("**/api/fleet/plan", route => route.fulfill(json({ sandbox: "skein-fleet", lifecycle_refusal: HOST_LINE, size: SIZE })));
await page.route("**/api/fleet/browsers", route => route.fulfill(json({ bytes: 5 * G, budget: 6 * G, fill_cap: 2 * G, entries: [{ name: "chromium-1", bytes: 5 * G, boxes: [] }], limits_problem: "" })));
// What happened, in order: each settings POST as it was sent and as it was answered, and each
// apply.
const events = [];
let slowSave = 0;   // ms the next settings POST is held before it reaches the server
await page.route("**/api/settings", async route => {
  const req = route.request();
  if (req.method() !== "POST") return route.fulfill({ response: await route.fetch() });
  const body = JSON.parse(req.postData() || "null");
  events.push({ what: "save", body });
  if (slowSave) { const ms = slowSave; slowSave = 0; await new Promise(r => setTimeout(r, ms)); }
  const real = await route.fetch();
  const text = await real.text();
  events.push({ what: "saved", status: real.status(), text });
  route.fulfill({ response: real, body: text });
});
await page.route("**/api/fleet/limits", route => {
  events.push({ what: "apply" });
  route.fulfill(json({ failed: ["web-a"] }));
});

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 6000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(80); }
  return !!(await f());
};
const text = sel => page.locator(sel).innerText();
const want = (got, w, what) => { if (!got.includes(w)) throw new Error(`${what} has no ${JSON.stringify(w)}: ${JSON.stringify(got)}`); };
const field = key => page.locator(`#fleetset [data-fs="${key}"]`);
const said = key => page.locator(`#fleetset [data-fssaid="${key}"]`);
const saidSoon = async (key, w) => {
  if (!(await until(async () => (await said(key).innerText()).includes(w)))) {
    throw new Error(`${key} said ${JSON.stringify(await said(key).innerText())}, not ${JSON.stringify(w)}`);
  }
};
const saves = () => events.filter(e => e.what === "save").map(e => e.body);
const open = async () => {
  await until(async () => (await page.locator("#nav-settings").count()) > 0);
  await page.locator("#nav-settings").click();
  await page.locator('.setnav [data-setting="fleet"]').click();
  if (!(await until(async () => (await field("box_memory_max").count()) === 1))) throw new Error(`the page never drew: ${JSON.stringify(await text("#fleetset"))}`);
};

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

console.log("\nSettings → Fleet");
await check("Fleet is a page of Settings, and a reload comes back to it", async () => {
  await open();
  if (await page.locator("#cost").isVisible()) throw new Error("Cost is still on screen beside Fleet");
  if ((await page.locator('.setnav [data-setting="fleet"]').getAttribute("aria-current")) !== "page") throw new Error("the nav does not say Fleet is the page");
  await page.reload({ waitUntil: "domcontentloaded" });
  if (!(await until(async () => (await field("box_memory_max").count()) === 1 && await page.locator("#fleetset").isVisible()))) {
    throw new Error("a reload did not come back to Fleet");
  }
});
await check("what this sandbox has is the measured reading, and the host line is the plan's own", async () => {
  want(await text("#fshas"), "8 CPUs · 16.0G memory · 40.0G disk", "This sandbox has");
  // What would make this fail: the command left in the prose, with nothing to copy it by.
  const line = page.locator("#fshostline");
  want(JSON.stringify(await line.locator(".bshint > span:not(.rpcmd)").allInnerTexts()), JSON.stringify(["skein cannot remake the sandbox it runs in: sbx rm -f deletes it.", "On the host:", "If you don't: nothing changes."]), "the host line");
  want(JSON.stringify(await line.locator("[data-copy]").evaluateAll(els => els.map(e => e.dataset.copy))), JSON.stringify([HOST_CMD]), "the command to copy");
  // SKEIN-688: the line is sized by this page's settings, and says so beside it.
  want(await text("#fshostsize"), SIZE.sized_by, "the host line's size sentence");
  for (const w of Object.values(SIZE)) want(await text("#fleetset"), w, "the page");
  want(await text("#fsbrowseruse"), "The store holds 5.0G of 6.0G now, in 1 browser. New browser requests wait until there is room for one more fetch.", "the browser store");
});
await check("the settings the owner dropped are not on the page", async () => {
  const all = await text("#fleetset");
  for (const gone of ["AI enrichment", "Save every box", "Diagnostics", "Clean", "Module notes", "Default agent", "Git name"]) {
    if (all.includes(gone)) throw new Error(`the page still offers ${JSON.stringify(gone)}`);
  }
});
await check("a field is saved alone, and the rest of config.json is left as it was", async () => {
  await field("box_memory_max").fill("6g");
  await field("box_memory_max").press("Tab");
  await saidSoon("box_memory_max", "Saved.");
  const sent = saves();
  if (JSON.stringify(sent) !== JSON.stringify([{ box_memory_max: "6g" }])) throw new Error(`sent ${JSON.stringify(sent)}`);
  const c = stored();
  if (c.box_memory_max !== "6g" || c.github_app_id !== "123" || c.stale_build_days !== 0) throw new Error(`config.json is ${JSON.stringify(c)}`);
});
await check("a stored 0 day count shows as 0, and a word typed for one is refused without sending it", async () => {
  const v = await field("stale_build_days").inputValue();
  if (v !== "0") throw new Error(`a stored 0 shows as ${JSON.stringify(v)}`);
  const before = saves().length;
  await field("stale_build_days").fill("five");
  await field("stale_build_days").press("Tab");
  await saidSoon("stale_build_days", "A whole number of days, or 0 to turn it off.");
  if (saves().length !== before) throw new Error(`a word was sent: ${JSON.stringify(saves().slice(before))}`);
  await field("stale_build_days").fill("9");
  await field("stale_build_days").press("Tab");
  await saidSoon("stale_build_days", "Saved.");
  if (stored().stale_build_days !== 9) throw new Error(`config.json has ${stored().stale_build_days}`);
});
await check("a browser limit the server refuses is said in its words, and nothing is written", async () => {
  await field("browser_fill_cap").fill("100m");
  await field("browser_fill_cap").press("Tab");
  await saidSoon("browser_fill_cap", "Not saved:");
  const refused = events.filter(e => e.what === "saved").pop();
  if (refused.status !== 400) throw new Error(`the server answered ${refused.status}`);
  want(await said("browser_fill_cap").innerText(), JSON.parse(refused.text).error.slice(0, 40), "the refusal");
  if ("browser_fill_cap" in stored() && stored().browser_fill_cap === "100m") throw new Error("the refused cap was written");
});
await check("Apply waits for a save still on its way, then says which box was left as it was", async () => {
  events.length = 0;
  slowSave = 800;
  await field("box_memory_high").fill("4g");
  // The click takes the focus from the field, which saves it; the save is held 800 ms.
  await page.locator("#fsapply").click();
  await saidSoon("apply", "Applied. web-a has no memory group and was left as it is.");
  const order = events.map(e => e.what).join(",");
  if (order !== "save,saved,apply") throw new Error(`the order was ${order}`);
  if (stored().box_memory_high !== "4g") throw new Error(`config.json has ${JSON.stringify(stored().box_memory_high)}`);
});
await check("the plugin switch saves off alone and says the approved sentence", async () => {
  events.length = 0;
  await page.locator('#fleetset button[data-fs="box_plugin"]').click();
  await saidSoon("box_plugin", "Saved. Boxes pick this up at their next session; the ones running now keep what they started with.");
  if (JSON.stringify(saves()) !== JSON.stringify([{ box_plugin: false }])) throw new Error(`sent ${JSON.stringify(saves())}`);
  if (stored().box_plugin !== false) throw new Error("config.json still has the plugin on");
  if ((await page.locator('#fleetset button[data-fs="box_plugin"]').getAttribute("aria-checked")) !== "false") throw new Error("the switch still reads on");
});
await check("the telemetry plugin switch reads off, saves on alone into config.json, and says it reaches a box at its next start", async () => {
  events.length = 0;
  const t = page.locator('#fleetset button[data-fs="anthropic_telemetry"]');
  if ((await t.getAttribute("aria-checked")) !== "false") throw new Error("the telemetry plugin reads on for a fleet that never turned it on");
  want(await page.locator('#fleetset [data-row="anthropic_telemetry"]').innerText(), "From each box's next start.", "the telemetry row");
  await t.click();
  await saidSoon("anthropic_telemetry", "Saved. Each box picks this up at its next start; the ones running now keep what they started with until they are restarted.");
  if (JSON.stringify(saves()) !== JSON.stringify([{ anthropic_telemetry: true }])) throw new Error(`sent ${JSON.stringify(saves())}`);
  if (stored().anthropic_telemetry !== true) throw new Error(`config.json has ${JSON.stringify(stored().anthropic_telemetry)}`);
  if (stored().box_plugin !== false) throw new Error("saving the telemetry switch put the plugin switch back");
  if ((await t.getAttribute("aria-checked")) !== "true") throw new Error("the switch still reads off");
});
const sw = key => page.locator(`#fleetset button[data-fs="${key}"]`);
const ask = (url, body) => page.evaluate(async ([u, b]) => {
  const r = await fetch(u, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(b) });
  return { status: r.status, text: await r.text() };
}, [url, body]);
await check("this machine's switches read as a fresh install has them, under the name the status answer gives it", async () => {
  const status = await page.evaluate(async () => (await fetch("/api/machine/status")).json());
  if (status.holds_repos !== true || status.takes_jobs !== false) throw new Error(`the status answer is ${JSON.stringify(status)}`);
  want(await text('#fleetset [data-group="machine"]'), status.machine, "This machine's line");
  if ((await sw("holds_repos").getAttribute("aria-checked")) !== "true") throw new Error("Holds repos and boxes reads off on a fresh install");
});
await check("Holds off over a held repo is refused in the server's words, and its page is offered", async () => {
  fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{ id: "web", source: "https://github.com/o/web.git", store: path.join(home, "repos/web/store/data") }]));
  events.length = 0;
  await sw("holds_repos").click();
  await saidSoon("holds_repos", "holds web, so it cannot be set to hold no repos");
  const answered = events.filter(e => e.what === "saved").pop();
  if (answered.status !== 409) throw new Error(`the server answered ${answered.status}`);
  if (stored().holds_repos === false) throw new Error("Holds was written off over web");
  if ((await sw("holds_repos").getAttribute("aria-checked")) !== "true") throw new Error("the switch reads off after the refusal");
  const offer = page.locator('#fleetset button[data-fsrepo="web"]');
  if ((await offer.count()) !== 1) throw new Error("web's page is not offered");
  await offer.click();
  if (!(await until(async () => await page.locator("#place-repo").isVisible()))) throw new Error("the offer did not open web's page");
  fs.writeFileSync(path.join(home, "repos.json"), "[]");
  await page.locator("#nav-settings").click();
  await page.locator('.setnav [data-setting="fleet"]').click();
  if (!(await until(async () => (await sw("holds_repos").count()) === 1))) throw new Error("Fleet did not come back");
});
await check("with none held Holds turns off, and adding a repo and creating a box are then refused", async () => {
  await sw("holds_repos").click();
  await saidSoon("holds_repos", "Saved.");
  if (stored().holds_repos !== false) throw new Error("config.json still has Holds on");
  if ((await page.locator('#fleetset button[data-fsrepo]').count()) !== 0) throw new Error("a repo is still offered");
  const status = await page.evaluate(async () => (await fetch("/api/machine/status")).json());
  const sentence = `${status.machine} is set to hold no repos; turn on Holds repos and boxes in its Fleet page`;
  const add = await ask("/api/repos", { source: "https://github.com/o/n.git" });
  if (add.status !== 400 || !add.text.includes(sentence)) throw new Error(`the add was answered ${add.status}: ${add.text}`);
  const made = await ask("/api/boxes/web-swift-otter/create", { repo: "web", branch: "", task: "" });
  if (made.status !== 400 || !made.text.includes(sentence)) throw new Error(`the create was answered ${made.status}: ${made.text}`);
  if (JSON.parse(fs.readFileSync(path.join(home, "repos.json"), "utf8")).length) throw new Error("a repo was recorded");
});
// SKEIN-2127. What would make this fail: a field narrower than its hint, at a desk or on a phone,
// where a field's text is larger.
await check("every field on the page is wide enough for its hint", async () => {
  await page.reload({ waitUntil: "domcontentloaded" });
  if (!(await until(() => field("box_memory_max").isVisible()))) throw new Error("the page did not come back");
  await page.evaluate(() => { for (const e of document.querySelectorAll("#fleetset input[placeholder]")) e.value = ""; });
  try {
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 1000 });
      const cut = await hintsCut(page);
      if (cut.length) throw new Error(`at ${width}px: ${JSON.stringify(cut)}`);
    }
  } finally { await page.setViewportSize({ width: 1440, height: 1000 }); }
});
await check("another Settings page hides Fleet", async () => {
  await page.locator('.setnav [data-setting="cost"]').click();
  if (!(await until(async () => !(await page.locator("#fleetset").isVisible())))) throw new Error("Fleet stayed on screen under Cost");
});
await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});
if (process.env.SKEIN_NEXT_SHOT) {
  await page.locator('.setnav [data-setting="fleet"]').click();
  await page.waitForTimeout(400);
  await page.screenshot({ path: process.env.SKEIN_NEXT_SHOT, fullPage: true });
  console.log(`screenshot: ${process.env.SKEIN_NEXT_SHOT}`);
}

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-fleetset-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

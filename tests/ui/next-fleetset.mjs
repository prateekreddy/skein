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
// Paired machines, Add a machine and Forget (SKEIN-1740, SKEIN-1767):
//
// - Forget's click calling `fsForget` at once instead of asking: "Forget asks in the page, with what
//   it costs and what the other machine keeps, and Keep it leaves the pairing".
// - `fsForget` not reading the peers again: "Forget removes the record and the secret file here,
//   and says the other machine could not be told".
// - `fsForget` sending POST instead of DELETE: the same check, as "Not forgotten: Method Not
//   Allowed".
// - `fsPair` not reading the peers again after a join: "a pairing that takes is said, and the
//   machine is listed from the real peers answer".
// What removes the record and the secret on disk is held by `tests/server/pair.rs` and
// `machine::pair`'s own test, each broken in turn there.
//
// A peer's status and a machine that forgot this one (SKEIN-1741, SKEIN-1777):
//
// - the status line left out of `fsPeerHtml`: "a pairing that takes is said, and the machine is
//   listed from the real peers answer" and "a paired machine's line carries its status".
// - `fsForget` saying a fixed sentence instead of `fleetForgetDone`'s: "Forget removes the record
//   and the secret file here, and says the other machine could not be told".
// - Dismiss's click not calling `fsForget`: "... and a machine that forgot this one is said and
//   dismissed", as "the note is still drawn after Dismiss".
//
//   node tests/ui/next-fleetset.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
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
    // No machine port: this suite's server answers no other machine, as a fresh install does.
    SKEIN_MACHINE_ADDR: "",
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

const HOST_LINE = "skein cannot remake the sandbox it runs in. On the host: sbx rm skein-fleet && sbx create skein-fleet";
// The server's words about the size, which the page draws as they are (SKEIN-2079).
const SIZE = { title: "The VM's size", sub: "What the line gives the VM.", when: "When you run the line.", disk_when: "A disk only grows.", one_disk_when: "Not used.", memory_hint: "Shares of the VM.", cpus_hint: "Blank, it stays as it is.", host_title: "Changing its size is a job for the host", host_why: "The VM restarts to change size.", sized_by: "This line carries the sizes saved here." };
const G = 1024 ** 3;
await page.route("**/api/fleet/resources", route => route.fulfill(json({ cpus: 8, mem_total: 16384, disk_total: 40960 })));
await page.route("**/api/fleet/plan", route => route.fulfill(json({ sandbox: "skein-fleet", why: "", lifecycle_refusal: HOST_LINE, size: SIZE, host: {}, proposed: {} })));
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
  want(await text("#fshostline"), HOST_LINE, "the host line");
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
  want(await said("browser_fill_cap").innerText(), refused.text.trim().slice(0, 40), "the refusal");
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
  if ((await sw("takes_jobs").getAttribute("aria-checked")) !== "false") throw new Error("Takes jobs reads on on a fresh install");
});
await check("Takes jobs saves alone, and the status answer reports it", async () => {
  events.length = 0;
  await sw("takes_jobs").click();
  await saidSoon("takes_jobs", "Saved.");
  if (JSON.stringify(saves()) !== JSON.stringify([{ takes_jobs: true }])) throw new Error(`sent ${JSON.stringify(saves())}`);
  if (stored().takes_jobs !== true) throw new Error("config.json does not have it on");
  const status = await page.evaluate(async () => (await fetch("/api/machine/status")).json());
  if (status.takes_jobs !== true) throw new Error(`the status answer is ${JSON.stringify(status)}`);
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
// Paired machines and Add a machine (SKEIN-1740), and Forget (SKEIN-1767). Opening a code and a
// refused pairing are the real routes; this server has no machine port, so a pairing that takes is
// the one thing faked: the join is answered in the browser, and the fake writes the two records
// the real join writes (peers.json and the pair secret's file, at 0600) into this server's home,
// so what the page lists next is the real GET and what Forget removes is the real DELETE's work.
const machineDir = path.join(home, "private", "machine");
// Port 1 on loopback, where nothing answers: the server's look at its peers (every ten seconds,
// SKEIN-1741) and Forget's notice to the other machine (SKEIN-1777) both reach nothing, and say so.
const PEER = { fleet_id: "fleet-m3max", name: "m3-max", address: "127.0.0.1:1", paired_at: 1_765_000_000, fingerprint: "ab".repeat(32) };
const peerSecret = path.join(machineDir, "pair", PEER.fleet_id);
const peersOnDisk = () => { try { return JSON.parse(fs.readFileSync(path.join(machineDir, "peers.json"), "utf8")); } catch { return []; } };
const deletes = [];
page.on("request", req => { if (req.method() === "DELETE") deletes.push(req.url()); });
const dialogs = [];
page.on("dialog", d => { dialogs.push(d.message()); d.dismiss().catch(() => {}); });
await check("a code opened here is good for one pairing, and the page says this machine answers no other machine yet", async () => {
  await page.locator('.setnav [data-setting="fleet"]').click();
  await page.locator('#fleetset [data-fspair="offer"]').click();
  await page.locator("#fsofferaddr").fill("127.0.0.1");
  await page.locator("#fsoffergo").click();
  if (!(await until(async () => (await page.locator("#fscode").count()) === 1))) throw new Error(`no code was shown: ${JSON.stringify(await text("#fleetset [data-row=pair]"))}`);
  const code = await text("#fscode");
  if (!/^[0-9A-Z]{4}(-[0-9A-Z]{4}){4}$/.test(code)) throw new Error(`the code reads ${JSON.stringify(code)}`);
  want(await text("#fscodeline"), "Good for one pairing", "the code's line");
  want(await text("#fscodewarn"), "This machine is not answering other machines yet", "the warning");
});
await check("a pairing that nothing answers is refused in the server's words, and nothing is listed", async () => {
  await page.locator('#fleetset [data-fspair="join"]').click();
  await page.locator("#fsjoinaddr").fill("127.0.0.1:1");
  await page.locator("#fsjoincode").fill("0000-0000-0000-0000-0000");
  await page.locator("#fsjoingo").click();
  if (!(await until(async () => (await text("#fspairsaid")).startsWith("Not paired: ")))) throw new Error(`the refusal said ${JSON.stringify(await text("#fspairsaid"))}`);
  want(await text("#fspeers"), "None yet.", "Paired machines");
  if ((await page.locator("#fsjoinaddr").inputValue()) !== "127.0.0.1:1") throw new Error("the typed address was lost");
});
await check("a pairing that takes is said, and the machine is listed from the real peers answer", async () => {
  await page.route("**/api/machine/pair/join", route => {
    fs.mkdirSync(path.join(machineDir, "pair"), { recursive: true, mode: 0o700 });
    fs.writeFileSync(peerSecret, "f".repeat(64), { mode: 0o600 });
    fs.writeFileSync(path.join(machineDir, "peers.json"), JSON.stringify([PEER]));
    route.fulfill(json({ peer: PEER }));
  });
  await page.locator("#fsjoincode").fill("1111-1111-1111-1111-1111");
  await page.locator("#fsjoingo").click();
  if (!(await until(async () => (await text("#fspairsaid")) === "Paired with m3-max."))) throw new Error(`the page said ${JSON.stringify(await text("#fspairsaid"))}`);
  if (!(await until(async () => (await text("#fspeers")).includes("m3-max · 127.0.0.1:1, paired ")))) throw new Error(`Paired machines reads ${JSON.stringify(await text("#fspeers"))}`);
  want(await text(`#fleetset [data-peerheard="${PEER.fleet_id}"]`), "Not heard from yet.", "the machine's status line");
  await page.unroute("**/api/machine/pair/join");
});
const forgetButton = () => page.locator(`#fleetset button[data-fsforget="${PEER.fleet_id}"]`);
await check("Forget asks in the page, with what it costs and what the other machine keeps, and Keep it leaves the pairing", async () => {
  await forgetButton().click();
  const asked = await text(`#fleetset [data-peer="${PEER.fleet_id}"]`);
  want(asked, "Forget m3-max? This machine deletes its record of m3-max and the secret they share. To work with m3-max again, pair again with a new code, at both machines.", "the question");
  want(asked, "m3-max is told, and forgets this machine too. If it cannot be reached now, it is forgotten here all the same.", "the other side's half");
  if (await forgetButton().count()) throw new Error("Forget is still offered beside the question");
  await page.locator(`#fleetset button[data-fsforgetkeep="${PEER.fleet_id}"]`).click();
  if (deletes.length) throw new Error(`asking sent ${deletes.join(", ")}`);
  if (dialogs.length) throw new Error(`a browser dialog was raised: ${dialogs.join(" | ")}`);
  if (!fs.existsSync(peerSecret) || peersOnDisk().length !== 1) throw new Error("Keep it removed the pairing");
  if ((await forgetButton().count()) !== 1) throw new Error("Forget is not offered again after Keep it");
});
await check("Forget removes the record and the secret file here, and says the other machine could not be told", async () => {
  await forgetButton().click();
  await page.locator(`#fleetset button[data-fsforgetgo="${PEER.fleet_id}"]`).click();
  if (!(await until(async () => /^Forgot m3-max, but it could not be told \(nothing answered at 127\.0\.0\.1:1 .*[^.]\)\. It still lists this machine until it next reaches this one, or until you forget this one in its own Fleet page\.$/.test(await text("#fsforgetsaid"))))) {
    throw new Error(`the page said ${JSON.stringify(await text("#fsforgetsaid"))}`);
  }
  if (deletes.length !== 1 || !deletes[0].endsWith(`/api/machine/peers/${PEER.fleet_id}`)) throw new Error(`sent ${JSON.stringify(deletes)}`);
  if (peersOnDisk().length) throw new Error(`peers.json still has ${JSON.stringify(peersOnDisk())}`);
  if (fs.existsSync(peerSecret)) throw new Error("the pair secret's file is still there");
  want(await text("#fspeers"), "None yet.", "Paired machines");
  if (dialogs.length) throw new Error(`a browser dialog was raised: ${dialogs.join(" | ")}`);
});
// What the page draws of a peer's status and of a machine that forgot this one (SKEIN-1741,
// SKEIN-1777). A fixture server has no second machine to hear from, so the peers answer is the
// route's shape, faked in the browser; the two-server test in tests/server/pair.rs holds the real
// answer, and Dismiss is the real DELETE against a real note on disk.
const NOTE = { fleet_id: "fleet-mini01", name: "mini-01", at: 1_765_000_100 };
await check("a paired machine's line carries its status with its age, and a machine that forgot this one is said and dismissed", async () => {
  const status = { fleet_id: "fleet-air", machine: "air", arch: "aarch64", cores: 8, cores_free: 6, holds_repos: true, takes_jobs: true };
  fs.writeFileSync(path.join(machineDir, "forgotten-by.json"), JSON.stringify([NOTE]));
  await page.route("**/api/machine/peers", async route => {
    if (route.request().method() !== "GET") return route.fallback();
    const real = JSON.parse(await (await route.fetch()).text());
    route.fulfill(json({ ...real, peers: [{ fleet_id: "fleet-air", name: "air", address: "10.0.0.3:7879", paired_at: 1_765_000_000, fingerprint: "ab", heard: { at: 1_765_000_200, ago: 4, status: { ...status, protocol: real.protocol }, missed_at: null, missed: null } }] }));
  });
  await page.locator('.setnav [data-setting="cost"]').click();
  await page.locator('.setnav [data-setting="fleet"]').click();
  if (!(await until(async () => (await page.locator('#fleetset [data-peerheard="fleet-air"]').count()) === 1))) throw new Error(`no status line: ${JSON.stringify(await text("#fspeers"))}`);
  want(await text('#fleetset [data-peerheard="fleet-air"]'), "Seen 4 s ago · aarch64 · 8 cores, 6 free · takes jobs.", "air's status");
  want(await text(`#fleetset [data-forgottenby="${NOTE.fleet_id}"]`), "mini-01 forgot this machine on ", "the note");
  await page.unroute("**/api/machine/peers");
  deletes.length = 0;
  await page.locator(`#fleetset button[data-fsdismiss="${NOTE.fleet_id}"]`).click();
  if (!(await until(async () => (await page.locator(`#fleetset [data-forgottenby="${NOTE.fleet_id}"]`).count()) === 0))) throw new Error("the note is still drawn after Dismiss");
  if (deletes.length !== 1 || !deletes[0].endsWith(`/api/machine/peers/${NOTE.fleet_id}`)) throw new Error(`sent ${JSON.stringify(deletes)}`);
  const left = JSON.parse(fs.readFileSync(path.join(machineDir, "forgotten-by.json"), "utf8"));
  if (left.length) throw new Error(`forgotten-by.json still has ${JSON.stringify(left)}`);
  if (dialogs.length) throw new Error(`a browser dialog was raised: ${dialogs.join(" | ")}`);
});
// The real answer for a damaged record on disk, on the page and in the Forget that follows a mend.
// Broken by: the route answering an empty list for a file it cannot read, or the page not drawing
// `peers_unread`; and by the page dropping `visiting_kept` from a forget's answer.
await check("paired machines skein cannot read are said where they are listed, never as none", async () => {
  const file = path.join(machineDir, "peers.json");
  const again = async () => {
    await page.locator('.setnav [data-setting="cost"]').click();
    await page.locator('.setnav [data-setting="fleet"]').click();
  };
  const torn = JSON.stringify([PEER]).slice(0, 20);
  fs.writeFileSync(file, torn);
  await again();
  if (!(await until(async () => (await page.locator("#fspeersunread").count()) === 1))) throw new Error(`Paired machines reads ${JSON.stringify(await text("#fspeers"))}`);
  want(await text("#fspeers"), "Skein cannot read which machines are paired with this one (parsing ", "what is wrong");
  if ((await text("#fspeers")).includes("None yet.")) throw new Error("it still says there are none");
  if (fs.readFileSync(file, "utf8") !== torn) throw new Error("the damaged record was written over");
  fs.writeFileSync(file, JSON.stringify([PEER]));
  await again();
  if (!(await until(async () => (await forgetButton().count()) === 1))) throw new Error("the machine is not listed once the file reads again");
});
await check("what could not be removed with a forgotten machine is said", async () => {
  await page.route(`**/api/machine/peers/${PEER.fleet_id}`, route => route.fulfill(json({ forgotten: PEER, told: { told: "yes" }, tunnel: null, visiting_kept: ["visiting-f1-amber: it would not stop"] })));
  await forgetButton().click();
  await page.locator(`#fleetset button[data-fsforgetgo="${PEER.fleet_id}"]`).click();
  const words = "Forgot m3-max, and told it: it no longer lists this machine. Not everything it had here was removed: visiting-f1-amber: it would not stop.";
  if (!(await until(async () => (await text("#fsforgetsaid")) === words))) throw new Error(`the page said ${JSON.stringify(await text("#fsforgetsaid"))}`);
  await page.unroute(`**/api/machine/peers/${PEER.fleet_id}`);
  fs.writeFileSync(path.join(machineDir, "peers.json"), "[]");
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

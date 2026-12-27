// First run at /next (SKEIN-1606, screen 9), in the browser, against a real server and a fake
// GitHub.
//
// The server is real and so is every route the walk writes through: the machine is named with
// `POST /api/fleet/machine` (SKEIN-1714), the identity is made with
// `POST /api/fleet/identities`, the App is put under it with `POST /api/fleet/identities/<id>/app`,
// and "is the App installed" is the server's own `GET /api/github/repos?identity=`, which signs a
// JWT with a real key made here and asks GitHub `GET /app/installations`. GitHub is a stub on
// loopback named by `$SKEIN_GITHUB_API`; nothing here reaches github.com. Two readings are taken
// over in the browser, each because the real one would need what a test must not do: who is
// signed in (`/api/health`'s `logins`, which a real agent login writes) and making a box
// (`POST /api/boxes/<box>/create`, which starts a sandbox).
//
// What each check fails on, when broken:
// - `frAfterBoxes` not opening the walk: "a fleet with no box opens on the walk, at the machine".
// - the machine step not posting, or the server not keeping the name beside the fleet id: "the
//   machine is named, and the name is kept beside the fleet's id".
// - Fleet not reading or giving the name: "Fleet shows the machine's name and renames it".
// - the sign-in button not opening the login route: "signing in opens the login terminal".
// - `firstRunIdentityBody` or the identity POST: "the identity is made with who it commits as".
// - `frSchedule` not asking again after an answer: "the open GitHub step keeps asking whether the App
//   is installed".
// - `frSchedule` not asking again, or "installed" read from the repositories the App lists rather
//   than from its installations (this App's one installation is given no repository, SKEIN-1606):
//   "the GitHub step moves on by itself when the App is installed".
// - the install link being the owner's own list of Apps, or the server not asking GitHub for the
//   name of an App whose id was typed into config.json (SKEIN-1709): "the App this machine has is
//   offered, and put under the identity".
// - `frSchedule` asking from any other place: "nothing asks GitHub while the walk is not on screen".
// - the walk not derived from the server: "a reload carries on from where it was".
// - `firstRunNoRepos` or its drawing (screen 15): "with set-up done and no repo, the page offers a
//   GitHub repo or one only on this machine", and the two checks after it.
//
//   node tests/ui/next-firstrun.mjs
import { chromium } from "playwright";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "f".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-next-firstrun-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
// An App this machine is set up with: an id and a real key, so the server can sign what it sends
// the stub. No identity yet: the walk makes the first.
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ github_app_id: "123" }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
execFileSync("openssl", ["genrsa", "-out", path.join(home, "private", "github-app.pem"), "2048"], { stdio: "ignore" });
fs.writeFileSync(path.join(home, "identities.json"), JSON.stringify({ identities: [] }));
fs.writeFileSync(path.join(home, "repos.json"), "[]");
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
// Owned by this fleet under the sandbox's hostname, as an install leaves it: bootstrap.sh adopts the
// volume before the cockpit is ever opened, so the name is asked after the first claim. Written in
// the claim's own form (src/fence.rs): the fleet's id, and the volume's claim of epoch 1.
fs.mkdirSync(path.join(fleet, ".skein"), { recursive: true });
fs.writeFileSync(path.join(fleet, ".skein", "fleet-id"), "fleet-firstrun\n");
fs.mkdirSync(path.join(home, "fleet-owner.d"));
fs.symlinkSync("v1:fleet-firstrun:sbx-host", path.join(home, "fleet-owner.d", "1"));
fs.writeFileSync(path.join(home, "fleet-owner"), JSON.stringify({ fleet_id: "fleet-firstrun", epoch: 1, machine: "sbx-host" }));

// ---------- GitHub ----------
// Installed nowhere until `gh.installed` is set, the way an App is before the owner installs it, and
// then on one account that has given it no repository yet, so the installation lists nothing.
const gh = { installed: false, asked: [] };
const github = http.createServer((req, res) => {
  const p = req.url.split("?")[0];
  gh.asked.push(`${req.method} ${p}`);
  const send = (status, body) => { res.writeHead(status, { "content-type": "application/json" }); res.end(JSON.stringify(body)); };
  // The App as GitHub names it, owned by an organisation: the case the owner's own list of Apps
  // does not show (SKEIN-1709). This machine's App id was typed into config.json, so skein has no
  // name for it until it asks here.
  if (req.method === "GET" && p === "/app")
    return send(200, { id: 123, slug: "skein-fixture-app", name: "skein fixture app", owner: { login: "acme", type: "Organization" } });
  if (req.method === "GET" && p === "/app/installations")
    return send(200, gh.installed ? [{ id: 7, account: { login: "octo" } }] : []);
  if (req.method === "POST" && p === "/app/installations/7/access_tokens")
    return send(201, { token: "ghs_fixture_not_a_real_credential", expires_at: "2099-01-01T00:00:00Z" });
  if (req.method === "GET" && p === "/installation/repositories")
    return send(200, { total_count: 0, repositories: [] });
  send(404, { message: "Not Found" });
});
await new Promise(r => github.listen(0, "127.0.0.1", r));
const installAsks = () => gh.asked.filter(a => a === "GET /app/installations").length;

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_GITHUB_API: `http://127.0.0.1:${github.address().port}`,
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
// The real health report, with who is signed in taken over: a real login is an agent's own.
const view = { signedIn: false, boxes: [], made: [] };
await page.route("**/api/health", async route => {
  const r = await route.fetch();
  const body = await r.json();
  route.fulfill({ response: r, json: { ...body, logins: view.signedIn ? ["claude"] : [] } });
});
await page.route("**/api/boxes", route => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(view.boxes) }));
await page.route("**/api/boxes/*/create", async route => {
  view.made.push({ url: route.request().url(), body: route.request().postDataJSON() });
  view.boxes = [{ name: "hello-main", repo: "hello", state: "starting", branch: "main", dir: "" }];
  route.fulfill({ status: 202, contentType: "application/json", body: JSON.stringify({ id: "act-1" }) });
});

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const stepState = async key => (await page.locator(`#setup [data-step="${key}"]`).getAttribute("class").catch(() => "")) || "";
const stepIs = async (key, state) => (await stepState(key)).split(/\s+/).includes(state);
const note = key => page.locator(`#setup [data-step="${key}"] .frnote`).innerText();
const visible = async sel => (await page.locator(sel).count()) > 0 && page.locator(sel).first().isVisible();

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

await check("a fleet with no box opens on the walk, at the machine", async () => {
  if (!(await until(() => visible("#place-setup.on")))) throw new Error("the page did not open on the walk");
  if (!(await until(() => stepIs("machine", "now")))) throw new Error(`the machine step is ${await stepState("machine")}`);
  for (const k of ["signin", "identity", "access", "repo", "box"]) if (!(await stepIs(k, "todo"))) throw new Error(`${k} is ${await stepState(k)}`);
  const head = await page.locator("#frhead").innerText();
  if (!head.startsWith("0 of 6 done")) throw new Error(`the head reads ${head}`);
  if (!(await visible("#nav-setup"))) throw new Error("the rail has no way back to the walk");
  // Information, never a question: the warden is optional (docs/decisions/warden-audits-and-observes.md).
  const side = (await page.locator("#setup .frside").innerText()).toLowerCase();
  if (/start the warden|warden or|choose/.test(side)) throw new Error(`the checks ask about the warden: ${side}`);
  // And it is said, in the server's own sentence: `/api/health`'s `warden.detail`, passed through
  // as the server sent it. Fails on the field renamed on either side, which leaves no line at all.
  const health = await page.evaluate(() => fetch("/api/health").then(r => r.json()));
  const said = health.warden && health.warden.detail;
  if (!said) throw new Error(`the health report carries no warden sentence: ${JSON.stringify(health.warden)}`);
  const want = `host warden, optional: ${said.toLowerCase()}`;
  const sideNow = async () => (await page.locator("#setup .frside").innerText()).toLowerCase().replace(/\s+/g, " ");
  if (!(await until(async () => (await sideNow()).includes(want.replace(/\s+/g, " "))))) {
    throw new Error(`the checks do not say the warden's sentence ${JSON.stringify(said)}: ${await sideNow()}`);
  }
});

// SKEIN-2140. What would make this fail: Memory, which is a repo's page, offered with no repo: the
// press opened the Inbox and said nothing.
await check("with no repo the rail offers no Memory", async () => {
  if (await visible("#nav-memories")) throw new Error("Memory is offered");
});

// SKEIN-2149. What would make this fail: "Or" as the palette's first heading, after nothing.
await check("with no repo, a new box's palette offers adding one under no heading", async () => {
  await page.evaluate(() => openPalette("new-box"));
  const said = await page.locator("#pal-list").innerText();
  await page.evaluate(() => closePalette());
  if (said.trim() !== "Add a repo…") throw new Error(`it lists ${JSON.stringify(said)}`);
});

const machineFile = path.join(fleet, ".skein", "machine-name");
const ownerMachine = () => { try { return JSON.parse(fs.readFileSync(path.join(home, "fleet-owner"), "utf8")).machine; } catch { return null; } };

await check("the machine is named, and the name is kept beside the fleet's id", async () => {
  const adopted = ownerMachine();
  if (adopted !== "sbx-host") throw new Error(`the fixture's owner record says ${adopted}`);
  await page.locator("#frmachine").fill("Mac Studio");
  await page.locator('#setup [data-fr="machine"]').click();
  const refused = await page.locator('#setup [data-said="machine"]').innerText();
  if (!/no spaces/.test(refused)) throw new Error(`a name with a space was not refused: ${refused}`);
  if ((await page.locator("#frmachine").inputValue()) !== "Mac Studio") throw new Error("the refusal wiped what was typed");
  if (fs.existsSync(machineFile)) throw new Error("a refused name was stored");
  // Enter is the step's button. What would make this fail: the field taking the key for nothing.
  await page.locator("#frmachine").fill("mac-studio");
  await page.locator("#frmachine").press("Enter");
  if (!(await until(() => stepIs("machine", "done")))) throw new Error(`the machine step is ${await stepState("machine")}`);
  if (!(await note("machine")).includes("Called mac-studio")) throw new Error(`it says ${await note("machine")}`);
  const kept = fs.readFileSync(machineFile, "utf8").trim();
  if (kept !== "mac-studio") throw new Error(`the fleet keeps ${JSON.stringify(kept)}`);
  // What another machine's take-over page reads: the owner record, claimed again under the name.
  if (ownerMachine() !== "mac-studio") throw new Error(`the owner record says ${ownerMachine()} (was ${adopted})`);
  if (!(await stepIs("signin", "now"))) throw new Error(`sign-in is ${await stepState("signin")}`);
});

await check("signing in opens the login terminal on the login route", async () => {
  await page.evaluate(() => {
    window.__realWS = window.__realWS || window.WebSocket;
    window.__asked = [];
    window.WebSocket = class { constructor(url) { window.__asked.push(url); this.readyState = 0; } send() {} close() { this.readyState = 3; } };
  });
  // Closed without signing in: the step stays, and says so. What would make this fail: the walk
  // drawn again after a sign-in that did not take as though nothing had been tried.
  await page.locator('#setup [data-fr="signin"]').click();
  await page.locator("#loginterm-close").click();
  const saidNo = page.locator('#setup [data-said="signin"]');
  if (!(await until(async () => (await saidNo.count()) === 1))) throw new Error("a sign-in that did not take says nothing");
  if (!/claude is still not signed in\. Try again with Sign in to claude/.test(await saidNo.innerText())) throw new Error(`it says ${await saidNo.innerText()}`);
  await page.evaluate(() => { window.__asked = []; });
  await page.locator('#setup [data-fr="signin"]').click();
  if (await saidNo.count()) throw new Error("the last try's word stands while the next is made");
  const asked = await page.evaluate(() => window.__asked.slice());
  if (asked.length !== 1 || !/\/api\/login\/claude\/terminal(\?|$)/.test(asked[0])) throw new Error(`it asked for ${JSON.stringify(asked)}`);
  if (!(await visible("#loginterm"))) throw new Error("no login terminal is on screen");
  // Signed in while it was open: closing it reads health again and the walk moves on.
  view.signedIn = true;
  await page.locator("#loginterm-close").click();
  await page.evaluate(() => { window.WebSocket = window.__realWS; });
  if (await visible("#loginterm")) throw new Error("the login terminal did not close");
  if (!(await until(() => stepIs("signin", "done")))) throw new Error(`sign-in is ${await stepState("signin")} after signing in`);
  if (!(await stepIs("identity", "now"))) throw new Error(`the identity step is ${await stepState("identity")}`);
});

await check("the identity is made with who it commits as", async () => {
  await page.locator("#frcommit").fill("Ada");
  await page.locator('#setup [data-fr="identity"]').click();
  const refused = await page.locator('#setup [data-said="identity"]').innerText();
  if (!/Your Name <you@example.com>/.test(refused)) throw new Error(`a committer with no address was not refused: ${refused}`);
  if ((await page.locator("#frcommit").inputValue()) !== "Ada") throw new Error("the refusal wiped what was typed");
  await page.locator("#frcommit").fill("Ada Lovelace <ada@example.com>");
  await page.locator('#setup [data-fr="identity"]').click();
  if (!(await until(() => stepIs("identity", "done")))) throw new Error(`the identity step is ${await stepState("identity")}`);
  const ids = JSON.parse(fs.readFileSync(path.join(home, "identities.json"), "utf8")).identities;
  if (ids.length !== 1 || ids[0].name !== "personal" || ids[0].commit_name !== "Ada Lovelace" || ids[0].commit_email !== "ada@example.com")
    throw new Error(`the server holds ${JSON.stringify(ids)}`);
  if (!(await stepIs("access", "now"))) throw new Error(`the GitHub step is ${await stepState("access")}`);
});

// SKEIN-2127. What would make these fail: the page opened with the identity folded or with no form
// under it, or the form lost when the page's first read lands.
const formAt = () => page.evaluate(() => { const e = document.activeElement; return `${NX.place}/${NX.setting} ${e?.closest(".idopen")?.dataset.open || ""} ${e?.id || ""}`; });
const backToSteps = async () => { await page.locator("#nav-setup").click(); if (!(await until(() => stepIs("access", "now")))) throw new Error("the GitHub step is not open again"); };
await check("Add a token opens the identity with the token's form", async () => {
  const id = JSON.parse(fs.readFileSync(path.join(home, "identities.json"), "utf8")).identities[0].id;
  await page.locator('#setup [data-fr="token"]').click();
  try {
    if (!(await until(async () => (await formAt()) === `settings/identities ${id} idslabel`))) throw new Error(`it opened ${await formAt()}`);
  } finally { await backToSteps(); }
});
await check("Set up a GitHub App opens the identity with the App's form", async () => {
  const id = JSON.parse(fs.readFileSync(path.join(home, "identities.json"), "utf8")).identities[0].id;
  const none = async route => { const r = await route.fetch(); return route.fulfill({ response: r, json: { ...(await r.json()), app_id: "" } }); };
  await page.route("**/api/fleet/git-grants", none);
  try {
    await page.evaluate(() => loadFirstRun());
    await page.locator('#setup [data-fr="appsetup"]').click();
    if (!(await until(async () => (await formAt()) === `settings/identities ${id} idsappid`))) throw new Error(`it opened ${await formAt()}`);
  } finally {
    await page.unroute("**/api/fleet/git-grants", none);
    await backToSteps();
  }
});

await check("the App this machine has is offered, and put under the identity", async () => {
  const offer = page.locator('#setup [data-fr="useapp"]');
  if (!(await offer.innerText()).includes("Use it for personal")) throw new Error(`the offer reads ${await offer.innerText()}`);
  await offer.click();
  if (!(await until(() => visible('#setup [data-fr="install"]')))) throw new Error("no install link after the App was put under the identity");
  const ids = JSON.parse(fs.readFileSync(path.join(home, "identities.json"), "utf8")).identities;
  if (!ids[0].credentials.some(c => c.id === "app")) throw new Error(`the identity holds ${JSON.stringify(ids[0].credentials)}`);
  const link = page.locator('#setup [data-fr="install"]');
  if ((await link.getAttribute("href")) !== "https://github.com/apps/skein-fixture-app/installations/new" || (await link.getAttribute("target")) !== "_blank")
    throw new Error(`the install link is ${await link.getAttribute("href")} in ${await link.getAttribute("target")}`);
  const kept = JSON.parse(fs.readFileSync(path.join(home, "config.json"), "utf8"));
  if (kept.github_app_id !== "123" || kept.github_app_slug !== "skein-fixture-app")
    throw new Error(`config.json holds App ${JSON.stringify(kept.github_app_id)} named ${JSON.stringify(kept.github_app_slug)}`);
  if (!(await stepIs("access", "now"))) throw new Error("the GitHub step ticked before the App was installed anywhere");
});

await check("the open GitHub step keeps asking whether the App is installed", async () => {
  // Two more, however long a busy machine takes over them: the second is asked only by a page that
  // goes on asking. The limit is what a page that has stopped is given up on after.
  const before = installAsks();
  if (!(await until(() => installAsks() >= before + 2, 120000))) throw new Error(`the page stopped asking GitHub: ${installAsks() - before} more times in two minutes`);
  if (!(await stepIs("access", "now"))) throw new Error("the step ticked with nothing installed");
});

await check("nothing asks GitHub while the walk is not on screen", async () => {
  await page.locator("#nav-fleet").click();
  await page.waitForTimeout(500);
  const before = installAsks();
  await page.waitForTimeout(9000);
  if (installAsks() !== before) throw new Error(`GitHub was asked ${installAsks() - before} times from the Fleet page`);
});

await check("Fleet shows the machine's name and renames it", async () => {
  const shown = () => page.locator("#fmname").innerText().catch(() => "");
  if (!(await until(async () => (await shown()) === "mac-studio"))) throw new Error(`Fleet names this machine ${JSON.stringify(await shown())}`);
  await page.locator('#fleetmachine [data-machine="edit"]').click();
  await page.locator("#fmedit").fill("mini 01");
  await page.locator('#fleetmachine [data-machine="save"]').click();
  const refused = await page.locator("#fleetmachine .fmsaid").innerText().catch(() => "");
  if (!/no spaces/.test(refused)) throw new Error(`a name with a space was not refused: ${refused}`);
  if ((await page.locator("#fmedit").inputValue()) !== "mini 01") throw new Error("the refusal wiped what was typed");
  await page.locator("#fmedit").fill("mini-01");
  await page.locator('#fleetmachine [data-machine="save"]').click();
  if (!(await until(async () => (await shown()) === "mini-01"))) throw new Error(`after the rename Fleet says ${JSON.stringify(await shown())}`);
  if (fs.readFileSync(machineFile, "utf8").trim() !== "mini-01") throw new Error("the rename was not kept");
  if (ownerMachine() !== "mini-01") throw new Error(`the owner record says ${ownerMachine()}`);
  await page.locator("#nav-setup").click();
  if (!(await until(() => stepIs("access", "now")))) throw new Error("back on the walk, the GitHub step is not open");
  if (!(await note("machine")).includes("Called mini-01")) throw new Error(`the walk says ${await note("machine")}`);
});

await check("a reload carries on from where it was", async () => {
  await page.reload({ waitUntil: "domcontentloaded" });
  if (!(await until(() => stepIs("access", "now")))) throw new Error(`after a reload the GitHub step is ${await stepState("access")}`);
  for (const k of ["machine", "signin", "identity"]) if (!(await stepIs(k, "done"))) throw new Error(`${k} is ${await stepState(k)} after a reload`);
  if (!(await page.locator("#frhead").innerText()).startsWith("3 of 6 done")) throw new Error(`the head reads ${await page.locator("#frhead").innerText()}`);
});

await check("the GitHub step moves on by itself when the App is installed", async () => {
  gh.installed = true;
  // With every step before the repo done the walk gives way to screen 15, so the steps are read from
  // the walk the page holds rather than from its rows.
  const walkStep = key => page.evaluate(k => frWalk().steps.find(s => s.key === k), key);
  if (!(await until(async () => (await walkStep("access")).state === "done", 15000))) throw new Error(`the GitHub step is ${(await walkStep("access")).state} 15 s after the App was installed`);
  if (!(await walkStep("access")).note.includes("installed on octo")) throw new Error(`it says ${(await walkStep("access")).note}`);
  if ((await walkStep("repo")).state !== "now") throw new Error(`the repo step is ${(await walkStep("repo")).state}`);
  // And it stops asking once it has its answer.
  await page.waitForTimeout(500);
  const before = installAsks();
  await page.waitForTimeout(9000);
  if (installAsks() !== before) throw new Error(`GitHub was asked ${installAsks() - before} more times after the step was done`);
});

// Screen 15 (SKEIN-1985). What would make these fail: the walk drawn rather than the two choices once
// every step before the repo is done, the rail not saying where repos go, a tab strip with tabs, a
// choice opening the add dialog on the wrong way to add, or Add an identity going anywhere but the
// identities page.
await check("with set-up done and no repo, the page offers a GitHub repo or one only on this machine", async () => {
  if (!(await until(async () => (await page.locator("#setup h1").innerText()) === "Add your first repo"))) {
    throw new Error(`the page is headed ${await page.locator("#setup h1").innerText()}`);
  }
  const choices = await page.locator("#setup .frrepochoice b").allInnerTexts();
  if (JSON.stringify(choices) !== JSON.stringify(["A GitHub repo", "Only on this machine"])) throw new Error(`the choices: ${JSON.stringify(choices)}`);
  if (!(await page.locator("#frhead").innerText()).includes('"personal"')) throw new Error(`the head reads ${await page.locator("#frhead").innerText()}`);
  const rail = await page.locator("#railempty").innerText().catch(() => "");
  if (rail !== "No repos yet. Each repo you add is listed here with its boxes.") throw new Error(`the rail says ${JSON.stringify(rail)}`);
  if (await page.locator("#tabs .tab").count()) throw new Error("the tab strip has tabs");
});

await check("each choice opens the add dialog on its own way to add a repo", async () => {
  for (const [act, mode] of [["repo-github", "github"], ["repo-local", "local"]]) {
    await page.locator(`#setup [data-fr="${act}"]`).click();
    if (!(await until(() => visible(".arcard")))) throw new Error(`${act}: no add dialog`);
    const on = await page.evaluate(() => AR.mode);
    await page.evaluate(() => closeAddRepo());
    if (on !== mode) throw new Error(`${act} opened the dialog on ${on}`);
  }
});

await check("Add an identity opens the GitHub identities page with its form", async () => {
  await page.locator('#setup [data-fr="addidentity"]').click();
  if (!(await until(() => page.evaluate(() => NX.place === "settings" && NX.setting === "identities")))) {
    throw new Error(`it went to ${await page.evaluate(() => `${NX.place}/${NX.setting}`)}`);
  }
  if (!(await until(async () => (await formAt()).endsWith(" idsname")))) throw new Error(`it opened ${await formAt()}`);
  await page.evaluate(() => go("setup"));
  await page.locator('#setup [data-fr="repo-github"]').waitFor();
});

await check("once a repo is added, the walk carries on at the first box", async () => {
  // A repo added: the walk reads it from the server, like every other step.
  fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{ id: "hello", source: "https://github.com/octo/hello.git",
    identity: "personal", work: path.join(root, "work", "hello"), store: path.join(root, "store", "hello"),
    check: "", plane_project: "", sync_connection: "", review_queue: false }]));
  // The list the server serves is kept for a second, so it is asked again until it shows.
  if (!(await until(async () => { await page.evaluate(() => loadRepos()); return stepIs("repo", "done"); })))
    throw new Error(`the repo step is ${await stepState("repo")}`);
  if (!(await stepIs("box", "now"))) throw new Error(`the box step is ${await stepState("box")}`);
  if (await page.locator("#railempty").count()) throw new Error("the rail still says there are no repos");
});

await check("the box step starts a box on the repo, and the walk ends", async () => {
  const start = page.locator('#setup [data-fr="box"]');
  if (!(await start.innerText()).includes("Start a box on hello")) throw new Error(`it reads ${await start.innerText()}`);
  await start.click();
  if (!(await until(() => view.made.length === 1))) throw new Error("no box was asked for");
  if (view.made[0].body.repo !== "hello") throw new Error(`it asked for ${JSON.stringify(view.made[0])}`);
  // SKEIN-2084: not ticked while the box is starting, nor when its start failed; each names the box,
  // and opening it is what is offered.
  const note = () => page.locator('#setup .frstep[data-step="box"] .frnote').innerText();
  for (const [state, says] of [["starting", "hello-main is starting."], ["failed", "hello-main did not start."]]) {
    view.boxes = [{ ...view.boxes[0], state }];
    await page.evaluate(() => loadBoxes());
    if (!(await until(async () => (await note()).startsWith(says)))) throw new Error(`with the box ${state} the step says ${await note()}`);
    if (!(await stepIs("box", "now"))) throw new Error(`with the box ${state} the step is ${await stepState("box")}`);
    if (await page.locator('#setup [data-fr="box"]').count()) throw new Error(`with the box ${state} another box is offered`);
    if (!(await visible('#setup [data-fr="open"][data-box="hello-main"]'))) throw new Error(`with the box ${state} there is no way to open it`);
  }
  view.boxes = [{ ...view.boxes[0], state: "working", dir: "/boxes/hello-main/tree" }];
  await page.evaluate(() => loadBoxes());
  if (!(await until(() => stepIs("box", "done")))) throw new Error(`the box step is ${await stepState("box")}`);
  if (!(await page.locator("#frhead").innerText()).startsWith("All done")) throw new Error(`the head reads ${await page.locator("#frhead").innerText()}`);
  if (!(await visible('#setup [data-fr="open"]'))) throw new Error("no way to open the box");
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-firstrun-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await closeBrowser(browser);
github.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

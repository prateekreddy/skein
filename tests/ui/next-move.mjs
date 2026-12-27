// Move to another machine in the cockpit (SKEIN-1750, `docs/designs/move-a-repo.md` screen 13), in a real
// browser against two real `skein-server`s: the machine a repo leaves and the one it reaches.
//
// Real: the move plan's sizes, the move by file (`skein send-repo --seal`, run by the source's
// server), the sealed file downloaded, Cancel, and the import on the other machine
// (`skein receive-repo` with the passphrase), each asserted against the servers' own records and
// files. The two homes share one fleet root path, as two machines must, and the repo moved has no
// boxes, so the shared path holds nothing of either. Faked in the BROWSER: the source's paired
// machines (pairing two servers is tests/server/pair.rs's) and its box list, so a box of the repo
// reads as mid-turn, and the answers of a move to a paired machine (two servers paired and moving
// a repo between them is tests/server/movestream.rs's: one fleet root here means one fleet id).
// What is under test is what the PAGE asks, in what order, and what it shows.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - `moveTargets` offering a machine whose Holds repos and boxes is off: "the To list offers each
//   paired machine, and one that holds no repos is greyed with why".
// - `moveGoes` ticking the caches: "What goes lists each part with its size, …".
// - repo-move.js posting a paired machine's move to move-to-file, or not saying the refusal the
//   server answered: "a paired machine is moved to with Move, its refusal said …".
// - `moveSteps` reading `check` as not begun: "… and its steps tick as the move to it goes".
// - repo-move.js's wait starting the move whatever the box list says (`repoMoveWaitTick` without
//   its `moveInFlight` test): "with an agent mid-turn, Wait for the agents is first …".
// - `repoMoveWaitTick` without its passphrase test: the same check, at "the dialog says".
// - repo.js without its two `repoMoveRestartedRow` calls: "after a restart during a move, …".
// - `api_move_file` serving any file: not broken here; the download check reads the sealed header.
// - `api_move_cancel` not unarchiving (the `set_archived` call removed): "Cancel before the file is
//   whole …".
// - `receive_repo_file` saying age's own words for a wrong passphrase: "on the other machine, …".
// - the stub of the repo pages' kinds read removed (SKEIN-1858): "nothing the pages asked for made a
//   server clone a repository".
//
//   node tests/ui/next-move.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { noCloneAsked, refuseClones } from "./harness/refusing-git.mjs";

const API_TOKEN = "d".repeat(64);
const PASS = "correct horse battery";

const root = freshFixture(fixtureRoot(), "skein-next-move-ui");
const fleet = path.join(root, "fleet");
fs.mkdirSync(fleet, { recursive: true });
const bin = path.join(root, "bin");
fs.mkdirSync(bin);
// Both servers run this `git`, which refuses a clone and writes it down; the last check says none
// was asked for (SKEIN-1858).
const clones = refuseClones(bin, root);

// Two homes: `from` holds web (to move by file) and spare (to move and cancel); `to` holds none.
const homes = { from: path.join(root, "from"), to: path.join(root, "to") };
for (const [which, home] of Object.entries(homes)) {
  fs.mkdirSync(path.join(home, "places"), { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: `skein-next-move-${which}` }));
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
}
const row = id => ({
  id, source: `https://github.com/acme/${id}.git`, store: path.join(homes.from, "repos", id, "store", "data"),
  check: "", plane_project: "", sync_connection: "", review_queue: false,
});
fs.writeFileSync(path.join(homes.from, "repos.json"), JSON.stringify([row("web"), row("spare")]));
fs.writeFileSync(path.join(homes.to, "repos.json"), "[]");
for (const [file, text] of [
  [path.join(homes.from, "repos", "web", "store", "data", "notes.md"), "x".repeat(3000)],
  [path.join(homes.from, "repos", "web", "store", "cache", "pip", "blob"), "c".repeat(5000)],
  [path.join(homes.from, "rules", "web.jsonl"), "{\"rule\":\"web-wide\"}\n"],
  [path.join(homes.from, "repos", "spare", "store", "data", "notes.md"), "spare\n"],
  // Large enough that packing and sealing it takes long enough to cancel partway.
  [path.join(homes.from, "repos", "spare", "store", "data", "big.bin"), "b".repeat(64 << 20)],
]) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
}

const { check, report } = ledger();
const env = home => ({
  SKEIN_HOME: home,
  SKEIN_FLEET_ROOT: fleet,
  SKEIN_ATTACH_CMD: "exec cat",
  SKEIN_SHELL_CMD: "exec cat",
  PATH: `${bin}:${process.env.PATH}`,
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_NOSYSTEM: "1",
});
const doors = { from: await openDoor(), to: await openDoor() };
const logs = {};
for (const which of ["from", "to"]) {
  logs[which] = (await startServer({ door: doors[which], token: API_TOKEN, env: env(homes[which]) })).log;
}

const browser = await chromium.launch();
// A context each: both servers are on 127.0.0.1, and a cookie is the host's, not the port's.
const open = async which => {
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, acceptDownloads: true });
  const page = await ctx.newPage();
  page.setDefaultTimeout(6000);
  page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
  // **A repo page's kinds are answered here, so neither server mirrors a repo** (SKEIN-1858).
  // `GET /api/repos/<id>/kinds` reads the repo's mirror and makes it first if there is none, which
  // is a `git clone --mirror` of the record's `source`, github.com here. The source's page opens
  // web's page three times (the rail, Move again, the dialog closed) and the other machine's once
  // (Open after the import), and each was a clone. Nothing here is about the kinds.
  await page.route("**/api/repos/*/kinds", r => r.fulfill({ json: { chosen: null, detected: [], unread: null, known: [] } }));
  return page;
};
const page = await open("from");
const json = (body, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });
const status = more => ({ fleet_id: "f", machine: "m", protocol: 1, arch: "aarch64", cores: 12, cores_free: 8, holds_repos: true, takes_jobs: true, ...more });
await page.route("**/api/machine/peers", route => route.fulfill(json({
  peers: [
    { fleet_id: "aa", name: "mac-studio", address: "10.0.0.2:7879", paired_at: 1, heard: { at: 1, ago: 5, status: status({ machine: "mac-studio" }) } },
    { fleet_id: "bb", name: "builder", address: "10.0.0.3:7879", paired_at: 1, heard: { at: 1, ago: 3, status: status({ machine: "builder", holds_repos: false }) } },
  ],
  forgotten_by: [], fresh_for: 30, protocol: 1,
})));
// A box of web the page reads as mid-turn until `webBusy` is cleared. The server has no such box,
// so the move's own stop finds nothing running.
let webBusy = true;
await page.route("**/api/boxes", async route => {
  if (route.request().method() !== "GET") return route.continue();
  const real = await (await route.fetch()).json();
  route.fulfill(json([...real, { name: "web-one", repo: "web", state: webBusy ? "working" : "idle", branch: "main" }]));
});
const movePosts = [];
page.on("request", r => {
  const p = new URL(r.url()).pathname;
  if (r.method() === "POST" && /\/api\/repos\/[^/]+\/move-(to-file|cancel)$/.test(p)) movePosts.push(p);
});
const dialogs = [];
page.on("dialog", d => { dialogs.push(`${d.type()}: ${d.message()}`); d.dismiss().catch(() => {}); });

const base = which => `http://127.0.0.1:${doors[which].port}`;
const until = async (f, ms = 8000, on = page) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await on.waitForTimeout(100); }
  return !!(await f());
};
const text = (sel, on = page) => on.locator(sel).innerText();
const visible = async (sel, on = page) => (await on.locator(sel).count()) > 0 && on.locator(sel).first().isVisible();
const record = (id, on = page) => on.evaluate(async i => (await (await fetch("/api/repos")).json()).find(x => x.id === i) || null, id);
const steps = () => page.locator("#mvsteps li").evaluateAll(els => els.map(e => e.classList.contains("done") ? "x" : e.classList.contains("now") ? ">" : "-").join(""));

// The routes this suite stubs, through the event stream the page draws them from (lift.mjs).
await streamFromRoutes(page);
await page.goto(`${base("from")}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("web"));

console.log("\nthe dialog");
await check("the To list offers each paired machine, and one that holds no repos is greyed with why", async () => {
  await page.locator('#railbody .rrepo[data-repo="web"] .rn').click();
  await page.locator("#rpmove").click();
  if (!(await until(() => visible('#rpmovebox [data-to="aa"]')))) throw new Error(`no machines listed: ${JSON.stringify(await text("#rpmovebox").catch(() => ""))}`);
  if (await page.locator('#rpmovebox input[value="aa"]').isDisabled()) throw new Error("mac-studio cannot be picked");
  if (!(await page.locator('#rpmovebox input[value="bb"]').isDisabled())) throw new Error("builder, which holds no repos, can be picked");
  const says = await text('#rpmovebox [data-to="bb"]');
  if (!says.includes("Takes jobs only. Turn on Holds repos and boxes there to move a repo to it.")) throw new Error(`builder says ${JSON.stringify(says)}`);
  if (!(await visible('#rpmovebox [data-to="file"]'))) throw new Error("no Save to a file to carry over");
});
await check("What goes lists each part with its size, the caches unticked, what never travels, and Docker not moved", async () => {
  if (!(await until(() => visible("#mvgoes")))) throw new Error("no What goes");
  // The shared folder's size is the server's own: it also makes a mirror there when it starts.
  if (!/\d+(\.\d)? (KB|MB)/.test(await text('#mvgoes [data-go="shared"]'))) throw new Error(`the shared folder reads ${JSON.stringify(await text('#mvgoes [data-go="shared"]'))}`);
  if (!(await text('#mvgoes [data-go="caches"]')).includes("5 KB")) throw new Error(`the caches read ${JSON.stringify(await text('#mvgoes [data-go="caches"]'))}`);
  if (await page.locator("#mvcaches").isChecked()) throw new Error("the download caches are ticked");
  if (!(await text('#mvgoes [data-go="caches"]')).includes("They rebuild by themselves; leaving them out is faster.")) throw new Error("the caches do not say why they are left out");
  if (!(await text("#mvnever")).startsWith("Never sent: tokens and logins.")) throw new Error(`it says ${JSON.stringify(await text("#mvnever"))}`);
  if (!(await text("#mvnotmoved")).startsWith("Docker containers and volumes of its boxes stay on this machine.")) throw new Error(`it says ${JSON.stringify(await text("#mvnotmoved"))}`);
  if (await steps() !== "-----" || (await page.locator("#mvsteps li").count()) !== 5) throw new Error(`the steps read ${await steps()}`);
});
// Broken by: the dialog not drawing `peers_unread`, which leaves "No machine is paired with this one".
await check("paired machines skein cannot read are said in the To list, never as none, and a file is still offered", async () => {
  const unread = { says: "skein cannot read which machines are paired with this one (parsing /x/peers.json: EOF)", fix: "make that file readable" };
  const answer = route => route.fulfill(json({ peers: null, peers_unread: unread, forgotten_by: [], fresh_for: 30, protocol: 1 }));
  const reopen = async () => {
    await page.keyboard.press("Escape");
    if (!(await until(async () => !(await visible("#rpmovebox"))))) throw new Error("the dialog did not close");
    await page.locator("#rpmove").click();
  };
  await page.route("**/api/machine/peers", answer);
  // Taken back, and the dialog read afresh, however this ends: the checks after it need the machines.
  try {
    await reopen();
    if (!(await until(() => visible("#mvpeersunread")))) throw new Error(`the To list does not say it: ${JSON.stringify(await text("#rpmovebox").catch(() => ""))}`);
    const says = await text("#mvpeersunread");
    if (says !== "Skein cannot read which machines are paired with this one (parsing /x/peers.json: EOF). To mend it, make that file readable.") throw new Error(`it says ${JSON.stringify(says)}`);
    if ((await text("#rpmovebox")).includes("No machine is paired")) throw new Error("it still says no machine is paired");
    if (!(await visible('#rpmovebox [data-to="file"]'))) throw new Error("no Save to a file to carry over");
    // SKEIN-2163: with none paired, it names the page that pairs them.
    const none = route => route.fulfill(json({ peers: [], forgotten_by: [], fresh_for: 30, protocol: 1 }));
    await page.route("**/api/machine/peers", none);
    try {
      await reopen();
      if (!(await until(async () => (await text("#rpmovebox")).includes("No machine is paired")))) throw new Error("it does not say that none is paired");
      const named = /Pair one under Settings, (.+?)\./.exec(await text("#rpmovebox"))?.[1];
      if (named !== (await page.evaluate(() => document.querySelector('.setnav [data-setting="machines"]').textContent.trim()))) throw new Error(`it sends the person to ${JSON.stringify(named)}`);
    } finally { await page.unroute("**/api/machine/peers", none); }
  } finally {
    await page.unroute("**/api/machine/peers", answer);
    await reopen();
  }
  if (!(await until(() => visible('#rpmovebox [data-to="aa"]')))) throw new Error("the machines are not listed once the file reads again");
  if (await visible("#mvpeersunread")) throw new Error("it still says it once the file reads again");
});
await check("a paired machine is moved to with Move, its refusal said with nothing stopped, and its steps tick as the move to it goes", async () => {
  const asked = [];
  let stage = "";
  await page.route("**/api/repos/web/move-to-machine", async route => {
    asked.push(JSON.parse(route.request().postData() || "{}"));
    if (asked.length === 1) return route.fulfill({ status: 409, contentType: "text/plain", body: "mac-studio has 1.0 MB free and web needs about 3.0 MB, so it was not moved. Free room there, then move it again." });
    stage = "send";
    route.fulfill(json({ to: "mac-studio" }));
  });
  await page.route("**/api/repos/web/move-progress", route => route.fulfill(json(stage ? { stage, to: "mac-studio", file: "", said: stage === "done" ? "web is on mac-studio, checked and running there." : "", bytes: 4000, bytes_size: "4 KB", written: 1000, written_size: "1 KB", left: ["/boxes/web-one/tree/server.pem"] } : null)));
  await page.locator('#rpmovebox input[value="aa"]').check();
  if (!(await until(() => visible("#mvpeer")))) throw new Error("nothing is said for mac-studio");
  // web has an agent mid-turn, so Move now is the second button.
  await page.locator("#mvnow").click();
  if (!(await until(async () => (await text("#mvsaid")).includes("mac-studio has 1.0 MB free")))) throw new Error(`the refusal reads ${JSON.stringify(await text("#mvsaid"))}`);
  if (asked[0].machine !== "aa") throw new Error(`asked ${JSON.stringify(asked)}`);
  if (movePosts.length) throw new Error(`a move by file was asked: ${movePosts}`);
  if ((await record("web")).archived) throw new Error("a refused move stopped web");
  await page.locator("#mvnow").click();
  if (!(await until(() => visible("#mvwritten")))) throw new Error(`no stream is shown: ${JSON.stringify(await text("#rpmovebox"))}`);
  if (!(await text("#mvwritten")).includes("Sent so far: 1 KB of 4 KB")) throw new Error(`it reads ${JSON.stringify(await text("#mvwritten"))}`);
  if (await steps() !== "x>---") throw new Error(`sending, the steps read ${await steps()}`);
  stage = "check";
  if (!(await until(async () => await steps() === "xx>--"))) throw new Error(`checking, the steps read ${await steps()}`);
  // Until mac-studio has answered, the move can be called off (SKEIN-2104).
  if (!(await visible("#mvcancel"))) throw new Error("no Cancel while mac-studio checks the copy");
  if (!(await text("#mvrunning")).includes("Cancel brings web back here")) throw new Error(`checking, it reads ${JSON.stringify(await text("#mvrunning"))}`);
  stage = "start";
  if (!(await until(async () => await steps() === "xxx>-"))) throw new Error(`starting, the steps read ${await steps()}`);
  if (await page.locator("#mvcancel").count()) throw new Error("Cancel is offered once mac-studio has answered");
  stage = "done";
  if (!(await until(() => visible("#mvdone")))) throw new Error("the move did not end");
  if (await steps() !== "xxxxx") throw new Error(`done, the steps read ${await steps()}`);
  if (!(await text("#mvdone")).startsWith("web is on mac-studio")) throw new Error(`it says ${JSON.stringify(await text("#mvdone"))}`);
  // Broken by: repoMoveLeftHtml not drawn where a move ended (SKEIN-2159).
  if (!(await text("#mvleft").catch(() => "")).includes("/boxes/web-one/tree/server.pem")) throw new Error(`what did not go is not named: ${JSON.stringify(await text("#rpmovebox"))}`);
  await page.unroute("**/api/repos/web/move-to-machine");
  await page.unroute("**/api/repos/web/move-progress");
  // Back to the dialog as it opens, for the move by file below.
  await page.locator('#rpmovebox [data-mvd="close"]').first().click();
  await page.locator("#rpmove").click();
  if (!(await until(() => visible('#rpmovebox [data-to="file"]')))) throw new Error("the dialog did not open again");
});

console.log("\nby file");
let file = "";
await check("with an agent mid-turn, Wait for the agents is first and Move now second, and the wait starts the move only once it finishes", async () => {
  await page.locator('#rpmovebox input[value="file"]').check();
  await page.locator("#mvpass").fill(PASS);
  await page.locator("#mvagain").fill(PASS.slice(0, -1));
  if (!(await text("#mvpasssays")).includes("differ")) throw new Error(`a mistyped passphrase says ${JSON.stringify(await text("#mvpasssays"))}`);
  await page.locator("#mvagain").fill(PASS);
  // Beside the command it offers, what doing neither costs (SKEIN-1839).
  if (await text("#mvifnot") !== "If you do not move it, nothing is stopped and web stays on this machine as it is.") throw new Error(`declining says ${JSON.stringify(await text("#mvifnot"))}`);
  if (!(await text("#mvflight")).startsWith("1 agent is mid-turn (web-one). They are stopped at step 1.")) throw new Error(`the warning is ${JSON.stringify(await text("#mvflight"))}`);
  const order = await page.locator("#rpmovebox .rpcfoot button").evaluateAll(els => els.map(e => `${e.id || e.dataset.mvd}${e.classList.contains("primary") ? "*" : ""}`));
  if (JSON.stringify(order) !== JSON.stringify(["close", "mvnow", "mvwait*"])) throw new Error(`the buttons are ${order}`);
  // The passphrase changed while it waits, and the agent done: the move does not start, and says so.
  await page.locator("#mvwait").click();
  if (!(await until(() => visible("#mvwaiting")))) throw new Error("no wait is said");
  await page.locator("#mvagain").fill(PASS.slice(0, -1));
  webBusy = false;
  if (!(await until(async () => (await text("#mvsaid")).startsWith("The agents have finished, and the move did not start: the passphrase is not ready.")))) {
    throw new Error(`with the passphrases apart and the agent done, the dialog says ${JSON.stringify(await text("#rpmovebox"))}`);
  }
  if (await visible("#mvwaiting") || movePosts.length) throw new Error("it still waits, or the move was sent");
  webBusy = true;
  // The dialog reads the boxes when it is drawn, so it is drawn again once the page has the change.
  if (!(await until(() => page.evaluate(() => { renderRepoMove(); return !!document.getElementById("mvflight"); })))) throw new Error("the agent is not said to be working again");
  await page.locator("#mvagain").fill(PASS);
  await page.locator("#mvwait").click();
  if (!(await until(() => visible("#mvwaiting")))) throw new Error("no wait is said");
  await page.waitForTimeout(2500);
  if (movePosts.length) throw new Error("the move started while the agent was mid-turn");
  if ((await record("web")).archived) throw new Error("web was stopped while waiting");
  webBusy = false;
  if (!(await until(async () => movePosts.length > 0, 15000))) throw new Error("the move did not start once the agent finished");
  if (!(await until(() => visible("#mvdone"), 60000))) throw new Error(`the move did not end: ${JSON.stringify(await text("#rpmovebox"))}`);
  if (await steps() !== "xx--x") throw new Error(`the steps read ${await steps()}`);
  file = await text("#mvfile");
  if (path.dirname(file) !== path.join(homes.from, "moves")) throw new Error(`the file is at ${file}`);
});
await check("the sealed file is offered to download, and nothing readable of the repo is left beside it", async () => {
  const head = await page.evaluate(async () => {
    const r = await fetch(document.getElementById("mvdownload").getAttribute("href"));
    return new TextDecoder().decode((await r.arrayBuffer()).slice(0, 22));
  });
  if (head !== "age-encryption.org/v1\n") throw new Error(`the download starts ${JSON.stringify(head)}`);
  const beside = fs.readdirSync(path.dirname(file));
  if (JSON.stringify(beside) !== JSON.stringify([path.basename(file)])) throw new Error(`beside it: ${beside}`);
  const rec = await record("web");
  if (!rec.archived || !rec.moving || rec.moving.to.file !== file) throw new Error(`the server has ${JSON.stringify(rec)}`);
});
await check("closed, the repo's page and the rail say it is moving by file, with the file to download again", async () => {
  await page.locator('#rpmovebox [data-mvd="close"]').first().click();
  if (!(await until(async () => (await text("#rpmvtitle").catch(() => "")).startsWith("Moving to the file")))) throw new Error(`the page reads ${JSON.stringify(await text("#repopage"))}`);
  if (!(await visible("#rpmovefile"))) throw new Error("no download on the page");
  if (!(await page.locator('#railbody [data-arepo="web"]').count())) await page.locator("#railbody [data-archived]").click();
  if (!(await until(async () => (await text('#railbody [data-arepo="web"] .bnote').catch(() => "")) === "moving by file"))) throw new Error(`the rail says ${JSON.stringify(await text("#railbody"))}`);
});
await check("after a restart during a move, the repo's page says what it waits for and opens its steps, and once it is called off says that", async () => {
  const waits = "mac-studio did not answer. Until then web runs on neither machine. Start mac-studio.";
  let more = { moving: { to: { machine: "mac-studio" }, at: "2026-12-11T10:00:00Z", stage: "send", restarted: true, said: waits }, moved_to: "mac-studio" };
  await page.route("**/api/repos", async route => {
    const real = await (await route.fetch()).json();
    route.fulfill(json(real.map(r => r.id === "web" ? { ...r, moving: undefined, moved_to: undefined, ...more } : r)));
  });
  await page.route("**/api/repos/web/move-progress", route => route.fulfill(json({ stage: "check", to: "mac-studio", file: "", said: waits, bytes: 4000, bytes_size: "4 KB", written: 0, written_size: "0 bytes" })));
  await page.evaluate(() => loadRepoPage("web"));
  if (!(await until(async () => (await text("#rpmvrestarted").catch(() => "")) === waits))) throw new Error(`the page reads ${JSON.stringify(await text("#repopage"))}`);
  await page.locator("#rpmoveshow").click();
  if (!(await until(async () => (await text("#mvrunning").catch(() => "")).includes(waits)))) throw new Error(`its steps read ${JSON.stringify(await text("#rpmovebox"))}`);
  if (!(await visible("#mvcancel"))) throw new Error("no Cancel while it waits");
  await page.locator('#rpmovebox [data-mvd="close"]').first().click();
  more = { archived: false, move_ended: { to: { machine: "mac-studio" }, said: "web runs here again.", restarted: true } };
  await page.evaluate(() => loadRepoPage("web"));
  if (!(await until(async () => (await text("#rpmvrestarted").catch(() => "")) === "web runs here again."))) throw new Error(`called off, the page reads ${JSON.stringify(await text("#repopage"))}`);
  if (await page.locator("#rpmoveshow").count()) throw new Error("the steps of a move called off are offered");
  await page.unroute("**/api/repos");
  await page.unroute("**/api/repos/web/move-progress");
  await page.evaluate(() => loadRepoPage("web"));
});
await check("Cancel before the file is whole stops the move, keeps no file and brings the repo back", async () => {
  // Cancelled once it is packing, which is after the command archived the repo for the move, so
  // what Cancel undoes is there to undo.
  const said = await page.evaluate(async () => {
    const r = await fetch("/api/repos/spare/move-to-file", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ passphrase: "correct horse battery" }) });
    let stage = "";
    for (const end = Date.now() + 20000; Date.now() < end && !["pack", "seal"].includes(stage);) {
      stage = ((await (await fetch("/api/repos/spare/move-progress")).json()) || {}).stage;
      if (["done", "failed"].includes(stage)) break;
      await new Promise(res => setTimeout(res, 20));
    }
    const c = await fetch("/api/repos/spare/move-cancel", { method: "POST" });
    return [r.status, stage, c.status];
  });
  if (said[0] !== 200 || !["pack", "seal"].includes(said[1]) || said[2] !== 200) throw new Error(`the routes answered ${said}`);
  let pr = null;
  if (!(await until(async () => { pr = await page.evaluate(async () => (await fetch("/api/repos/spare/move-progress")).json()); return pr && pr.stage === "cancelled"; }, 20000))) throw new Error(`the move reads ${JSON.stringify(pr)}`);
  if (!pr.said.startsWith("spare is back here, and no file was kept.")) throw new Error(`it says ${JSON.stringify(pr.said)}`);
  const rec = await record("spare");
  if (rec.archived || rec.moving) throw new Error(`the server has ${JSON.stringify(rec)}`);
  const left = fs.readdirSync(path.join(homes.from, "moves")).filter(n => n.includes("spare"));
  if (left.length) throw new Error(`left behind: ${left}`);
});

console.log("\non the other machine");
const other = await open("to");
await other.goto(`${base("to")}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
// SKEIN-2051.
await check("leaving Import a repo forgets the sent file and the passphrase typed for it, but not while it is being imported", async () => {
  const held = () => { try { return fs.readdirSync(path.join(homes.to, ".skein-import-files")).length; } catch { return 0; } };
  const page = key => other.locator(`.setnav [data-setting="${key}"]`).click();
  const send = async () => {
    await other.locator("#rifile").setInputFiles(file);
    if (!(await until(() => visible("#ripass", other), 8000, other))) throw new Error(`the file was not taken: ${JSON.stringify(await text("#risaid", other))}`);
    if (!held()) throw new Error("the server holds no sent file, so this proves nothing");
    await other.locator("#ripass").fill("half a passphrase");
  };
  const gone = async how => {
    if (!(await until(() => !held(), 8000, other))) throw new Error(`the sent file is still on the server after leaving by ${how}`);
    if (await other.locator("#ripass").count()) throw new Error(`the passphrase is still on the page after leaving by ${how}`);
  };
  await other.locator("#nav-settings").click();
  await page("import");
  await send();
  await page("keys");
  await gone("another of Settings' pages");
  await page("import");
  await send();
  await other.locator("#nav-inbox").click();
  await gone("another place");
  await other.locator("#nav-settings").click();
  if (await visible("#ripass", other)) throw new Error("coming back finds a file to import");
  await send();
  let go;
  const gate = new Promise(r => { go = r; });
  const deleted = [];
  const hold = async route => {
    if (route.request().method() === "DELETE") { deleted.push(route.request().url()); return route.continue(); }
    await gate;
    return route.fulfill({ status: 400, contentType: "text/plain", body: "That passphrase does not open this file. Nothing was imported." });
  };
  await other.route("**/api/repo-imports/*", hold);
  await other.locator("#rigo").click();
  if (!(await until(async () => (await text("#rigo", other)) === "Importing…", 8000, other))) throw new Error("the import did not start");
  await page("keys");
  await page("import");
  if (deleted.length || !held()) throw new Error("leaving during the import forgot the file");
  go();
  if (!(await until(async () => (await text("#risaid", other)).startsWith("That passphrase does not open"), 8000, other))) throw new Error(`it says ${JSON.stringify(await text("#risaid", other))}`);
  if ((await other.locator("#ripass").inputValue()) !== "half a passphrase") throw new Error("the passphrase did not stay");
  await other.unroute("**/api/repo-imports/*", hold);
  await page("keys");
  await gone("another page once it was answered");
});
await check("Settings, Import a repo takes the file, refuses a wrong passphrase in the design's words, and imports it with the right one", async () => {
  await other.locator("#nav-settings").click();
  await other.locator('.setnav [data-setting="import"]').click();
  if (!(await until(() => visible("#rifile", other), 8000, other))) throw new Error("no file field");
  if (!(await text("#riifnot", other)).startsWith("If you do not import it, nothing of the repo is on this machine")) throw new Error(`declining says ${JSON.stringify(await text("#riifnot", other))}`);
  await other.locator("#rifile").setInputFiles(file);
  if (!(await until(() => visible("#ripass", other), 8000, other))) throw new Error(`the file was not taken: ${JSON.stringify(await text("#risaid", other))}`);
  await other.locator("#ripass").fill("wrong horse battery");
  await other.locator("#rigo").click();
  if (!(await until(async () => (await text("#risaid", other)) === "That passphrase does not open this file. Nothing was imported.", 30000, other))) throw new Error(`a wrong passphrase says ${JSON.stringify(await text("#risaid", other))}`);
  if (await record("web", other)) throw new Error("a wrong passphrase imported web");
  // Kept to be put right, and sent as it stands (SKEIN-2051).
  const kept = await other.locator("#ripass").inputValue();
  if (kept !== "wrong horse battery") throw new Error(`the refused passphrase's field reads ${JSON.stringify(kept)}`);
  await other.locator("#ripass").fill(PASS);
  await other.locator("#rigo").click();
  if (!(await until(() => visible("#riopen", other), 30000, other))) throw new Error(`the import says ${JSON.stringify(await text("#risaid", other))}`);
  const rec = await record("web", other);
  if (!rec || !rec.archived || !rec.arrival) throw new Error(`the server has ${JSON.stringify(rec)}`);
  if (fs.readdirSync(path.join(homes.to, ".skein-import-files")).length) throw new Error("the sent file was kept after the import");
  await other.locator("#riopen").click();
  if (!(await until(async () => (await text("#rpmvtitle", other).catch(() => "")) === "Moved here, waiting to start", 8000, other))) throw new Error(`its page reads ${JSON.stringify(await text("#repopage", other))}`);
});

await check("the pages raised no errors", () => {
  for (const p of [page, other]) {
    p.seen.sayBlips();
    if (p.seen.errors.length) throw new Error(p.seen.errors.slice(0, 5).join(" | "));
  }
  if (dialogs.length) throw new Error(`the page raised ${JSON.stringify(dialogs)}`);
});

// Fails if anything either page asked for made a server clone a repository: the kinds read above
// unstubbed, or another read that makes a mirror. Asked of the fixture's `git`, which is the git
// both servers run.
await check("nothing the pages asked for made a server clone a repository", () => noCloneAsked(clones));

const failed = report({ log: logs.from });
if (failed.length) {
  await page.screenshot({ path: path.join(root, "next-move-failure.png") }).catch(() => {});
  console.log(`fixture kept for inspection: ${root}\nthe other machine's server:\n${logs.to()}`);
}
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

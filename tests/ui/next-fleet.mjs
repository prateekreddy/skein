// The Fleet page and the rail's CPU gauge at /next (SKEIN-1594, SKEIN-1588), in a real browser
// against a real `skein-server`.
//
// The boxes are real (placed, as in next.mjs). What each box uses, the machine and the heavy jobs
// are faked in the BROWSER, for the reason smoke.mjs gives about its gauges: `/api/fleet/load` and
// `/api/fleet/resources` measure whatever machine runs the test, and the jobs list is whatever the
// queue's last tick wrote, so an assertion against either is environment-dependent or unfailable.
// What is under test is what the PAGE does with an answer; the answers' own shape is the Rust tests'
// (`jobs::tests::the_cockpits_list_says_when_waiting_jobs_start_and_what_finished`,
// `fleet::resources::tests::the_cpu_gauge_is_the_queues_cores_in_use_not_the_load_average`).
//
// # How each check was made to fail
//
// Each was broken, the page and server rebuilt, and the suite run; the check named went red, and
// where later checks went red too it is because they start from what it does:
//
// - `renderGauges` drawing `load1` in place of `cpu_busy`: "the rail's CPU gauge is the cores in
//   use now" and "with no recent reading it says so rather than draw an idle machine".
// - `renderGauges` drawing the limits from a fixed "not read" (the rail before SKEIN-1631): "each
//   limit is the highest any box's status line saw this window, with when it resets"; and `keep`
//   in src/fleet/claude_limits.rs taking the newest file rather than the highest figure
//   (SKEIN-1984): the same check, which then reads 42%.
// - Stop posting the box's name where the job's id goes: "Stop asks the queue to stop that job".
// - The Move to front click handler returning before its fetch: "Move to front asks the queue to
//   move that job ahead of every other, and it then reads as moved" (SKEIN-1890).
// - `renderFleet` measuring the boxes whatever place is on screen: "the boxes are measured only
//   while the page is on screen", and the checks after it, which never open the page.
//
// - `fleetEnd` reading every done job as "Ended" (the exit ignored): "a finished job says whether it
//   passed or failed, with its exit".
// - fleet.js and rail.js not passing `engineState`: "a failed, starting or quiet box is said as what
//   it is on the Fleet page" and "… and on the rail, not filed with the stopped boxes".
//
// - `boxEngineState` not knowing `not-started` (SKEIN-2005): "a box whose agent has not started says
//   what it waits on, on the Fleet page, the rail and its header"; not knowing `agent-starting`:
//   "a box whose agent is starting says so on the Fleet page, with how long so far".
//
// - `flReconcilers` not drawing a row's `why`: "every loop on a clock of its own is listed with its
//   last pass and why".
// - `renderFleet` not drawing `fleetSandbox`: "a sandbox that is not answering is said over the
//   boxes"; `fleetSandbox` keeping the stall's "attn" for one that is over: "when it answers again
//   the notice clears to what happened".
//
// What each row and line says is cockpit/test/fleet.test.mjs's to break: the load joined by name,
// the rough start and the job whose end it waits for.
//
//   node tests/ui/next-fleet.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "f".repeat(64);
const FLEET = "skein-next-fleet-page";
const RUNNING = ["alpha-main", "alpha-fix", "beta-docs"];
const STOPPED = ["beta-old"];
const GIB = 1073741824;

const root = freshFixture(fixtureRoot(), "skein-next-fleet-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify(["alpha", "beta"].map(id => ({
  id, source: `/src/${id}`, work: path.join(root, "work", id), store: path.join(root, "store", id),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}))));
const listeners = [];
for (const name of [...RUNNING, ...STOPPED]) {
  fs.writeFileSync(path.join(home, "places", `${name}.json`),
    JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  fs.mkdirSync(path.join(fleet, name), { recursive: true });
}
for (const name of RUNNING) {
  const srv = net.createServer(c => c.destroy());
  await new Promise(res => srv.listen(path.join(fleet, name, "session.sock"), res));
  listeners.push(srv);
}

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_ATTACH_CMD: "exec cat",
  },
});

// The answers, spelled as `FleetResources`, `BoxLoad` and `FleetView` serialise them.
let resources = {
  mem_total: 32768, mem_used: 12000, boxes: 8000, docker: 1000, disk_total: 102400, disk_used: 40000,
  cpus: 8, cpu_busy: 2.5, workload_max: 24576, stale: false,
};
const loads = [
  { name: "alpha-main", cores: 3.9, mem_anon: 6 * GIB, mem_cache: GIB, pids: 300, disk_mb: 11 * 1024, disk_limit_mb: 12 * 1024 },
  { name: "alpha-fix", cores: 0.1, mem_anon: GIB, mem_cache: 0, pids: 20, disk_mb: 2048, disk_limit_mb: null },
  { name: "beta-docs", cores: 0, mem_anon: GIB / 2, mem_cache: 0, pids: 9, disk_mb: 0, disk_limit_mb: null },
];
const jobs = {
  at: "2026-12-09T12:00:00Z", cores: 8, granted: 4, free: 0, lent: 0, running: true,
  jobs: [
    { box: "alpha-main", repo: "alpha", id: "j-run", class: "ci", short: "ci-run --full", command: "ci-run --full --deep", state: "granted",
      cores: 4, min: 4, granted_cores: 4, using: 3.9, mem_mib: 6246, mem_measured: true, reason: "", secs: 2460, expect_secs: 3180 },
    { box: "alpha-fix", repo: "alpha", id: "j-wait", class: "test", short: "cargo nextest", command: "cargo nextest run", state: "waiting",
      cores: 6, min: 6, granted_cores: 0, mem_mib: 2048, position: 1, reason: "waiting for 6 cores (4 free)", secs: 90, start_secs: 720 },
  ],
  finished: [
    { box: "beta-docs", repo: "beta", id: "j-done", short: "cargo clippy", command: "cargo clippy --all-targets", state: "done",
      cores: 4, granted_cores: 4, secs: 182, ended_secs: 840, used: { avg_cores: 2.6, peak_mem_mib: 1946, secs: 182 }, exit: 0 },
    { box: "alpha-fix", repo: "alpha", id: "j-fail", short: "cargo test", command: "cargo test --lib", state: "done",
      cores: 2, granted_cores: 2, secs: 65, ended_secs: 300, exit: 101 },
    { box: "alpha-fix", repo: "alpha", id: "j-stop", short: "cargo build", command: "cargo build", state: "stopped",
      cores: 2, granted_cores: 2, secs: 20, ended_secs: 200 },
    { box: "alpha-main", repo: "alpha", id: "j-old", short: "make", command: "make", state: "done",
      cores: 1, granted_cores: 1, secs: 5, ended_secs: 100 },
  ],
};
let loadAsks = 0;
const stops = [];
const fronts = [];

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
// The boxes' states as the engine would send them: the real rows with these fields over them.
let rowsOver = {};
await page.route("**/api/boxes", async route => {
  const real = await (await route.fetch()).json();
  route.fulfill(json(real.map(b => ({ ...b, ...(rowsOver[b.name] || {}) }))));
});
await page.route("**/api/fleet/resources", route => route.fulfill(json(resources)));
await page.route("**/api/fleet/load", route => { loadAsks++; route.fulfill(json(loads)); });
await page.route("**/api/fleet/jobs", route => route.fulfill(json(jobs)));
await page.route("**/api/fleet/jobs/*/*/stop", route => {
  stops.push(new URL(route.request().url()).pathname + " " + route.request().method());
  route.fulfill(json({ stopped: true }));
});
// The owner's move to the front (SKEIN-1890), answered as the queue's next tick leaves the list: the
// job moved is first and marked so.
await page.route("**/api/fleet/jobs/*/*/front", route => {
  const [, , , , box, id] = new URL(route.request().url()).pathname.split("/");
  fronts.push(new URL(route.request().url()).pathname + " " + route.request().method());
  let at = 2;
  jobs.jobs = jobs.jobs.map(j => j.state !== "waiting" ? j
    : j.box === box && j.id === id ? { ...j, fronted: true, position: 1 } : { ...j, position: at++ });
  route.fulfill(json({ moved: true }));
});
// The board and the gauges are drawn from the event stream, so it answers with the routes above
// rather than the real producer, whose gauges would draw this machine over the faked one.
await streamFromRoutes(page);
const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const cpuGauge = () => page.locator("#gauges .gauge").first().innerText();
const rowText = name => page.locator(`#fleetlist .frow[data-row="${name}"]`).innerText();
const jobsText = () => page.locator("#fleetlist .fjobs").innerText();

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

console.log("\nthe rail's CPU gauge");
await check("the rail's CPU gauge is the cores in use now", async () => {
  if (!(await until(async () => (await cpuGauge()).includes("2.5/8 cores")))) throw new Error(`the gauge says ${JSON.stringify(await cpuGauge())}`);
  const hint = await page.locator("#gauges .gauge").first().getAttribute("title");
  if (!/in use over the last 2 seconds/.test(hint)) throw new Error(`its hover says ${JSON.stringify(hint)}`);
});
await check("with no recent reading it says so rather than draw an idle machine", async () => {
  resources = { ...resources, cpu_busy: undefined, load1: 7.5 };
  await page.evaluate(() => loadMachine());
  if (!(await until(async () => (await cpuGauge()).includes("no reading")))) throw new Error(`the gauge says ${JSON.stringify(await cpuGauge())}`);
  resources = { ...resources, cpu_busy: 2.5 };
  await page.evaluate(() => loadMachine());
});

console.log("\nthe rail's Claude limits");
const limitGauges = async () => (await page.locator("#gauges .gauge").allInnerTexts()).slice(3);
await check("with no box's status line read, both limits say \"not read\"", async () => {
  if (!(await until(async () => (await limitGauges()).every(t => t.includes("not read")))))
    throw new Error(`the limit gauges say ${JSON.stringify(await limitGauges())}`);
});
await check("each limit is the highest any box's status line saw this window, with when it resets", async () => {
  // As the status line writes them (src/store/statusline-command.sh), read by the real route.
  const now = Math.floor(Date.now() / 1000);
  const statusLine = (name, at, five, week) => {
    const dir = path.join(fleet, name, "home", ".claude");
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, "rate-limits.json"), JSON.stringify({
      written_at: at, five_pct: five, five_reset: now + 3 * 3600, week_pct: week, week_reset: now + 2 * 86400 + 3600, ctx_pct: 20,
    }));
  };
  // beta-docs saw the higher figures; alpha-main's status line redrew last with older ones, as an
  // idle box's does.
  statusLine("beta-docs", now - 900, 90, 95);
  statusLine("alpha-main", now - 60, 42, 61);
  await page.evaluate(() => loadMachine());
  const [clock, day] = await page.evaluate(([five, week]) => {
    const d = new Date(five * 1000);
    return [`${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`,
      ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][new Date(week * 1000).getDay()]];
  }, [now + 3 * 3600, now + 2 * 86400 + 3600]);
  const want = [`5 h\n90% · ${clock}`, `Week\n95% · ${day}`];
  if (!(await until(async () => {
    const got = await limitGauges();
    return got.length === 2 && got.every((t, i) => t.replace(/\s+/g, " ") === want[i].replace(/\s+/g, " "));
  }))) throw new Error(`the limit gauges say ${JSON.stringify(await limitGauges())}, not ${JSON.stringify(want)}`);
  const hint = await page.locator("#gauges .gauge").nth(3).getAttribute("title");
  if (!/read from beta-docs's status line/.test(hint)) throw new Error(`its hover says ${JSON.stringify(hint)}`);
});

console.log("\nthe Fleet page");
await check("the boxes are measured only while the page is on screen", async () => {
  if (loadAsks) throw new Error(`/api/fleet/load was asked ${loadAsks} times before Fleet was opened`);
  await page.locator("#nav-fleet").click();
  if (!(await until(() => loadAsks > 0))) throw new Error("opening Fleet did not measure the boxes");
});
await check("every box is listed with its CPU, memory and disk", async () => {
  if (!(await until(async () => (await page.locator("#fleetlist .frow[data-row]").count()) === 4))) {
    throw new Error(`${await page.locator("#fleetlist .frow[data-row]").count()} rows, want 4`);
  }
  if (!(await until(async () => (await rowText("alpha-main")).includes("3.9")))) throw new Error(`alpha-main: ${await rowText("alpha-main")}`);
  const main = await rowText("alpha-main");
  for (const want of ["3.9", "6 GB", "11 / 12 GB"]) {
    if (!main.includes(want)) throw new Error(`alpha-main's row has no ${JSON.stringify(want)}: ${JSON.stringify(main)}`);
  }
  // No branch is read out of a box's name (SKEIN-1584), and none is recorded here, so the row
  // names the repo alone: on its base branch, a box has no branch to show.
  const where = await page.locator('#fleetlist .frow[data-row="alpha-main"] .fw').innerText();
  if (where !== "alpha") throw new Error(`alpha-main's row reads where ${JSON.stringify(where)}, want "alpha"`);
  const old = await rowText("beta-old");
  if (!old.includes("stopped")) throw new Error(`beta-old: ${JSON.stringify(old)}`);
  if (/\d\.\d|GB/.test(old)) throw new Error(`a stopped box is drawn with figures: ${JSON.stringify(old)}`);
  const sub = await page.locator("#fleetsub").innerText();
  if (!sub.includes("4 boxes · 2 repos · sandbox of 8 cores, 32 GB, 100 GB disk")) throw new Error(`the subtitle says ${JSON.stringify(sub)}`);
});
await check("the heavy jobs say what runs, what waits and when it starts, and what finished", async () => {
  const t = await jobsText();
  for (const want of [
    "4 of 8 cores granted",
    "ci-run --full", "4 cores granted, 3.9 used", "usually ends in about 12 min",
    "1st", "waiting for 6 cores (4 free)", "starts when alpha-main's ci-run --full ends, in about 12 min",
    "cargo clippy", "Passed · 4 cores asked, 2.6 used · 1.9 GB · 3 min", "14 min ago",
  ]) {
    if (!t.includes(want)) throw new Error(`the jobs column has no ${JSON.stringify(want)}: ${JSON.stringify(t)}`);
  }
});
// The server's own list, as its route answers it: what the page must draw, whatever it holds.
await check("every loop on a clock of its own is listed with its last pass and why", async () => {
  // Asked as the page asks it when its stream has fallen behind: this suite's page has no stream.
  const want = await page.evaluate(async () => {
    await loadReconcilers();
    return NX.reconcilers.filter(r => r.why).map(r => r.name).sort();
  });
  if (want.length < 3) throw new Error(`the server lists ${want.length} loops on a clock of their own`);
  const drawn = async () => (await page.locator("#fleetlist [data-reconciler]:has([data-why])")
    .evaluateAll(els => els.map(e => e.dataset.reconciler))).sort();
  if (!(await until(async () => JSON.stringify(await drawn()) === JSON.stringify(want))))
    throw new Error(`drawn with why ${JSON.stringify(await drawn())}, the server lists ${JSON.stringify(want)}`);
  const owner = (await page.locator('#fleetlist [data-reconciler="fleet-owner"]').innerText()).replace(/\s+/g, " ");
  if (!owner.includes("on a clock of its own: it stops this server the moment another machine takes the volume over"))
    throw new Error(`the fleet owner's line says ${JSON.stringify(owner)}`);
});
console.log("\nthe sandbox's pulse (SKEIN-1613)");
const pulse = page.locator("#fleetlist .fpulse");
const pulseText = async () => ((await pulse.count()) ? (await pulse.innerText()).replace(/\s+/g, " ") : "");
await check("a quiet sandbox gets no notice", async () => {
  if (await pulse.count()) throw new Error(`a notice with nothing to say: ${JSON.stringify(await pulseText())}`);
});
await check("a sandbox that is not answering is said over the boxes, with what to check", async () => {
  jobs.sandbox = { stalled_secs: 95, recent: [] };
  jobs.answered = true;
  await page.evaluate(() => loadFleet());
  if (!(await until(async () => (await pulseText()).includes("The sandbox is not answering")))) throw new Error(`the page says ${JSON.stringify(await pulseText())}`);
  const t = await pulseText();
  for (const want of ["has not come back for 2 min", "sbx ls"]) {
    if (!t.includes(want)) throw new Error(`the notice has no ${JSON.stringify(want)}: ${JSON.stringify(t)}`);
  }
  if (await pulse.getAttribute("class") !== "fpulse attn") throw new Error(`drawn as ${await pulse.getAttribute("class")}`);
});
await check("when it answers again the notice clears to what happened, then goes", async () => {
  jobs.sandbox = { stalled_secs: null, recent: [{ kind: "stalled", secs: 130, until: "2026-12-09T12:00:00Z", ago_secs: 4 }] };
  await page.evaluate(() => loadFleet());
  if (!(await until(async () => (await pulseText()).includes("did not answer for 2 min")))) throw new Error(`the page says ${JSON.stringify(await pulseText())}`);
  if (await pulse.getAttribute("class") !== "fpulse") throw new Error(`a stall that is over is still drawn as ${await pulse.getAttribute("class")}`);
  jobs.sandbox = { stalled_secs: null, recent: [] };
  await page.evaluate(() => loadFleet());
  if (!(await until(async () => (await pulse.count()) === 0))) throw new Error(`the notice stayed: ${JSON.stringify(await pulseText())}`);
});
await check("a pause is said in the past tense", async () => {
  jobs.sandbox = { stalled_secs: null, recent: [{ kind: "paused", secs: 250, until: "2026-12-09T12:00:00Z", ago_secs: 720 }] };
  await page.evaluate(() => loadFleet());
  if (!(await until(async () => (await pulseText()).includes("The sandbox was paused for 4 min, 12 min ago")))) throw new Error(`the page says ${JSON.stringify(await pulseText())}`);
  jobs.sandbox = { stalled_secs: null, recent: [] };
  await page.evaluate(() => loadFleet());
  await until(async () => (await pulse.count()) === 0);
});
await check("a finished job says whether it passed or failed, with its exit", async () => {
  const end = id => page.locator(`#fleetlist .fjob[data-job="${id}"] .fjl`).innerText();
  const want = {
    "beta-docs/j-done": ["Passed · ", "pass"],
    "alpha-fix/j-fail": ["Failed (exit 101) · 2 cores asked · 1 min", "fail"],
    "alpha-fix/j-stop": ["Stopped by you · ", ""],
    "alpha-main/j-old": ["Ended · ", ""],
  };
  for (const [id, [line, tone]] of Object.entries(want)) {
    const got = await end(id);
    if (!got.startsWith(line)) throw new Error(`${id} reads ${JSON.stringify(got)}, want it to start ${JSON.stringify(line)}`);
    const cls = await page.locator(`#fleetlist .fjob[data-job="${id}"] .fend`).getAttribute("class");
    if (cls !== `fend${tone ? ` ${tone}` : ""}`) throw new Error(`${id}'s ending is drawn as ${JSON.stringify(cls)}`);
  }
});
await check("Stop asks the queue to stop that job", async () => {
  await page.locator('#fleetlist .fjob[data-job="alpha-main/j-run"] button[data-stop]').click();
  if (!(await until(() => stops.length > 0))) throw new Error("no stop was sent");
  if (stops[0] !== "/api/fleet/jobs/alpha-main/j-run/stop POST") throw new Error(`sent ${stops[0]}`);
});
await check("Move to front asks the queue to move that job ahead of every other, and it then reads as moved", async () => {
  const before = jobs.jobs;
  jobs.jobs = [...before, { box: "beta-docs", repo: "beta", id: "j-later", class: "test", short: "cargo test", command: "cargo test",
    state: "waiting", cores: 2, min: 2, granted_cores: 0, mem_mib: 1024, position: 2, reason: "an earlier job goes first", secs: 30 }];
  const later = page.locator('#fleetlist .fjob[data-job="beta-docs/j-later"]');
  await page.evaluate(() => loadFleet());
  if (!(await until(() => later.locator("button[data-front]").isVisible()))) throw new Error("no Move to front on a waiting job");
  const label = await later.locator("button[data-front]").innerText();
  if (label !== "Move to front") throw new Error(`the button reads ${JSON.stringify(label)}`);
  await later.locator("button[data-front]").click();
  if (!(await until(() => fronts.length > 0))) throw new Error("no move was sent");
  if (fronts[0] !== "/api/fleet/jobs/beta-docs/j-later/front POST") throw new Error(`sent ${fronts[0]}`);
  const moved = () => later.locator(".fjl").innerText();
  if (!(await until(async () => (await moved()).startsWith("1st · moved to the front by you")))) throw new Error(`it reads ${JSON.stringify(await moved())}`);
  if (await later.locator("button[data-front]").count()) throw new Error("Move to front is still offered on the job it moved first");
  const waitBtn = page.locator('#fleetlist .fjob[data-job="alpha-fix/j-wait"] button[data-front]');
  if (!(await waitBtn.count())) throw new Error("the job it moved past is not offered Move to front");
  jobs.jobs = before;
  await page.evaluate(() => loadFleet());
});
await check("By repo orders the boxes by their repo", async () => {
  const order = () => page.locator("#fleetlist .frow[data-row]").evaluateAll(els => els.map(e => e.dataset.row));
  const byState = await order();
  if (byState[byState.length - 1] !== "beta-old") throw new Error(`by state the stopped box is not last: ${byState}`);
  await page.locator('#fleetby [data-by="repo"]').click();
  const want = ["alpha-fix", "alpha-main", "beta-docs", "beta-old"];
  if (!(await until(async () => JSON.stringify(await order()) === JSON.stringify(want)))) throw new Error(`by repo: ${await order()}`);
});
await check("a click on a box's name opens it", async () => {
  await page.locator('#fleetlist .frow[data-row="alpha-fix"] .fn').click();
  if (!(await until(() => page.locator('#tabs .tab[data-tab="alpha-fix"]').isVisible()))) throw new Error("no tab for alpha-fix");
});
console.log("\nthe engine's states (SKEIN-1629)");
const CLONE = { step: "clone", doing: "Cloning the repo into the box", number: 3, of: 7 };
await check("a failed, starting or quiet box is said as what it is on the Fleet page", async () => {
  rowsOver = {
    "alpha-fix": { state: "failed", failure: "git clone: Remote branch nope not found",
      start: { ...CLONE, what_to_do: "The clone did not finish. Check that the branch exists, then start it again." } },
    "beta-docs": { state: "starting", start: CLONE },
    "alpha-main": { state: "not-reporting", engine_seen: new Date(Date.now() - 6 * 60000).toISOString() },
  };
  await page.locator("#nav-fleet").click();
  await page.locator('#fleetby [data-by="state"]').click();
  await page.evaluate(() => loadBoxes());
  const order = () => page.locator("#fleetlist .frow[data-row]").evaluateAll(els => els.map(e => e.dataset.row));
  const want = ["alpha-fix", "beta-docs", "alpha-main", "beta-old"];
  if (!(await until(async () => JSON.stringify(await order()) === JSON.stringify(want)))) throw new Error(`by state: ${await order()}`);
  const fix = await rowText("alpha-fix");
  for (const w of ["failed to start", "Remote branch nope not found", "Stopped at step 3 of 7: Cloning the repo into the box. The clone did not finish."]) {
    if (!fix.includes(w)) throw new Error(`alpha-fix's row has no ${JSON.stringify(w)}: ${JSON.stringify(fix)}`);
  }
  if (await page.locator('#fleetlist .frow[data-row="alpha-fix"] .fst').getAttribute("class") !== "fst attn") throw new Error("the failed start is not drawn in red");
  const docs = await rowText("beta-docs");
  if (!docs.includes("starting") || !docs.includes("Step 3 of 7: Cloning the repo into the box")) throw new Error(`beta-docs: ${JSON.stringify(docs)}`);
  const main = await rowText("alpha-main");
  if (!main.includes("not reporting") || !main.includes("last reported 6 min ago")) throw new Error(`alpha-main: ${JSON.stringify(main)}`);
  if (!main.includes("3.9")) throw new Error(`a quiet box, which is up, lost its figures: ${JSON.stringify(main)}`);
});
await check("... and on the rail, not filed with the stopped boxes", async () => {
  const rail = name => page.locator(`#railbody .rbox[data-box="${name}"]`);
  if (!(await until(async () => (await rail("alpha-fix").count()) === 1))) throw new Error(`alpha-fix is not on the rail: ${JSON.stringify(await page.locator("#railbody").innerText())}`);
  const note = async name => (await rail(name).count()) ? rail(name).locator(".bnote").innerText() : "(folded)";
  if (await note("alpha-fix") !== "failed") throw new Error(`alpha-fix's note: ${JSON.stringify(await note("alpha-fix"))}`);
  if (await rail("alpha-fix").locator(".dot").getAttribute("class") !== "dot attn") throw new Error("the failed start has no red dot");
  // beta is folded (nothing in it needs you); unfold it to read its box.
  if (!(await rail("beta-docs").count())) await page.locator('#railbody .rrepo[data-repo="beta"] .chev').click();
  if (await note("beta-docs") !== "step 3 of 7") throw new Error(`beta-docs's note: ${JSON.stringify(await note("beta-docs"))}`);
  if (await note("alpha-main") !== "quiet 6 min") throw new Error(`alpha-main's note: ${JSON.stringify(await note("alpha-main"))}`);
  const stopped = await page.locator("#railbody [data-stopped] .rc").innerText();
  if (stopped !== "1") throw new Error(`${stopped} boxes under "Stopped boxes", want only beta-old`);
});
console.log("\nan agent that has not started (SKEIN-2005)");
const SIGN_IN = "Its agent is waiting for you to sign in: open its terminal and sign in to Claude there.";
await check("a box whose agent is starting says so on the Fleet page, with how long so far", async () => {
  rowsOver = { "alpha-main": { state: "agent-starting", headline: "Its agent is starting.", agent_started: new Date(Date.now() - 20000).toISOString() } };
  await page.locator("#nav-fleet").click();
  await page.evaluate(() => loadBoxes());
  if (!(await until(async () => /Its agent is starting: \d+s so far\./.test(await rowText("alpha-main"))))) throw new Error(`alpha-main: ${JSON.stringify(await rowText("alpha-main"))}`);
});
await check("a box whose agent has not started says what it waits on, on the Fleet page, the rail and its header", async () => {
  rowsOver = { "alpha-main": { state: "not-started", headline: SIGN_IN } };
  await page.locator("#nav-fleet").click();
  await page.evaluate(() => loadBoxes());
  if (!(await until(async () => (await rowText("alpha-main")).includes("not started")))) throw new Error(`alpha-main: ${JSON.stringify(await rowText("alpha-main"))}`);
  const main = await rowText("alpha-main");
  if (!main.includes(SIGN_IN)) throw new Error(`alpha-main's row does not say what it waits on: ${JSON.stringify(main)}`);
  const rail = page.locator('#railbody .rbox[data-box="alpha-main"]');
  if (!(await until(async () => (await rail.count()) === 1))) throw new Error("alpha-main is not on the rail under its repo");
  if (await rail.locator(".bnote").innerText() !== "not started") throw new Error(`alpha-main's note: ${JSON.stringify(await rail.locator(".bnote").innerText())}`);
  await page.locator('#fleetlist .frow[data-row="alpha-main"] .fn').click();
  if (!(await until(async () => (await page.locator("#boxstate").count()) && (await page.locator("#boxstate").innerText()) === "not started"))) {
    throw new Error(`the header's state: ${JSON.stringify(await page.locator("#boxhead").innerText())}`);
  }
  if (await page.locator("#boxdetail").innerText() !== SIGN_IN) throw new Error(`the header's line: ${JSON.stringify(await page.locator("#boxhead").innerText())}`);
});
await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});
if (process.env.SKEIN_NEXT_SHOT) {
  await page.locator("#nav-fleet").click();
  await page.waitForTimeout(400);
  await page.screenshot({ path: process.env.SKEIN_NEXT_SHOT });
  console.log(`screenshot: ${process.env.SKEIN_NEXT_SHOT}`);
}

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-fleet-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
for (const srv of listeners) srv.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

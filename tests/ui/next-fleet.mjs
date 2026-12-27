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
// - The Start first click handler returning before its fetch: "Start first asks the queue to move
//   that job ahead of every other, and it then reads as moved" (SKEIN-1890).
// - The Stop and Start first handlers dropping the answer: "a Stop or Start first the server refuses
//   says its reason on the page, and a slow one says so".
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
// The heavy jobs (SKEIN-1996), each broken in the page the server sent, swapped in the browser for
// one built from the sabotaged source, the suite otherwise as it is:
//
// - `fleetCoresBar` sizing a segment by the cores a job uses rather than its grant: "the cores bar
//   has one segment per running job, as wide as its grant, …".
// - `flBar` not setting a segment's `--hue`: "a segment is in its box's colour, …".
// - `fleetQueue` listing the waiting jobs last first: "the queue is numbered in the order the jobs
//   start, …", and the Start first check after it.
// - `renderFleet` leaving each row's jobs out: "each box's row carries its own jobs: …", and the
//   colour and Stop checks, which read a row's jobs.
// - rail.js counting every job as "N jobs" again: "the rail says how many jobs run and wait, …".
// - `renderFleet` folding what finished on every reading: "what finished is folded until opened,
//   …, and stays open", and the endings check after it.
// - `.fq` not wrapping: "at 800 px and narrower the bar and the queue fit the window and stay
//   readable".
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
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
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
// Two boxes running, one of them idle, and two waiting across two boxes, on a machine of 8 cores.
const jobs = {
  at: "2026-12-09T12:00:00Z", cores: 8, granted: 6, free: 2, lent: 2, busy: 6.2, running: true,
  jobs: [
    { box: "alpha-main", repo: "alpha", id: "j-run", class: "ci", short: "ci-run --full", command: "ci-run --full --deep", state: "granted",
      cores: 4, min: 4, granted_cores: 4, using: 3.9, mem_mib: 6246, mem_measured: true, reason: "", secs: 2460, expect_secs: 3180 },
    { box: "beta-docs", repo: "beta", id: "j-idle", class: "ci", short: "ci-wait", command: "ci-wait --all", state: "granted",
      cores: 2, min: 2, granted_cores: 2, using: 0.01, idle_secs: 400, mem_mib: 300, mem_measured: true, reason: "", secs: 900 },
    { box: "alpha-fix", repo: "alpha", id: "j-wait", class: "test", short: "cargo nextest", command: "cargo nextest run", state: "waiting",
      cores: 6, min: 6, granted_cores: 0, mem_mib: 2048, position: 1, reason: "waiting for 6 cores (2 free)", secs: 90, start_secs: 720 },
    { box: "beta-docs", repo: "beta", id: "j-next", class: "test", short: "cargo test", command: "cargo test --workspace", state: "waiting",
      cores: 2, min: 2, granted_cores: 0, mem_mib: 1024, position: 2, reason: "an earlier job goes first", secs: 40 },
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
  // Running first, then waiting in the order they go, as `jobs::fleet_view` lists them.
  jobs.jobs.sort((a, b) => (a.position || 0) - (b.position || 0));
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
const flat = t => t.replace(/\s+/g, " ").trim();

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

// The rail shows only the high gauges until it is asked for the rest (tests/ui/next-inboxgroups.mjs).
await page.locator("#gaugesmore").click();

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

console.log("\nthe rail's memory gauge (SKEIN-2025)");
const memGauge = page.locator("#gauges .gauge").nth(1);
await check("the rail's memory gauge, beside CPU, is what is in use and says plainly what it counts", async () => {
  if (!(await until(async () => (await memGauge.innerText()).includes("11.7/32.0 GB")))) throw new Error(`the gauge says ${JSON.stringify(await memGauge.innerText())}`);
  if (!(await memGauge.locator(".gk").innerText()).startsWith("Mem")) throw new Error(`the second gauge is ${JSON.stringify(await memGauge.innerText())}`);
  const fill = await memGauge.locator(".gfill").evaluate(e => e.style.width);
  if (fill !== "36.6%") throw new Error(`its bar is ${fill} wide, want 36.6% (12000 of 32768 MiB)`);
  const hint = await memGauge.getAttribute("title");
  for (const want of ["File cache the kernel can take back is not counted", "7.8 GB of it held by the boxes and 1 GB by Docker"]) {
    if (!hint.includes(want)) throw new Error(`its hover says ${JSON.stringify(hint)}, without ${JSON.stringify(want)}`);
  }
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
  statusLine("beta-docs", now - 600, 90, 95);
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
// SKEIN-2127. What would make this fail: the age left in the hover, which a phone does not have, or
// drawn only when a gauge was read again.
await check("a limit read hours ago says how long ago beside its figure, on a phone too", async () => {
  const was = await page.evaluate(() => { const was = NX.limits; for (const w of ["five_hour", "seven_day"]) NX.limits = { ...NX.limits, [w]: { ...NX.limits[w], read_at: Math.floor(Date.now() / 1000) - 3 * 3600 } }; renderGauges(); return was; });
  try {
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 900 });
      if (width === 390) await page.evaluate(() => go("boxes"));
      const ages = page.locator("#gauges .gauge .gage");
      const said = await ages.allInnerTexts();
      if (JSON.stringify(said) !== JSON.stringify(["3 h ago", "3 h ago"])) throw new Error(`at ${width}px the ages are ${JSON.stringify(said)}`);
      for (const age of await ages.all()) if (!(await age.isVisible())) throw new Error(`at ${width}px an age is not on screen`);
    }
  } finally {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.evaluate(was => { NX.limits = was; renderGauges(); go("inbox"); }, was);
  }
  if (await page.locator("#gauges .gage").count()) throw new Error("a reading of ten minutes ago has an age");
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
console.log("\nthe heavy jobs (SKEIN-1996)");
const seg = key => page.locator(`#fleetlist .fbar:not(.fmembar) [data-seg="${key}"]`);
await check("the cores bar has one segment per running job, as wide as its grant, with idle and free cores apart", async () => {
  if (!(await until(async () => (await page.locator("#fleetlist .fbar:not(.fmembar) .fseg").count()) === 3)))
    throw new Error(`${await page.locator("#fleetlist .fbar:not(.fmembar) .fseg").count()} segments, want 3`);
  const drawn = await page.locator("#fleetlist .fbar:not(.fmembar) .fseg").evaluateAll(els => els.map(e => [e.dataset.seg, e.className]));
  const want = [["alpha-main/j-run", "fseg job"], ["beta-docs/j-idle", "fseg idle"], ["free", "fseg free"]];
  if (JSON.stringify(drawn) !== JSON.stringify(want)) throw new Error(`the segments are ${JSON.stringify(drawn)}, want ${JSON.stringify(want)}`);
  const bar = (await page.locator("#fleetlist .fbar:not(.fmembar)").boundingBox()).width;
  for (const [key, cores] of [["alpha-main/j-run", 4], ["beta-docs/j-idle", 2], ["free", 2]]) {
    const w = (await seg(key).boundingBox()).width;
    if (Math.abs(w / bar - cores / 8) > 0.02) throw new Error(`${key} is ${(w / bar * 100).toFixed(1)}% of the bar, want ${cores / 8 * 100}%`);
  }
  const scale = await page.locator("#fleetscale").innerText();
  if (scale !== "6.2 of 8 cores in use") throw new Error(`the scale reads ${JSON.stringify(scale)}`);
  const label = seg("alpha-main/j-run").locator(".fsegl");
  if (await label.innerText() !== "alpha-main · ci-run --full" || !(await label.isVisible()))
    throw new Error(`alpha-main's segment is labelled ${JSON.stringify(await label.innerText())}, visible ${await label.isVisible()}`);
  const tip = await seg("beta-docs/j-idle").getAttribute("title");
  if (!tip.includes("ci-wait --all") || !tip.includes("its cores are lent to waiting jobs")) throw new Error(`the idle segment's tooltip: ${JSON.stringify(tip)}`);
});
const mseg = key => page.locator(`#fleetlist .fmembar [data-mseg="${key}"]`);
await check("the memory bar has a segment per box, as wide as what it holds, in its colour, then Docker, the rest and free (SKEIN-2025)", async () => {
  const want = [["box:alpha-main", "fseg box"], ["box:alpha-fix", "fseg box"], ["box:beta-docs", "fseg box"],
    ["docker", "fseg docker"], ["other", "fseg other"], ["free", "fseg free"]];
  const drawn = () => page.locator("#fleetlist .fmembar .fseg").evaluateAll(els => els.map(e => [e.dataset.mseg, e.className]));
  if (!(await until(async () => JSON.stringify(await drawn()) === JSON.stringify(want))))
    throw new Error(`the segments are ${JSON.stringify(await drawn())}, want ${JSON.stringify(want)}`);
  const bar = (await page.locator("#fleetlist .fmembar").boundingBox()).width;
  for (const [key, mib] of [["box:alpha-main", 6144], ["box:beta-docs", 512], ["docker", 1000], ["free", 32768 - 12000]]) {
    const w = (await mseg(key).boundingBox()).width;
    if (Math.abs(w / bar - mib / 32768) > 0.02) throw new Error(`${key} is ${(w / bar * 100).toFixed(1)}% of the bar, want ${(mib / 32768 * 100).toFixed(1)}%`);
  }
  const hue = loc => loc.evaluate(e => getComputedStyle(e).getPropertyValue("--hue").trim());
  const memHue = await hue(mseg("box:alpha-main"));
  const jobHue = await hue(page.locator(`#fleetlist .fbar:not(.fmembar) [data-seg="alpha-main/j-run"]`));
  if (!memHue || memHue !== jobHue) throw new Error(`alpha-main is hue ${JSON.stringify(memHue)} on the memory bar and ${JSON.stringify(jobHue)} on the cores bar`);
  const scale = await page.locator("#fleetmemscale").innerText();
  if (scale !== "11.7 of 32 GB in use") throw new Error(`the scale reads ${JSON.stringify(scale)}`);
  const tip = await mseg("box:alpha-main").getAttribute("title");
  if (!tip.includes("alpha-main holds 6 GB, and 1 GB of file cache the kernel can take back, not drawn")) throw new Error(`alpha-main's tooltip: ${JSON.stringify(tip)}`);
  // Each box's row has its own memory bar beside its cores bar, as it did.
  const cells = await page.locator('#fleetlist .frow[data-row="alpha-main"] .fuse .gbar').count();
  if (cells !== 3) throw new Error(`alpha-main's row has ${cells} bars, want cores, memory and disk`);
});
await check("a segment is in its box's colour, the one its row's jobs carry", async () => {
  const hue = loc => loc.evaluate(e => getComputedStyle(e).getPropertyValue("--hue").trim());
  const main = await hue(seg("alpha-main/j-run"));
  const row = await hue(page.locator('#fleetlist .frow[data-row="alpha-main"] .fbj[data-job="alpha-main/j-run"]'));
  const queued = await hue(page.locator('#fleetlist .fq[data-job="beta-docs/j-next"]'));
  const docs = await hue(seg("beta-docs/j-idle"));
  if (!main || main !== row) throw new Error(`alpha-main's segment has hue ${JSON.stringify(main)}, its row's job ${JSON.stringify(row)}`);
  if (!docs || docs !== queued) throw new Error(`beta-docs's segment has hue ${JSON.stringify(docs)}, its queued job ${JSON.stringify(queued)}`);
  const bg = loc => loc.evaluate(e => getComputedStyle(e).backgroundColor);
  if (await bg(seg("alpha-main/j-run")) === await bg(seg("free"))) throw new Error("a job is drawn like free cores");
});
await check("the queue is numbered in the order the jobs start, says why each waits, and offers Start first and Cancel", async () => {
  const order = await page.locator("#fleetlist .fq").evaluateAll(els => els.map(e => e.dataset.job));
  if (JSON.stringify(order) !== JSON.stringify(["alpha-fix/j-wait", "beta-docs/j-next"])) throw new Error(`the queue is ${JSON.stringify(order)}`);
  // Each line as drawn: its number, whose it is and what it wants, then why it waits and when it starts.
  const lines = await page.locator("#fleetlist .fq").evaluateAll(els => els.map(e => [".fqn", ".fqh", ".fqw"]
    .map(c => (e.querySelector(c) || { innerText: "" }).innerText.replace(/\s+/g, " ").trim())));
  const want = [
    ["1.", "alpha-fix · cargo nextest · wants 6 cores · waiting 2 min",
      "waiting for 6 cores (2 free) · likely to start in about 12m, when alpha-main's ci-run --full ends"],
    ["2.", "beta-docs · cargo test · wants 2 cores · waiting 40s", "an earlier job goes first"],
  ];
  if (JSON.stringify(lines) !== JSON.stringify(want)) throw new Error(`the queue reads ${JSON.stringify(lines)}, want ${JSON.stringify(want)}`);
  for (const key of order) {
    const buttons = await page.locator(`#fleetlist .fq[data-job="${key}"] button`).allInnerTexts();
    if (JSON.stringify(buttons) !== JSON.stringify(["Start first", "Cancel"])) throw new Error(`${key} offers ${JSON.stringify(buttons)}`);
  }
});
await check("each box's row carries its own jobs: running with cores and time, waiting with their place", async () => {
  const jobsOf = name => page.locator(`#fleetlist .frow[data-row="${name}"] .fbj`).evaluateAll(els => els.map(e => [e.dataset.job, e.innerText.replace(/\s+/g, " ").trim()]));
  const want = {
    "alpha-main": [["alpha-main/j-run", "ci-run --full 4 cores, 3.9 used · 6.1 GB · running 41 min · usually ends in about 12 min Stop"]],
    "alpha-fix": [["alpha-fix/j-wait", "cargo nextest 1st in the queue · wants 6 cores · waiting 2 min"]],
    "beta-docs": [["beta-docs/j-idle", "ci-wait 2 cores, 0.0 used · idle 7 min, its cores lent · 0.3 GB · running 15 min Stop"],
      ["beta-docs/j-next", "cargo test 2nd in the queue · wants 2 cores · waiting 40s"]],
    "beta-old": [],
  };
  for (const [name, lines] of Object.entries(want)) {
    const got = await jobsOf(name);
    if (JSON.stringify(got) !== JSON.stringify(lines)) throw new Error(`${name}'s row has ${JSON.stringify(got)}, want ${JSON.stringify(lines)}`);
  }
});
await check("the rail says how many jobs run and wait, and nothing when none do", async () => {
  const note = () => page.locator("#fleetnote").innerText();
  if (!(await until(async () => (await note()) === "2 running · 2 waiting"))) throw new Error(`the rail says ${JSON.stringify(await note())}`);
  const before = jobs.jobs;
  jobs.jobs = [];
  await page.evaluate(() => loadJobs());
  if (!(await until(async () => (await note()) === ""))) throw new Error(`with nothing running the rail says ${JSON.stringify(await note())}`);
  jobs.jobs = before;
  await page.evaluate(() => loadJobs());
  await until(async () => (await note()) === "2 running · 2 waiting");
});
await check("what finished is folded until opened, says how each ended and when, and stays open", async () => {
  const fold = page.locator("#fleetlist [data-finished]");
  const lines = page.locator("#fleetlist .ffinlist .fjob");
  if (await fold.getAttribute("aria-expanded") !== "false" || await lines.count()) throw new Error(`folded: ${await fold.getAttribute("aria-expanded")}, ${await lines.count()} lines shown`);
  if (flat(await fold.textContent()) !== "▸Finished in the last hour4") throw new Error(`the toggle reads ${JSON.stringify(flat(await fold.textContent()))}`);
  await fold.click();
  if (!(await until(async () => (await lines.count()) === 4))) throw new Error(`${await lines.count()} finished lines once opened, want 4`);
  const done = flat(await page.locator('#fleetlist .fjob[data-job="beta-docs/j-done"]').innerText());
  for (const want of ["cargo clippy", "Passed · 4 cores asked, 2.6 used · 1.9 GB · 3 min", "14 min ago"]) {
    if (!done.includes(want)) throw new Error(`the finished clippy has no ${JSON.stringify(want)}: ${JSON.stringify(done)}`);
  }
  // The page draws again on every reading; what the owner opened stays open.
  await page.evaluate(() => loadFleet());
  if (await page.locator("#fleetlist [data-finished]").getAttribute("aria-expanded") !== "true" || await lines.count() !== 4)
    throw new Error("the next reading folded it again");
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
  jobs.status = "skein-fleet status";   // the server's, by how the fleet runs (SKEIN-2079)
  await page.evaluate(() => loadFleet());
  if (!(await until(async () => (await pulseText()).includes("The sandbox is not answering")))) throw new Error(`the page says ${JSON.stringify(await pulseText())}`);
  const t = await pulseText();
  for (const want of ["has not come back for 2 min", "(skein-fleet status)"]) {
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
  await page.locator('#fleetlist .fbj[data-job="alpha-main/j-run"] button[data-stop]').click();
  if (!(await until(() => stops.length > 0))) throw new Error("no stop was sent");
  if (stops[0] !== "/api/fleet/jobs/alpha-main/j-run/stop POST") throw new Error(`sent ${stops[0]}`);
});
await check("a Stop or Start first the server refuses says its reason on the page, and a slow one says so", async () => {
  const refuse = why => route => route.fulfill({ status: 404, contentType: "text/plain", body: why });
  const said = () => page.locator("#fleetjobsaid").innerText();
  const stop = page.locator('#fleetlist .fbj[data-job="alpha-main/j-run"] button[data-stop]');
  const cases = [
    ["stop", refuse("alpha-main has no job j-run"), stop, "The job of alpha-main was not stopped: alpha-main has no job j-run"],
    ["front", refuse("j-next is not waiting"), page.locator('#fleetlist .fq[data-job="beta-docs/j-next"] button[data-front]'),
      "The job of beta-docs was not moved: j-next is not waiting"],
    ["stop", route => route.fulfill(json({ stopped: false })), stop,
      "The queue has not stopped the job of alpha-main yet. It does when it next looks."],
  ];
  for (const [what, answer, button, want] of cases) {
    const url = `**/api/fleet/jobs/*/*/${what}`;
    await page.route(url, answer);
    try {
      await button.click();
      if (!(await until(async () => (await page.locator("#fleetjobsaid").count()) && (await said()) === want))) {
        throw new Error(`after ${what} the page says ${JSON.stringify((await page.locator("#fleetjobsaid").count()) ? await said() : "nothing")}, want ${JSON.stringify(want)}`);
      }
    } finally { await page.unroute(url, answer); }
  }
  await stop.click();
  if (!(await until(async () => !(await page.locator("#fleetjobsaid").count())))) throw new Error(`a Stop that worked still says ${JSON.stringify(await said())}`);
});
await check("Start first asks the queue to move that job ahead of every other, and it then reads as moved", async () => {
  const later = page.locator('#fleetlist .fq[data-job="beta-docs/j-next"]');
  await later.locator("button[data-front]").click();
  if (!(await until(() => fronts.length > 0))) throw new Error("no move was sent");
  if (fronts[0] !== "/api/fleet/jobs/beta-docs/j-next/front POST") throw new Error(`sent ${fronts[0]}`);
  const order = () => page.locator("#fleetlist .fq").evaluateAll(els => els.map(e => e.dataset.job));
  if (!(await until(async () => (await order())[0] === "beta-docs/j-next"))) throw new Error(`the queue is ${JSON.stringify(await order())}`);
  const moved = flat(await later.textContent());
  if (!moved.startsWith("1.beta-docs · cargo test") || !moved.includes("moved to the front by you · an earlier job goes first")) throw new Error(`it reads ${JSON.stringify(moved)}`);
  if (await later.locator("button[data-front]").count()) throw new Error("Start first is still offered on the job it moved first");
  if (!(await page.locator('#fleetlist .fq[data-job="alpha-fix/j-wait"] button[data-front]').count())) throw new Error("the job it moved past is not offered Start first");
});
// Broken by: the page not drawing the jobs list's `unread`, which leaves the last list looking current.
await check("a queue skein cannot read is said above the jobs, which stay listed", async () => {
  jobs.unread = { says: "skein cannot read the queue of heavy jobs (parsing /x/queue.json: EOF)", fix: "make that file readable" };
  await page.evaluate(() => loadFleet());
  const words = "Skein cannot read the queue of heavy jobs (parsing /x/queue.json: EOF). To mend it, make that file readable.";
  if (!(await until(async () => (await page.locator("#fqueueunread").count()) === 1))) throw new Error("the page does not say it");
  if (flat(await page.locator("#fqueueunread").textContent()) !== words) throw new Error(`it says ${await page.locator("#fqueueunread").textContent()}`);
  if (!(await page.locator("#fleetlist .fq").count())) throw new Error("the waiting jobs left the page");
  delete jobs.unread;
  await page.evaluate(() => loadFleet());
  if (!(await until(async () => (await page.locator("#fqueueunread").count()) === 0))) throw new Error("it still says it once the queue reads again");
});
await check("at 800 px and narrower the bar and the queue fit the window and stay readable", async () => {
  for (const width of [800, 560, 420]) {
    await page.setViewportSize({ width, height: 900 });
    await page.evaluate(() => renderFleet());
    for (const sec of await page.locator("#fleetlist .fheavy").all()) {
      const sideways = await sec.evaluate(e => e.scrollWidth - e.clientWidth);
      if (sideways > 0) throw new Error(`at ${width} px ${await sec.getAttribute("aria-label")} scrolls ${sideways} px sideways`);
    }
    // Read in one pass, so a redraw between two reads cannot mix two pages.
    const fit = await page.evaluate(() => {
      const right = document.getElementById("fleetlist").getBoundingClientRect().right;
      return {
        outside: [...document.querySelectorAll("#fleetlist .fq button")].map(b => b.getBoundingClientRect())
          .filter(r => !r.width || r.left < 0 || r.right > right + 0.5).length,
        buttons: document.querySelectorAll("#fleetlist .fq button").length,
        // Each line's words get most of the width rather than a sliver beside its buttons.
        words: [...document.querySelectorAll("#fleetlist .fq .fqt")].map(t => Math.round(t.getBoundingClientRect().width)),
        // Whether a line's buttons sit under its words rather than beside them.
        under: [...document.querySelectorAll("#fleetlist .fq")].map(q =>
          q.querySelector(".fqb").getBoundingClientRect().top >= q.querySelector(".fqt").getBoundingClientRect().bottom - 0.5),
      };
    });
    // The buttons go under the words, which keep the line's width.
    if (fit.under.some(u => !u)) throw new Error(`at ${width} px a queue line's buttons are beside its words: ${JSON.stringify(fit.under)}`);
    if (fit.buttons !== 3 || fit.outside) throw new Error(`at ${width} px ${fit.outside} of ${fit.buttons} queue buttons are outside the page`);
    if (fit.words.some(w => w < 200)) throw new Error(`at ${width} px the queue's words have ${JSON.stringify(fit.words)} px`);
    // In one pass too: a locator's box is read from the element it found, and one the stream
    // redrew in between is no longer on the page.
    const bars = await page.evaluate(sels => sels.map(sel => {
      const e = document.querySelector(sel);
      return e && { width: e.getBoundingClientRect().width };
    }), ["#fleetlist .fbar:not(.fmembar)", "#fleetlist .fmembar"]);
    for (const [i, sel] of ["#fleetlist .fbar:not(.fmembar)", "#fleetlist .fmembar"].entries()) {
      if (!bars[i] || bars[i].width < 200) throw new Error(`at ${width} px ${sel} is ${JSON.stringify(bars[i])}`);
    }
    // A label that would not fit is hidden, and its segment still says it on hover.
    for (const l of await page.locator("#fleetlist .fsegl").all()) {
      const cut = await l.evaluate(e => getComputedStyle(e).visibility !== "hidden" && e.scrollWidth > e.parentElement.clientWidth);
      if (cut) throw new Error(`at ${width} px a segment's label is cut off: ${JSON.stringify(await l.innerText())}`);
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 });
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
// What would make this fail: the header drawn only when the board sends something, which it does not
// while an agent starts.
await check("... and in its header the time goes on with no word from the board", async () => {
  // The terminal and the stream draw the header at each try to connect, so here the terminal has a
  // socket that never opens, and the header is drawn for nobody but a timer.
  await page.evaluate(() => { window.__ws = window.WebSocket; window.WebSocket = class { constructor() { this.readyState = 0; } send() {} close() {} }; });
  await page.locator('#fleetlist .frow[data-row="alpha-main"] .fn').click();
  const secs = async () => Number((/starting: (\d+)s so far/.exec(await page.locator("#boxdetail").innerText().catch(() => "")) || [])[1]);
  if (!(await until(async () => (await secs()) > 0))) throw new Error(`the header: ${await page.locator("#boxhead").innerText()}`);
  // Any redraw but the clock's own would move it too, so what redraws on an event is held.
  await page.evaluate(() => {
    window.__renderAll = renderAll; renderAll = () => {};
    window.__head = renderBoxHead;
    renderBoxHead = (...a) => { if (!/events\.on/.test(new Error().stack)) window.__head(...a); };
  });
  try {
    const was = await secs();
    if (!(await until(async () => (await secs()) >= was + 2, 6000))) throw new Error(`it stays at ${await secs()}s`);
  } finally { await page.evaluate(() => { renderAll = window.__renderAll; renderBoxHead = window.__head; window.WebSocket = window.__ws; closeBox("alpha-main"); }); }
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
await closeBrowser(browser);
for (const srv of listeners) srv.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

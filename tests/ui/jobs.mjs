// The heavy jobs on /next's Fleet page, and the owner's Stop on a running job and Cancel on a
// waiting one, against the real server's queue and the shipped wrapper (SKEIN-1422, moved to /next
// by SKEIN-1732).
//
// Two boxes each run `skein-job run` as an agent would: `web-main`'s job is granted a core and runs
// a `sleep`; `api-main`'s, filed after it and asking for every core, waits. The Fleet page lists
// one running, on its box's row with the cores it holds, and the other in the queue under the cores
// bar (SKEIN-1996). Cancel on the queued line takes it out of the queue,
// and its wrapper says the owner stopped it and exits 137 without running its command. Stop on the
// running line kills its command, and its wrapper says the same and exits 137.
//
// **Why this is not part of `next-fleet.mjs`, which the swap design says to merge it with.** That
// suite fakes `/api/fleet/jobs` in the browser, because what it holds is what the page draws from
// an answer; its Stop check holds only that the press posts the right job. This one holds the other
// half, which no faked answer can: the press reaching the queue, the queue reading the stop, and
// what the agent's wrapper then says and how it exits. Merged, either the faked answer would hide
// the real queue or the real queue would make next-fleet's drawn states unfakeable.
//
// What the current cockpit had and /next's Fleet page does not, so it is not checked here: the
// pool line, the average-over pick (SKEIN-1473), and `/#jobs-<box>` opening the list narrowed to
// one box.
//
//   node tests/ui/jobs.mjs
import { chromium } from "playwright";
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
const API_TOKEN = "skein-test-" + "t".repeat(53);
const WRAPPER = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..", "..", "src", "plugin", "bin", "skein-job");
const STOPPED = "stopped by you (the owner) from the cockpit";

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "ui-jobs");
  const home = path.join(root, "home");
  const fleet = path.join(root, "fleet");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  // One job may ask for every core, so `api-main`'s, asking for all of them, waits behind
  // `web-main`'s single core whatever the machine running this has. The single core is the most a
  // job can be sure of on a shared host: a job is also held back while work outside the queue
  // keeps the machine busy (SKEIN-1430), and one asking for every core then never starts.
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "example", jobs_max_cores_per_job: 4096 }));
  fs.writeFileSync(path.join(home, "repos.json"), "[]");
  for (const box of ["web-main", "api-main"]) {
    // The box's drop-box, which the launcher makes, and its state, where its view is written.
    fs.mkdirSync(path.join(fleet, ".skein", "jobs", "requests", box), { recursive: true });
    fs.mkdirSync(path.join(home, "boxes", box, "signals"), { recursive: true });
  }
  return { root, home, fleet };
}

const fx = makeFixture();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: fx.fleet,
  },
});

// One `skein-job run` as box `box` runs it: what it says on stderr, and how it ended.
function job(box, cores, argv) {
  const env = { ...process.env, SKEIN_BOX: box, SKEIN_FLEET_ROOT: fx.fleet, SKEIN_HOME: fx.home,
    SKEIN_STATE: path.join(fx.home, "boxes", box), SKEIN_JOB_LOCK: path.join(fx.root, `${box}.lock`),
    SKEIN_JOB_UNANSWERED_SECONDS: "120" };
  delete env.SKEIN_JOB_ID;
  const child = spawn("python3", [WRAPPER, "run", "--cores", String(cores), "--", ...argv], { env, stdio: ["ignore", "ignore", "pipe"] });
  const out = { err: "", code: undefined, signal: undefined, child };
  child.stderr.on("data", d => { out.err += d; });
  child.on("exit", (code, signal) => { out.code = code; out.signal = signal; });
  return out;
}
const said = path.join(fx.root, "job-said");
const ran = path.join(fx.root, "it-ran");
const running = job("web-main", 1, ["sh", "-c", `echo $$ > ${said}.tmp && mv ${said}.tmp ${said}; exec sleep 300`]);
const jobs = [running];

const { value: check, report } = ledger();
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
const { errors, sayBlips } = erring(page, { say: (kind, text) => `${kind}: ${text}` });
const until = async (f, ms = 15000) => {
  for (let t = 0; t < ms; t += 200) { if (await f()) return true; await page.waitForTimeout(200); }
  return !!(await f());
};
const alive = pid => { try { process.kill(pid, 0); return true; } catch { return false; } };

try {
  // The queue holds this job while work outside it keeps the machine busy, so the wait is long.
  await until(() => fs.existsSync(said), 240000);
  // Filed only once the first holds its core, so it cannot be granted first.
  const waiting = job("api-main", 4096, ["touch", ran]);
  jobs.push(waiting);
  const pid = Number(fs.readFileSync(said, "utf8").trim());
  await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  // This fixture has no repo, so first run opens its walk once the boxes are read (`frAfterBoxes`);
  // wait for that, then open the Fleet page as a person would.
  await page.waitForFunction(() => FR.opened, null, { timeout: 15000 });
  await page.locator("#nav-fleet").click();
  const list = page.locator("#fleetlist");
  const waitLine = list.locator('.fq[data-job^="api-main/"]');
  const runLine = list.locator('.fbj.running[data-job^="web-main/"]');
  // **What would make this fail:** the page not reading `/api/fleet/jobs` while on the Fleet page,
  // the list not reading the tick's `fleet.json`, or one box's job left out.
  check("the Fleet page lists web-main's job running and api-main's waiting",
    await until(async () => (await runLine.locator("button[data-stop]", { hasText: "Stop" }).count()) === 1
      && (await waitLine.locator("button[data-stop]", { hasText: "Cancel" }).count()) === 1), true);
  const head = waitLine.locator(".fqh [title]");
  check("the queued line names its box and its command, and says how long it has waited", {
    where: (await head.textContent()).trim().startsWith("api-main · "),
    cmd: (await head.getAttribute("title")) === `touch ${ran}`,
    waited: / · waiting \d+(s| min)$/.test((await head.textContent()).trim()),
  }, { where: true, cmd: true, waited: true });
  check("the running line says its granted cores and how long it has run",
    /^\d+ cores?\b.* · running \d+(s| min)\b/.test((await runLine.locator(".fbjt").textContent()).trim()), true);

  // **What would make this fail:** the press not reaching the stop route, the queue not reading
  // the owner's stop, or the wrapper not reading `stopped` in its view.
  await waitLine.locator("button[data-stop]").click();
  check("Cancel on the queued line takes it off the list",
    await until(async () => (await waitLine.locator("button[data-stop]").count()) === 0), true);
  await until(async () => waiting.code !== undefined);
  check("the waiting job's wrapper says the owner stopped it, exits 137, and never ran its command", {
    code: waiting.code, said: waiting.err.includes(`${STOPPED}; the command did not run`), ran: fs.existsSync(ran),
  }, { code: 137, said: true, ran: false });

  // **What would make this fail:** the stop not killing what is under the wrapper, killing the
  // wrapper too (it then ends by a signal and says nothing), or the wrapper not looking for the
  // owner's mark after its command was killed.
  check("the running job's command is alive before the stop", alive(pid), true);
  await runLine.locator("button[data-stop]").click();
  check("Stop on the running line takes it off the list",
    await until(async () => (await runLine.locator("button[data-stop]").count()) === 0), true);
  await until(async () => running.code !== undefined || running.signal !== undefined);
  check("the running job's wrapper says the owner stopped it and exits 137", {
    code: running.code, signal: running.signal ?? null, said: running.err.includes(`${STOPPED}; its processes were killed`),
  }, { code: 137, signal: null, said: true });
  check("its command is gone", await until(async () => !alive(pid), 5000), true);
  check("with nothing left running or waiting, the page says so and how a box queues work", {
    running: (await list.locator(".fheavy:not(.fmemory) .fscale .dim").textContent()).trim(),
    waiting: (await list.locator(".note", { hasText: /^Nothing waiting\.$/ }).count()),
    how: (await list.locator(".fhtitle", { hasText: "skein-job run" }).count()),
  }, { running: "no heavy job is running", waiting: 1, how: 1 });

  sayBlips();
  check("the page raised no errors", errors, []);
} catch (e) {
  check("the suite could run at all", String((e && e.message) || e), "it ran");
}

await browser.close();
for (const j of jobs) if (j.code === undefined && !j.signal) try { j.child.kill("SIGKILL"); } catch {}
const failed = report();
const readOr = f => { try { return fs.readFileSync(f, "utf8"); } catch (e) { return `(${e.code})`; } };
if (failed.length) console.log(`\nserver log:\n${log()}\nweb-main's wrapper:\n${running.err}\napi-main's wrapper:\n${jobs[1] ? jobs[1].err : "(never started)"}`
  + `\nthe queue:\n${readOr(path.join(fx.home, "jobs", "queue.json"))}\nthe jobs list:\n${readOr(path.join(fx.home, "jobs", "fleet.json"))}`
  );
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 });
process.exit(failed.length || leftRunning.length ? 1 : 0);

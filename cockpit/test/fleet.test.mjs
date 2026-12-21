import { test } from "node:test";
import assert from "node:assert/strict";
import { fleetCpuGauge, fleetEnd, fleetGb, fleetJobs, fleetReconcilers, fleetRows, fleetSandbox, fleetSpan, fleetSummary } from "../src/fleet.mjs";
import { boxEngineState } from "../src/boxview.mjs";
import { groupOf, labelOf } from "../src/groups.mjs";
import { railDot } from "../src/rail.mjs";

const GIB = 1073741824;

// What would make it fail: the gauge drawn from `load1` (the old reading), a missing reading drawn
// as an idle machine, or the bar not measured against the machine's cores.
test("the rail's CPU gauge is the cores in use now, and says so when there is no reading", () => {
  const g = fleetCpuGauge({ cpus: 8, cpu_busy: 2, load1: 7.5 });
  assert.equal(g.value, "2.0/8 cores");
  assert.equal(g.pct, 25);
  assert.equal(g.none, false);
  assert.match(g.hint, /in use over the last 2 seconds/);
  assert.doesNotMatch(g.hint, /load/);
  const unread = fleetCpuGauge({ cpus: 8, load1: 7.5 });
  assert.equal(unread.none, true);
  assert.equal(unread.value, "no reading");
  assert.equal(fleetCpuGauge(null).none, true);
  assert.equal(fleetCpuGauge({ cpus: 4, cpu_busy: 9 }).pct, 100, "a bar never runs past its end");
});

// The loops skein runs by itself (SKEIN-1523), as `reconcile::Status` sends them. Fails on: a
// failure said without its own words, or without how many in a row; one that never finished a pass
// read as ok; the time since the last pass taken from its start rather than its end.
test("each loop skein runs by itself says how its last pass went, in its own words, and when", () => {
  const now = Date.parse("2026-12-15T12:00:00Z");
  const got = fleetReconcilers([
    { name: "logins", keeps: "a working agent login in every place that has none", last: "ok", failures: 0,
      last_started: "2026-12-15T11:50:00Z", last_ended: "2026-12-15T11:59:20Z" },
    { name: "browsers", keeps: "each box's browser request fetched or refused", last: "failed", failures: 3,
      error: "the fleet sandbox did not answer", last_ended: "2026-12-15T11:58:00Z" },
    { name: "pairs", keeps: "granted", last: "failed", failures: 1, error: "no token" , last_ended: "2026-12-15T11:59:59Z" },
    { name: "fresh", keeps: "x", last: null, running: true },
    { name: "idle", keeps: "y", last: null, running: false },
  ], now);
  assert.deepEqual(got.map(r => [r.name, r.said, r.tone, r.ago]), [
    ["logins", "ok", "pass", "40s ago"],
    ["browsers", "failed (3 times in a row): the fleet sandbox did not answer", "fail", "2 min ago"],
    ["pairs", "failed: no token", "fail", "1s ago"],
    ["fresh", "running its first pass", "", ""],
    ["idle", "not run yet", "", ""],
  ]);
  assert.equal(got[0].keeps, "a working agent login in every place that has none");
  assert.deepEqual(fleetReconcilers(null, now), []);
});

// A loop on a clock of its own is on the registry too (SKEIN-1523), with its last pass like any
// other and why it runs by itself. Fails on: its reason dropped, a missing reason drawn as
// "undefined", or its last pass not said as another reconciler's is.
test("a loop on a clock of its own says its last pass and why it runs by itself", () => {
  const now = Date.parse("2026-12-15T10:00:00Z");
  const got = fleetReconcilers([
    { name: "docker", keeps: "dockerd running", last: "ok", last_ended: "2026-12-15T09:59:55Z", why: "a look waits out dockerd's grace" },
    { name: "logins", keeps: "a login", last: "ok", last_ended: "2026-12-15T09:59:20Z" },
  ], now);
  assert.deepEqual(got.map(r => [r.name, r.said, r.ago, r.why]), [
    ["docker", "ok", "5s ago", "a look waits out dockerd's grace"],
    ["logins", "ok", "40s ago", ""],
  ]);
});

test("sizes and spans read as a person would say them", () => {
  assert.deepEqual([1024, 1536, 12 * 1024, 204800].map(fleetGb), ["1", "1.5", "12", "200"]);
  assert.deepEqual([40, 125, 3600, 3725].map(fleetSpan), ["40s", "2 min", "1 h", "1 h 2 min"]);
});

// What would make it fail: repos counted per box rather than once, or the sandbox's figures left out.
test("the subtitle counts boxes and repos and says what the sandbox has", () => {
  const boxes = [{ repo: "web" }, { repo: "web" }, { repo: "api" }];
  assert.equal(fleetSummary(boxes, { cpus: 11, mem_total: 32768, disk_total: 204800 }),
    "3 boxes · 2 repos · sandbox of 11 cores, 32 GB, 200 GB disk");
  assert.equal(fleetSummary([{ repo: "" }], null), "1 box · 0 repos");
});

const boxes = [
  { name: "quiet", repo: "web", branch: "docs", state: "ended", task: "", headline: "Opened PR 412", age: "25m" },
  { name: "busy", repo: "web", branch: "main", state: "working", task: "Running the suite", age: "2h" },
  { name: "asks", repo: "api", branch: "fix", state: "needs-input", headline: "staging or the stub?", age: "4m" },
  { name: "gone", repo: "api", branch: "old", state: "stale", age: "6d" },
];
const loads = [
  { name: "busy", cores: 3.9, mem_anon: 6 * GIB, mem_cache: 2 * GIB, pids: 300, disk_mb: 11 * 1024, disk_limit_mb: 12 * 1024 },
  { name: "asks", cores: 0.1, mem_anon: GIB, mem_cache: 0, pids: 20, disk_mb: 9 * 1024, disk_limit_mb: null },
  { name: "quiet", cores: 0, mem_anon: GIB / 2, mem_cache: 0, pids: 9, disk_mb: 0, disk_limit_mb: null },
];
const res = { cpus: 12, mem_total: 32768, workload_max: 24576, disk_total: 100 * 1024 };

// The words the server sends for what a box's turn-state writers say, and for its liveness, each
// grouped, coloured and sorted as before `done` went (SKEIN-1523): needs-you first, then work, then
// what is quiet, then stopped. Each box is named by its word, so the order within a group is the
// word's. Fails on: a group's place in FLEET_STATE_ORDER moved or dropped with `done`, a word's group
// or tone changed, or a word's rail dot changed.
test("the words a box's writers say group, colour and sort as they did", () => {
  const words = ["stale", "idle", "ended", "live", "compacting", "working", "waiting", "needs-input", "error"];
  const rows = fleetRows(words.map(w => ({ name: w, state: w })), [], null, { groupOf, labelOf });
  assert.deepEqual(rows.map(r => [r.name, r.group, r.tone]), [
    ["error", "error", "attn"],
    ["needs-input", "attn", "wait"],
    ["waiting", "waiting", "wait"],
    ["compacting", "working", "work"],
    ["live", "working", "work"],
    ["working", "working", "work"],
    ["ended", "ended", ""],
    ["idle", "idle", ""],
    ["stale", "stale", "stop"],
  ]);
  assert.deepEqual([...words, "not-reporting"].map(w => [w, railDot(w, groupOf)]), [
    ["stale", "stop"], ["idle", "done"], ["ended", "done"], ["live", "work"], ["compacting", "work"],
    ["working", "work"], ["waiting", "done"], ["needs-input", "wait"], ["error", "attn"], ["not-reporting", "quiet"],
  ]);
});

// What would make it fail: the load joined to the wrong box, memory drawn from the cache, the disk
// bar not against the box's share when it has one, a stopped or unmeasured box drawn at zero rather
// than blank, or the order not needs-you first and stopped last.
test("each box's row joins its load by name and leaves blank what nothing measured", () => {
  const rows = fleetRows(boxes, loads, res, { groupOf, labelOf });
  assert.deepEqual(rows.map(r => r.name), ["asks", "busy", "quiet", "gone"]);
  const busy = rows.find(r => r.name === "busy");
  assert.equal(busy.where, "web · main");
  assert.equal(busy.doing, "Running the suite");
  assert.equal(busy.cpu.text, "3.9");
  assert.equal(Math.round(busy.cpu.pct), 33, "3.9 of 12 cores");
  assert.equal(busy.mem.text, "6 GB", "the memory it holds, not the cache");
  assert.equal(busy.mem.pct, 25, "against the 24 GB the boxes share");
  assert.equal(busy.disk.text, "11 / 12 GB");
  assert.equal(Math.round(busy.disk.pct), 92, "against its own share");
  const asks = rows.find(r => r.name === "asks");
  assert.equal(asks.label, "needs you");
  assert.equal(asks.doing, "staging or the stub?");
  assert.equal(asks.disk.pct, 9, "no share: against the shared disk");
  const quiet = rows.find(r => r.name === "quiet");
  assert.equal(quiet.cpu.text, "0.0", "measured idle is a figure");
  assert.equal(quiet.disk, null, "no bytes counted is not a figure");
  const gone = rows.find(r => r.name === "gone");
  assert.equal(gone.label, "stopped");
  assert.deepEqual([gone.cpu, gone.mem, gone.disk], [null, null, null]);
  const byRepo = fleetRows(boxes, loads, res, { groupOf, labelOf, by: "repo" });
  assert.deepEqual(byRepo.map(r => r.name), ["asks", "gone", "busy", "quiet"]);
});

// SKEIN-1381. What would make it fail: the hint not read from `engine_health`, said for "stale" (a
// mod that loaded and went quiet, which the `not-reporting` state already says) or for no key (a
// box with no session yet, or its mod loaded), or the state and its word changed by it.
test("a box whose session started without skein's mod says so on its hint line, and only that", () => {
  const rowOf = b => fleetRows([b], [], res, { groupOf, labelOf, engineState: boxEngineState, now: 0 })[0];
  const bare = { name: "plain", repo: "web", state: "waiting", task: "", age: "3m" };
  const without = rowOf({ ...bare, engine_health: "absent" });
  assert.match(without.hint, /^Mod not loaded: /);
  assert.match(without.hint, /read from the box's screen/);
  assert.equal(without.label, rowOf(bare).label, "the state's word is the hooks' and the screen's");
  assert.equal(without.group, rowOf(bare).group);
  assert.equal(rowOf(bare).hint, "", "no session yet, or the mod loaded");
  assert.equal(rowOf({ ...bare, engine_health: "stale" }).hint, "", "a mod gone quiet is the state's to say");
  const starting = rowOf({ ...bare, state: "starting", engine_health: "absent", start: { step: "s", doing: "Cloning", number: 2, of: 7 } });
  assert.equal(starting.hint, "Step 2 of 7: Cloning", "a start's step is the line it has");
});

// SKEIN-1892. What would make it fail: the hint not read from `resume_failed`, a hint that was
// there already replaced by it rather than followed by it, or the state and its word changed by it.
test("a box whose resume failed says so on its hint line, after what else is there", () => {
  const rowOf = b => fleetRows([b], [], res, { groupOf, labelOf, engineState: boxEngineState, now: 0 })[0];
  const bare = { name: "plain", repo: "web", state: "waiting", task: "", age: "3m" };
  const resumed = rowOf({ ...bare, resume_failed: 1 });
  assert.equal(resumed.hint, "New conversation: claude --continue exited 1, so the earlier one was not "
    + "reopened and anything it scheduled did not come back.");
  assert.equal(resumed.label, rowOf(bare).label, "the state's word is the new session's");
  assert.equal(resumed.group, rowOf(bare).group);
  const both = rowOf({ ...bare, engine_health: "absent", resume_failed: 1 });
  assert.match(both.hint, /^Mod not loaded: .*\. New conversation: claude --continue exited 1,/);
});

// SKEIN-1901. What would make it fail: the hint not read from `signals`, the workshop box given a
// line of alarm it should not have, the launcher's `no-skein` read out as a word, or a hint that was
// there already replaced rather than followed.
test("a box outside the signal wall says so on its hint line, and the workshop box does not", () => {
  const rowOf = b => fleetRows([b], [], res, { groupOf, labelOf, engineState: boxEngineState, now: 0 })[0];
  const bare = { name: "plain", repo: "web", state: "waiting", task: "", age: "3m" };
  const head = "Outside the signal wall: anything in this box can stop or kill skein and every other box.";
  assert.equal(rowOf({ ...bare, signals: "unscoped no-skein" }).hint,
    `${head} There was no skein in the fleet's .skein folder when it started; install skein again, then restart this box.`);
  assert.equal(rowOf({ ...bare, signals: "unscoped this kernel's Landlock is ABI 5, and scoping signals needs ABI 6 (Linux 6.12)" }).hint,
    `${head} This kernel's Landlock is ABI 5, and scoping signals needs ABI 6 (Linux 6.12).`);
  assert.equal(rowOf({ ...bare, signals: "workshop" }).hint, "", "the workshop box is outside the wall by design");
  assert.equal(rowOf({ ...bare, signals: "scoped" }).hint, "");
  assert.equal(rowOf(bare).hint, "", "a stopped box has no word, and is not read as either");
  // SKEIN-1915: a running box whose launcher did not say is not read as behind the wall.
  assert.equal(rowOf({ ...bare, signals: "unrecorded" }).hint,
    "Not known to be behind the signal wall: this box started before skein recorded which side "
    + "of the wall a box is on. Its next start puts it behind it.");
  const both = rowOf({ ...bare, resume_failed: 1, signals: "unscoped no-skein" });
  assert.match(both.hint, /^New conversation: .*\. Outside the signal wall: /);
});

// SKEIN-1523, "unattended jobs are visible". What would make it fail: the hint not read from the
// row's `unattended_job`, its time not aged from `since` by `now`, the count ignored, or a hint that
// was there already replaced rather than followed.
test("a box whose heavy jobs run with no turn on says so on its hint line", () => {
  const now = Date.parse("2026-12-15T10:12:00Z");
  const rowOf = b => fleetRows([b], [], res, { groupOf, labelOf, engineState: boxEngineState, now })[0];
  const bare = { name: "plain", repo: "web", state: "waiting", task: "", age: "3m" };
  const job = { short: "cargo test", since: "2026-12-15T10:00:00Z", count: 1 };
  assert.equal(rowOf({ ...bare, unattended_job: job }).hint,
    "A heavy job is still running though its agent's turn has ended: cargo test, for 12 min.");
  assert.equal(rowOf({ ...bare, unattended_job: { ...job, count: 3 } }).hint,
    "3 heavy jobs are still running though its agent's turn has ended; the longest-running is cargo test, for 12 min.");
  assert.equal(rowOf({ ...bare, unattended_job: { ...job, since: "" } }).hint,
    "A heavy job is still running though its agent's turn has ended: cargo test.", "no time is said rather than a wrong one");
  assert.equal(rowOf(bare).hint, "", "no job, no line");
  const both = rowOf({ ...bare, resume_failed: 1, unattended_job: job });
  assert.match(both.hint, /^New conversation: .*\. A heavy job is still running/);
});

// SKEIN-1923. What would make it fail: the hint not read from a running row's `failure` and
// `start`, a failed or starting box given it as well as its own step (it says its start its own
// way), a hint that was there already replaced rather than followed, or the state changed by it.
test("a running box whose last start did not finish says so on its hint line", () => {
  const rowOf = b => fleetRows([b], [], res, { groupOf, labelOf, engineState: boxEngineState, now: 0 })[0];
  const bare = { name: "plain", repo: "web", state: "waiting", task: "", age: "3m" };
  const start = { step: "provision", doing: "Installing the kit, the hooks and approved packages", number: 6, of: 7 };
  const failure = "the kit could not be installed\n       plain IS running — its session and namespace came up";
  const unfinished = rowOf({ ...bare, failure, start });
  assert.equal(unfinished.hint, "Unfinished start: its last start stopped at step 6 of 7 (Installing the kit, "
    + "the hooks and approved packages), so its hooks may not report what it is doing. Restart the whole box "
    + "to run that step again.");
  assert.equal(unfinished.label, rowOf(bare).label, "the state's word is the box's own");
  assert.equal(unfinished.group, rowOf(bare).group);
  assert.equal(rowOf(bare).hint, "");
  assert.equal(rowOf({ ...bare, start }).hint, "", "a step with no failure is not an unfinished start");
  const failed = rowOf({ ...bare, state: "failed", failure, start });
  assert.doesNotMatch(failed.hint, /Unfinished start/, "a failed box says its start its own way");
  const both = rowOf({ ...bare, failure, start, resume_failed: 1 });
  assert.match(both.hint, /^Unfinished start: .*again\. New conversation: /);
});

// Rows spelled as `jobs::FleetView` serialises them.
const view = {
  at: "2026-12-09T12:00:00Z", cores: 11, granted: 5, free: 0, lent: 1, running: true,
  jobs: [
    { box: "master", repo: "synapse", id: "a", class: "ci", short: "ci-run --full", command: "ci-run --full", state: "granted",
      cores: 4, min: 4, granted_cores: 4, using: 3.9, mem_mib: 6246, mem_measured: true, reason: "", secs: 2460, expect_secs: 3180 },
    { box: "three", repo: "synapse", id: "b", class: "test", short: "cargo nextest", command: "cargo nextest run", state: "waiting",
      cores: 8, min: 8, granted_cores: 0, mem_mib: 2048, position: 1, reason: "waiting for 8 cores (6 free)", secs: 90, start_secs: 720 },
    { box: "main", repo: "slate", id: "c", class: "build", short: "npm run", command: "npm run build", state: "waiting",
      cores: 2, min: 2, granted_cores: 0, mem_mib: 9216, position: 2, reason: "memory: needs ~9 GB, 7 GB free", secs: 30 },
  ],
  finished: [
    { box: "calm-heron", repo: "skein", id: "d", short: "cargo clippy", command: "cargo clippy --all-targets", state: "done",
      cores: 4, granted_cores: 4, secs: 182, ended_secs: 840, used: { avg_cores: 2.6, peak_mem_mib: 1946, secs: 182 } },
    { box: "swift-otter", repo: "synapse", id: "e", short: "cargo test", state: "stopped", cores: 4, granted_cores: 0, secs: 20, ended_secs: 30 },
  ],
};

// What would make it fail: a waiting job's rough start or place left out, a running job's usual end
// missing, a finished job's use or how long ago left out, or the finished jobs read from `jobs`.
test("the heavy jobs column says what runs, when each waiting job starts, and what finished", () => {
  const j = fleetJobs(view);
  assert.equal(j.head, "5 of 11 cores granted, 1 lent");
  assert.deepEqual(j.running.map(r => r.line), ["4 cores granted, 3.9 used · 6.1 GB · 41 min · usually ends in about 12 min"]);
  assert.equal(j.running[0].where, "master · synapse");
  assert.deepEqual(j.waiting.map(r => [r.first, r.line]), [
    ["1st", "waiting for 8 cores (6 free) · starts when master's ci-run --full ends, in about 12 min · waiting 2 min"],
    ["2nd", "memory: needs ~9 GB, 7 GB free · waiting 30s"],
  ]);
  assert.deepEqual(j.finished.map(r => [r.cmd, r.line, r.ago]), [
    ["cargo clippy", "Ended · 4 cores asked, 2.6 used · 1.9 GB · 3 min", "14 min ago"],
    ["cargo test", "Stopped by you · 4 cores asked · 20s", "30s ago"],
  ]);
  assert.equal(j.stale, false);
  assert.equal(fleetJobs({ running: false }).stale, true);
  assert.deepEqual(fleetJobs(null), { head: "", running: [], waiting: [], finished: [], stale: false });
});

// Jobs between machines (SKEIN-1744): a job of this machine's running on another is running, on
// that machine, with Stop, and is not waiting; another machine's job running here is named as whose
// it is. What would make it fail: a sent job left among the waiting (it reads "waiting", with Cancel),
// its machine not said, or a visiting job named after its visiting box rather than where it came from.
test("a job on another machine is running there, and another machine's job here says whose it is", () => {
  const j = fleetJobs({ jobs: [
    { box: "synapse-amber", repo: "synapse", id: "j1", short: "cargo test", state: "sent", on: "mini-01", cores: 4, secs: 250 },
    { box: "visiting-f1ee7abc-amber", repo: "visiting-f1ee7abc-synapse", id: "j2", short: "cargo build", state: "granted",
      from: "from m3-max · synapse/amber", cores: 2, granted_cores: 2, secs: 30 },
  ] });
  assert.deepEqual(j.waiting, []);
  assert.deepEqual(j.running.map(r => [r.id, r.line, r.where]), [
    ["j2", "2 cores granted · 30s", "from m3-max · synapse/amber"],
    ["j1", "on mini-01 · 4 min", "synapse-amber · synapse"],
  ]);
});

// The owner's move to the front (SKEIN-1890). What would make it fail: a moved job's line not
// saying so, Move to front offered on a job already moved and first (it does nothing there), or not
// offered on a waiting job that is not, including one moved and since overtaken by a later move.
test("a job the owner moved to the front says so, and Move to front is offered where it does something", () => {
  const j = fleetJobs({ jobs: [
    { box: "web", repo: "web", id: "j1", short: "cargo test", state: "waiting", fronted: true, position: 1, cores: 2, secs: 30 },
    { box: "api", repo: "api", id: "j2", short: "cargo build", state: "waiting", fronted: true, position: 2, cores: 2, secs: 60 },
    { box: "api", repo: "api", id: "j3", short: "make", state: "waiting", position: 3, reason: "an earlier job goes first", cores: 1, secs: 90 },
  ] });
  assert.deepEqual(j.waiting.map(w => [w.id, w.line, w.front]), [
    ["j1", "moved to the front by you · needs 2 cores · waiting 30s", false],
    ["j2", "moved to the front by you · needs 2 cores · waiting 1 min", true],
    ["j3", "an earlier job goes first · waiting 2 min", true],
  ]);
});

// SKEIN-1633's exit status on a finished job. Fails on: a done job with an exit read as "Ended", a
// non-zero exit read as passed, the exit believed on a stopped job, or a done job without one
// claimed to have passed.
test("a finished job says whether it passed, failed with its exit, was stopped, or only ended", () => {
  const ended = fin => fleetJobs({ finished: fin.map((f, i) => ({ box: "b", id: `j${i}`, cores: 1, secs: 5, ...f })) })
    .finished.map(r => [r.end, r.tone, r.line.split(" · ")[0]]);
  assert.deepEqual(ended([
    { state: "done", exit: 0 },
    { state: "done", exit: 2 },
    { state: "stopped" },
    { state: "stopped", exit: 0 },
    { state: "done" },
  ]), [
    ["Passed", "pass", "Passed"],
    ["Failed (exit 2)", "fail", "Failed (exit 2)"],
    ["Stopped by you", "", "Stopped by you"],
    ["Stopped by you", "", "Stopped by you"],
    ["Ended", "", "Ended"],
  ]);
  const one = fleetJobs({ finished: [{ box: "b", id: "j", state: "done", exit: 101, cores: 2, secs: 65 }] }).finished[0];
  assert.equal(one.rest, "2 cores asked · 1 min");
  assert.equal(fleetEnd({ state: "cancelled" }).word, "Cancelled");
});

// SKEIN-1629 on the Fleet page. Each of these falls to `stale` in the groups, so without
// `engineState` a failed start sorted last as "stopped" with its figures blanked. Fails on: the
// row's word, doing or hint not read from `boxEngineState`, a failed box not sorted with what needs
// you, or a starting box's measured figures blanked as if it were stopped.
test("a starting, failed or quiet box is said as what it is, sorted by what it means, and measured", () => {
  const NOW = Date.parse("2026-12-10T12:00:00Z");
  const clone = { step: "clone", doing: "Cloning the repo into the box", number: 3, of: 7 };
  const rows = fleetRows([
    ...boxes,
    { name: "new", repo: "web", state: "starting", start: clone },
    { name: "broke", repo: "web", state: "failed", failure: "no space left on device",
      start: { ...clone, what_to_do: "Check that the branch exists, then start it again." } },
    { name: "hush", repo: "api", state: "not-reporting", engine_seen: "2026-12-10T11:56:00Z" },
  ], [...loads, { name: "new", cores: 1.5, mem_anon: GIB, mem_cache: 0, pids: 4, disk_mb: 0, disk_limit_mb: null }],
  res, { groupOf, labelOf, engineState: boxEngineState, now: NOW });
  assert.deepEqual(rows.map(r => r.name), ["broke", "asks", "busy", "new", "quiet", "hush", "gone"]);
  const by = n => rows.find(r => r.name === n);
  assert.deepEqual([by("broke").label, by("broke").tone, by("broke").doing],
    ["failed to start", "attn", "no space left on device"]);
  assert.equal(by("broke").hint, "Stopped at step 3 of 7: Cloning the repo into the box. Check that the branch exists, then start it again.");
  assert.deepEqual([by("new").label, by("new").doing, by("new").cpu && by("new").cpu.text],
    ["starting", "Step 3 of 7: Cloning the repo into the box", "1.5"]);
  assert.deepEqual([by("hush").label, by("hush").tone, by("hush").doing],
    ["not reporting", "stop", "Its agent last reported 4 min ago"]);
  assert.deepEqual([by("gone").label, by("busy").tone, by("busy").hint], ["stopped", "work", ""]);
});

// SKEIN-2005 on the Fleet page: a box whose agent has not started is said as that, with what it
// waits on as its "Doing now", sorted with what needs you, and measured, since it is up. Fails if
// the groups do not know the state (it sorts last as "stopped" with its figures blanked), or the
// row's words are not the headline the server wrote.
test("a box whose agent has not started says what it waits on, needs you, and is measured", () => {
  const login = "Its agent is waiting for you to sign in: open its terminal and sign in to Claude there.";
  const rows = fleetRows([
    ...boxes,
    { name: "held", repo: "web", state: "not-started", headline: login },
  ], [...loads, { name: "held", cores: 0.2, mem_anon: GIB, mem_cache: 0, pids: 3, disk_mb: 0, disk_limit_mb: null }],
  res, { groupOf, labelOf, engineState: boxEngineState, now: 0 });
  const held = rows.find(r => r.name === "held");
  assert.deepEqual([held.label, held.tone, held.doing, held.group], ["not started", "wait", login, "attn"]);
  assert.equal(held.cpu && held.cpu.text, "0.2");
  assert.ok(rows.findIndex(r => r.name === "held") < rows.findIndex(r => r.name === "busy"), "it sorts with what needs you");
});

// SKEIN-1613. What would make each fail: the stall not outranking a pause that is over, the
// unanswered read said as nothing, several pauses said as only the newest, or a quiet sandbox
// given a notice.
test("a sandbox that is not answering says so, with how long and what to check", () => {
  const s = fleetSandbox({ answered: true, sandbox: { stalled_secs: 95, recent: [{ kind: "paused", secs: 40, ago_secs: 600 }] } });
  assert.equal(s.tone, "attn");
  assert.equal(s.title, "The sandbox is not answering");
  assert.match(s.text, /has not come back for 2 min\. Until it does, no job starts or ends/);
  assert.match(s.todo, /still running \(sbx ls\)/);
  const unread = fleetSandbox({ answered: false, sandbox: { stalled_secs: null, recent: [] } });
  assert.equal(unread.tone, "attn");
  assert.match(unread.text, /could not read the heavy jobs from the sandbox within 2 seconds/);
});

test("a pause that is over is said once in the past tense, and many are counted", () => {
  const one = fleetSandbox({ answered: true, sandbox: { stalled_secs: null, recent: [{ kind: "paused", secs: 250, until: "x", ago_secs: 720 }] } });
  assert.equal(one.tone, "");
  assert.equal(one.title, "The sandbox was paused for 4 min, 12 min ago");
  assert.match(one.todo, /computer sleeping/);
  const many = fleetSandbox({ answered: true, sandbox: { stalled_secs: null, recent: [
    { kind: "paused", secs: 20, ago_secs: 30 }, { kind: "paused", secs: 25, ago_secs: 300 }, { kind: "paused", secs: 1800, ago_secs: 1200 },
  ] } });
  assert.equal(many.title, "The sandbox was paused 3 times in the last hour");
  assert.match(many.text, /^31 min in all, most recently for 20s, 30s ago\./);
  const stall = fleetSandbox({ answered: true, sandbox: { stalled_secs: null, recent: [{ kind: "stalled", secs: 130, ago_secs: 60 }] } });
  assert.equal(stall.title, "The sandbox did not answer for 2 min, 1 min ago");
  assert.match(stall.text, /answers again now/);
  assert.equal(fleetSandbox({ answered: true, sandbox: { stalled_secs: null, recent: [] } }), null);
  assert.equal(fleetSandbox({}), null, "a server that predates the pulse shows nothing");
  assert.equal(fleetSandbox(null), null);
});

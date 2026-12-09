import { test } from "node:test";
import assert from "node:assert/strict";
import { fleetCpuGauge, fleetGb, fleetJobs, fleetRows, fleetSpan, fleetSummary } from "../src/fleet.mjs";
import { groupOf, labelOf } from "../src/groups.mjs";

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
  { name: "quiet", repo: "web", branch: "docs", state: "done", task: "", headline: "Opened PR 412", age: "25m" },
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

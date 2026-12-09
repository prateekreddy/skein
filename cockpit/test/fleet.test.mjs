import { test } from "node:test";
import assert from "node:assert/strict";
import { fleetCpuGauge } from "../src/fleet.mjs";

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

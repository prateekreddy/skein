import { strict as assert } from "node:assert";
import { test } from "node:test";
import { groupOf } from "../src/groups.mjs";
import { railDot, tabDot } from "../src/rail.mjs";
import { fleetCpuGauge, fleetMemGauge } from "../src/fleet.mjs";
import { railStrip, tabsThatFit } from "../src/narrow.mjs";

// Screen 16: the rail folded to a 52px strip, and the one-row tab strip with "+N".

const dotOf = s => railDot(s, groupOf);
const tabDotOf = b => tabDot(b, true, dotOf);
const BOXES = [
  { name: "alpha-main", state: "working" },
  { name: "alpha-spike", state: "needs-input" },
  { name: "beta-main", state: "working" },
];
const RES = { cpus: 10, cpu_busy: 5.6, mem_used: 21 * 1024, mem_total: 32 * 1024, disk_used: 190 * 1024, disk_total: 200 * 1024 };

// What would make it fail: a dot per box rather than per open tab, the tabs' order lost, a tab whose
// box is gone dropped rather than drawn stopped, or the count not the one passed.
test("the strip has the Inbox's count and one dot per open box, in the tabs' order", () => {
  const s = railStrip({ count: 6, tabs: ["alpha-spike", "alpha-main", "gone"], boxes: BOXES, res: RES, cpu: fleetCpuGauge(RES), mem: fleetMemGauge(RES), tabDotOf });
  assert.equal(s.count, 6);
  assert.deepEqual(s.dots, [{ name: "alpha-spike", dot: "wait" }, { name: "alpha-main", dot: "work" }, { name: "gone", dot: "stop" }]);
});

// What would make it fail: the gauges read from the wrong fields, a fraction not rounded to a whole
// percentage, a missing reading drawn as 0%, or the hot mark not at 80%.
test("the three gauges are CPU, memory and disk as whole percentages, and a missing one says so", () => {
  const s = railStrip({ count: 0, tabs: [], boxes: BOXES, res: RES, cpu: fleetCpuGauge(RES), mem: fleetMemGauge(RES), tabDotOf });
  assert.deepEqual(s.gauges.map(g => [g.key, g.text, g.hot]), [["CPU", "56%", false], ["Mem", "66%", false], ["Disk", "95%", true]]);
  assert.equal(s.gauges[1].hint, "Mem: 21.0/32.0 GB");
  assert.equal(s.gauges[1].text, `${Math.round(fleetMemGauge(RES).pct)}%`, "the strip's figure is the rail's gauge");
  const none = railStrip({ count: 0, tabs: [], boxes: [], res: null, cpu: fleetCpuGauge(null), mem: fleetMemGauge(null), tabDotOf });
  assert.deepEqual(none.gauges.map(g => g.text), ["–", "–", "–"]);
  assert.equal(none.gauges[0].hint, "CPU: no reading");
});

// What would make it fail: "+N" added when everything fits, the room for "+N" not kept once it is
// needed, the order changed, or the open tab left out when it falls past the edge.
test("the tabs that fit are kept in order, the open one always among them, and the rest are counted", () => {
  assert.deepEqual(tabsThatFit([100, 100, 100], 300, 40), { shown: [0, 1, 2], more: 0 });
  assert.deepEqual(tabsThatFit([100, 100, 100, 100], 300, 40), { shown: [0, 1], more: 2 });
  assert.deepEqual(tabsThatFit([100, 100, 100, 100], 300, 40, 3), { shown: [0, 3], more: 2 });
  assert.deepEqual(tabsThatFit([100, 100, 100, 100], 300, 40, 1), { shown: [0, 1], more: 2 });
  assert.deepEqual(tabsThatFit([500, 100], 300, 40, 0), { shown: [0], more: 1 });
  assert.deepEqual(tabsThatFit([], 300, 40), { shown: [], more: 0 });
});

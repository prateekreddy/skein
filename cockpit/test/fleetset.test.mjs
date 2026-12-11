import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  FLEETSET_ROWS, FLEETSET_PLUGIN_SAVED, fleetBrowserUse, fleetHostLine, fleetLimitsApplied,
  fleetMachineSub, fleetSaveRefused, fleetSetRows, fleetSetSaid, fleetSetWrite,
} from "../src/fleetset.mjs";

test("this machine's two switches read as a fresh install has them, and each saves alone", () => {
  // Fails if Holds repos and boxes reads as off when the server leaves it out (it is on for a
  // fresh install), Takes jobs as on, either is missing from the page, or a save sends more than
  // its own key.
  const rows = fleetSetRows({});
  const by = k => rows.find(r => r.key === k);
  assert.equal(by("holds_repos").value, true);
  assert.equal(by("takes_jobs").value, false);
  assert.equal(by("holds_repos").label, "Holds repos and boxes");
  assert.equal(by("takes_jobs").label, "Takes jobs from other machines");
  assert.equal(fleetSetRows({ holds_repos: false }).find(r => r.key === "holds_repos").value, false);
  assert.equal(fleetSetRows({ takes_jobs: true }).find(r => r.key === "takes_jobs").value, true);
  assert.deepEqual(fleetSetWrite("holds_repos", false), { body: { holds_repos: false } });
  assert.deepEqual(fleetSetWrite("takes_jobs", true), { body: { takes_jobs: true } });
});

test("Holds off refused over held repos says the server's sentence and hands back the repos", () => {
  // Fails if the 409's JSON is shown raw, its repos are dropped, or another refusal is read as
  // naming repos.
  const body = JSON.stringify({ error: "mini-01 holds web, so it cannot be set to hold no repos.", repos: ["web"] });
  assert.deepEqual(fleetSaveRefused(409, body), { said: "Not saved: mini-01 holds web, so it cannot be set to hold no repos.", repos: ["web"] });
  assert.deepEqual(fleetSaveRefused(400, "too small"), { said: "Not saved: too small", repos: [] });
  assert.deepEqual(fleetSaveRefused(409, "not json"), { said: "Not saved: not json", repos: [] });
  assert.equal(fleetMachineSub({ machine: "mini-01" }), "mini-01. Other machines are listed here once they are paired.");
  assert.equal(fleetMachineSub(null), "");
});

test("the page holds the settings the owner kept, and none of the ones dropped", () => {
  // Fails if a kept setting is left off (Q3) or a dropped one comes back: AI enrichment (Q4), and
  // the settings the swap's inventory gives to other places (default agent, git name and email,
  // module notes and their model).
  const keys = FLEETSET_ROWS.map(r => r.key);
  for (const k of ["fleet_memory", "fleet_cpus", "fleet_disk", "fleet_one_disk", "box_memory_max", "box_memory_high",
    "box_disk_max", "stale_build_days", "unused_tool_days", "browser_store_budget", "browser_fill_cap", "box_plugin"]) {
    assert.ok(keys.includes(k), k);
  }
  for (const k of ["ai_enrichment", "default_agent", "git_name", "git_email", "review_summaries", "review_model"]) {
    assert.ok(!keys.includes(k), k);
  }
  for (const r of FLEETSET_ROWS) assert.ok(r.label && r.when && r.hint, r.key);
});

test("a stored 0 day count reads as 0, and the plugin switch reads as on when the server leaves it out", () => {
  // Fails if `||` is used where `??` belongs (0, which turns the offer off, shows as blank and reads
  // back as the default), or if the plugin switch is `!!` (a payload without the key reads as off).
  const rows = fleetSetRows({ stale_build_days: 0, unused_tool_days: 30, box_memory_max: "4g" });
  const by = k => rows.find(r => r.key === k).value;
  assert.equal(by("stale_build_days"), "0");
  assert.equal(by("unused_tool_days"), "30");
  assert.equal(by("box_memory_max"), "4g");
  assert.equal(by("box_memory_high"), "");
  assert.equal(by("box_plugin"), true);
  assert.equal(by("fleet_one_disk"), false);
  assert.equal(fleetSetRows({ box_plugin: false }).find(r => r.key === "box_plugin").value, false);
});

test("a save sends its own key and nothing else, in the type the setting is", () => {
  // Fails if a save sends a field it did not mean to change (CONTRIBUTING rule 4), a day count as
  // text the server cannot read into a number, or a blank browser limit as "" (which the server
  // refuses) rather than its default.
  assert.deepEqual(fleetSetWrite("box_memory_max", " 6g "), { body: { box_memory_max: "6g" } });
  assert.deepEqual(fleetSetWrite("box_memory_max", ""), { body: { box_memory_max: "" } });
  assert.deepEqual(fleetSetWrite("stale_build_days", "7"), { body: { stale_build_days: 7 } });
  assert.deepEqual(fleetSetWrite("stale_build_days", ""), { body: { stale_build_days: 0 } });
  assert.deepEqual(fleetSetWrite("browser_store_budget", ""), { body: { browser_store_budget: "6g" } });
  assert.deepEqual(fleetSetWrite("browser_fill_cap", ""), { body: { browser_fill_cap: "2g" } });
  assert.deepEqual(fleetSetWrite("box_plugin", false), { body: { box_plugin: false } });
  assert.ok(fleetSetWrite("stale_build_days", "five").error);
  assert.ok(fleetSetWrite("stale_build_days", "-1").error);
  assert.ok(fleetSetWrite("ai_enrichment", true).error);
});

test("the plugin switch's own sentence is said only when it changed", () => {
  // Fails if the approved after-save line is said for every save, or never.
  assert.equal(fleetSetSaid("box_plugin", true, false), FLEETSET_PLUGIN_SAVED);
  assert.equal(fleetSetSaid("box_plugin", undefined, false), FLEETSET_PLUGIN_SAVED);
  assert.equal(fleetSetSaid("box_plugin", true, true), "Saved. Nothing changed.");
  assert.equal(fleetSetSaid("box_disk_max", "10g", "12g"), "Saved.");
});

test("the browser store line says what it holds, and when requests wait", () => {
  // Fails if the waiting clause is said when there is room, or not said when one more fetch would
  // go over the budget.
  const fmt = b => `${b / 1024 ** 3}G`;
  const g = 1024 ** 3;
  assert.equal(fleetBrowserUse(null, fmt), "");
  assert.equal(fleetBrowserUse({ bytes: 1 * g, budget: 6 * g, fill_cap: 2 * g, entries: [{}] }, fmt),
    "The store holds 1G of 6G now, in 1 browser.");
  assert.equal(fleetBrowserUse({ bytes: 5 * g, budget: 6 * g, fill_cap: 2 * g, entries: [{}, {}], limits_problem: "" }, fmt),
    "The store holds 5G of 6G now, in 2 browsers. New browser requests wait until there is room for one more fetch.");
});

test("applying the ceilings names the boxes left as they were", () => {
  // Fails if a partial apply reads as a full one.
  assert.deepEqual(fleetLimitsApplied({ failed: [] }), { said: "Applied to every running box.", tone: "ok" });
  assert.equal(fleetLimitsApplied({ failed: ["web-a"] }).said, "Applied. web-a has no memory group and was left as it is.");
  assert.equal(fleetLimitsApplied({ failed: ["web-a"] }).tone, "warn");
});

test("the host line is the plan's own sentence", () => {
  // Fails if the page composes its own line instead of showing what the route would refuse with.
  assert.deepEqual(fleetHostLine({ lifecycle_refusal: "run on the host: sbx rm x", why: "" }), { line: "run on the host: sbx rm x", why: "" });
  assert.deepEqual(fleetHostLine(null), { line: "", why: "" });
});

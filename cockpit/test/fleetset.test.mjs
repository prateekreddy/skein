import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  FLEETSET_GROUPS, FLEETSET_ROWS, FLEETSET_PLUGIN_SAVED, fleetBrowserUse, fleetHostLine, fleetSizeSaid, fleetLimitsApplied,
  fleetMachineSub, fleetPairOffered, fleetPairRefused, fleetPeerLine, fleetSaveRefused, fleetSetRows,
  fleetSetSaid, fleetSetWrite, fleetForgetLines, fleetForgetRefused, FLEETSET_TELEMETRY_SAVED,
  fleetForgetDone, fleetPeersOf, fleetPeerHeard, fleetForgottenByLine,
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
  // Fails if it says nothing is sent, or not which switch on the other machine sends one.
  assert.match(by("takes_jobs").hint, /A paired machine sends one when .*"Heavy jobs may run on other machines" on\.$/);
});

test("Holds off refused over held repos says the server's sentence and hands back the repos", () => {
  // Fails if the 409's JSON is shown raw, its repos are dropped, or another refusal is read as
  // naming repos.
  const body = JSON.stringify({ error: "mini-01 holds web, so it cannot be set to hold no repos.", repos: ["web"] });
  assert.deepEqual(fleetSaveRefused(409, body), { said: "Not saved: mini-01 holds web, so it cannot be set to hold no repos.", repos: ["web"] });
  assert.deepEqual(fleetSaveRefused(400, "too small"), { said: "Not saved: too small", repos: [] });
  assert.deepEqual(fleetSaveRefused(409, "not json"), { said: "Not saved: not json", repos: [] });
  assert.equal(fleetMachineSub({ machine: "mini-01" }), "mini-01. Paired machines are listed below.");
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

test("the telemetry switch is off unless the fleet turned it on, saves alone, and says it reaches a box at its next start", () => {
  // Fails if the row is left off the page or out of Agents, reads as on when the server leaves the
  // key out (it is off for a fresh install, `Config::anthropic_telemetry`), sends more than its own
  // key, or its after-save line is said for a save that changed nothing, or never.
  const row = fleetSetRows({}).find(r => r.key === "anthropic_telemetry");
  assert.ok(row, "no telemetry row");
  assert.equal(row.group, "agents");
  assert.equal(row.kind, "switch");
  assert.equal(row.value, false);
  assert.match(row.when, /next start/);
  assert.equal(fleetSetRows({ anthropic_telemetry: true }).find(r => r.key === "anthropic_telemetry").value, true);
  assert.deepEqual(fleetSetWrite("anthropic_telemetry", true), { body: { anthropic_telemetry: true } });
  assert.deepEqual(fleetSetWrite("anthropic_telemetry", false), { body: { anthropic_telemetry: false } });
  assert.equal(fleetSetSaid("anthropic_telemetry", false, true), FLEETSET_TELEMETRY_SAVED);
  assert.equal(fleetSetSaid("anthropic_telemetry", undefined, true), FLEETSET_TELEMETRY_SAVED);
  assert.equal(fleetSetSaid("anthropic_telemetry", true, false), FLEETSET_TELEMETRY_SAVED);
  assert.equal(fleetSetSaid("anthropic_telemetry", false, false), "Saved. Nothing changed.");
  assert.match(FLEETSET_TELEMETRY_SAVED, /next start/);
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

// What `/api/fleet/plan` sends for a VM, in short words.
const SIZE = { title: "The VM's size", sub: "sub", when: "when", disk_when: "disk when", one_disk_when: "one disk when", memory_hint: "hint", cpus_hint: "cpu hint", host_title: "host title", host_why: "host why", sized_by: "sized by" };

test("the host line and the words around it are the plan's own", () => {
  // Fails if the page composes its own line or its own words (SKEIN-2079), or says what the line is
  // sized by with no line for it to be about (SKEIN-688).
  assert.deepEqual(fleetHostLine({ lifecycle_refusal: "run on the host: x", size: SIZE }),
    { line: "run on the host: x", title: "host title", why: "host why", sizedBy: "sized by" });
  assert.equal(fleetHostLine({ lifecycle_refusal: "", size: SIZE }).sizedBy, "");
  assert.deepEqual(fleetHostLine(null), { line: "", title: "", why: "", sizedBy: "" });
});

test("the size's own group and rows are worded by the plan, and no other row is", () => {
  // Fails if a size row keeps words of the page's own, or a plan that has not answered leaves the
  // group with no title.
  const { groups, rows } = fleetSizeSaid({ size: SIZE }, FLEETSET_GROUPS, fleetSetRows({}));
  const row = k => rows.find(r => r.key === k);
  assert.deepEqual([groups.find(g => g.key === "next").title, groups.find(g => g.key === "next").sub], ["The VM's size", "sub"]);
  assert.deepEqual([row("fleet_memory").when, row("fleet_memory").hint], ["when", "hint"]);
  assert.deepEqual([row("fleet_cpus").when, row("fleet_cpus").hint, row("fleet_disk").when, row("fleet_one_disk").when], ["when", "cpu hint", "disk when", "one disk when"]);
  for (const r of rows) assert.ok(r.label && r.when && r.hint, r.key);
  assert.deepEqual(row("box_memory_max"), fleetSetRows({}).find(r => r.key === "box_memory_max"));
  assert.equal(fleetSizeSaid(null, FLEETSET_GROUPS, []).groups.find(g => g.key === "next").title, "Size");
});

test("a paired machine reads as its name, where it is reached, and when it paired", () => {
  // Fails if a peer with no address is drawn as "null" or blank, or the day is dropped.
  const day = s => `day ${s}`;
  assert.equal(fleetPeerLine({ name: "mini-01", address: "192.168.1.20:7879", paired_at: 5 }, day),
    "mini-01 · 192.168.1.20:7879, paired day 5");
  assert.equal(fleetPeerLine({ name: "m3-max", address: null, paired_at: 5 }, day),
    "m3-max · its address is not known here yet, paired day 5");
});

test("an offered code says what to type on the other machine, and warns when nothing can reach it", () => {
  // Fails if the address to type is left out, the expiry is dropped, or a machine that answers no
  // other machine is shown a code with no warning.
  const t = s => `t${s}`;
  const open = fleetPairOffered({ code: "AAAA-BBBB-CCCC-DDDD-EEEE", expires_at: 9, address: "192.168.1.20:7879", answering_at: "0.0.0.0:7879" }, t);
  assert.equal(open.code, "AAAA-BBBB-CCCC-DDDD-EEEE");
  assert.match(open.line, /until t9/);
  assert.match(open.line, /type 192\.168\.1\.20:7879 and this code/);
  assert.equal(open.warn, "");
  const shut = fleetPairOffered({ code: "AAAA-BBBB-CCCC-DDDD-EEEE", expires_at: 9, address: "x:1", answering_at: null }, t);
  assert.match(shut.warn, /not answering other machines/);
});

test("a refused pairing says the server's sentence, not its JSON", () => {
  // Fails if the `{ error }` body is shown raw.
  assert.equal(fleetPairRefused(502, JSON.stringify({ error: "nothing answered at x:1" })), "Not paired: nothing answered at x:1");
  assert.equal(fleetPairRefused(500, ""), "Not paired: the server answered 500");
});

test("Forget says its cost and the other machine's half before it acts, and a refusal in the server's words", () => {
  // Fails if the cost or the other side's sentence stops naming the machine, the cost stops saying
  // a new pairing is needed at both machines, the other side is not said to be told, or a refusal's
  // JSON is shown raw.
  const l = fleetForgetLines({ fleet_id: "f1", name: "m3-max" });
  assert.equal(l.ask, "Forget m3-max?");
  assert.equal(l.cost, "This machine deletes its record of m3-max and the secret they share. To work with m3-max again, pair again with a new code, at both machines.");
  assert.equal(l.other, "m3-max is told, and forgets this machine too. If it cannot be reached now, it is forgotten here all the same.");
  assert.equal(l.go, "Forget m3-max");
  assert.equal(fleetForgetLines({}).go, "Forget the other machine");
  assert.equal(fleetForgetRefused(404, JSON.stringify({ error: "no machine with that id is paired with this one" })), "Not forgotten: no machine with that id is paired with this one");
  assert.equal(fleetForgetRefused(500, ""), "Not forgotten: the server answered 500");
});

test("a forget says whether the other machine was told, and what it keeps when it was not", () => {
  // Fails if `fleetForgetDone` reads another field than the answer's `told.told`, says "told" of a
  // machine that was not, or drops the reason an unreachable one was not told.
  const p = { name: "m3-max" };
  assert.equal(fleetForgetDone(p, { told: { told: "yes" } }), "Forgot m3-max, and told it: it no longer lists this machine.");
  assert.equal(fleetForgetDone(p, { told: { told: "already" } }), "Forgot m3-max. It had already forgotten this machine.");
  assert.equal(fleetForgetDone(p, { told: { told: "no_address" } }), "Forgot m3-max. It was not told, because this machine does not know where it is reached; it finds out the next time it looks for this one, and forgets this one then.");
  assert.equal(fleetForgetDone(p, { told: { told: "unreachable", why: "nothing answered at 127.0.0.1:1" } }), "Forgot m3-max, but it could not be told (nothing answered at 127.0.0.1:1). It still lists this machine until it next reaches this one, or until you forget this one in its own Fleet page.");
  assert.match(fleetForgetDone(p, {}), /could not be told\. /);
  // And if what it left here is not said after either.
  assert.equal(fleetForgetDone(p, { told: { told: "yes" }, visiting_kept: ["visiting-f1-amber: it would not stop."] }),
    "Forgot m3-max, and told it: it no longer lists this machine. Not everything it had here was removed: visiting-f1-amber: it would not stop.");
});

test("a paired machine's line carries its status with its age, and never calls it dead", () => {
  // Fails if a stale status is drawn as current (the `freshFor` check gone), a missed look is not
  // said as "not heard from since", the free cores are made up when the peer did not say them,
  // another protocol's status is drawn, or a machine with no address reads as unreachable.
  const t = s => `T${s}`;
  const status = { fleet_id: "f", machine: "mini-01", protocol: 1, arch: "aarch64", cores: 8, cores_free: 6, holds_repos: true, takes_jobs: false };
  const peer = (heard, address = "10.0.0.2:7879") => ({ name: "mini-01", address, heard });
  assert.deepEqual(fleetPeerHeard(peer({ at: 100, ago: 12, status }), t, 30, 1),
    { line: "Seen 12 s ago · aarch64 · 8 cores, 6 free · takes no jobs.", why: "", fresh: true });
  assert.equal(fleetPeerHeard(peer({ at: 100, ago: 125, status: { ...status, cores_free: null, takes_jobs: true, holds_repos: false } }), t, 300, 1).line,
    "Seen 2 min ago · aarch64 · 8 cores, free cores not known · takes jobs · holds no repos.");
  assert.deepEqual(fleetPeerHeard(peer({ at: 100, ago: 31, status }), t, 30, 1), { line: "Not heard from since T100.", why: "", fresh: false });
  assert.deepEqual(fleetPeerHeard(peer({ at: 100, ago: 5, status, missed: "nothing answered" }), t, 30, 1),
    { line: "Not heard from since T100.", why: "nothing answered", fresh: false });
  assert.equal(fleetPeerHeard(peer({ at: 100, ago: 5, status: { ...status, protocol: 0 } }), t, 30, 1).line,
    "Seen 5 s ago. mini-01 runs a different skein from this one, so nothing more is shown of it until both run the same.");
  assert.deepEqual(fleetPeerHeard(peer({ at: null, missed: "nothing answered" }), t), { line: "Not heard from yet.", why: "nothing answered", fresh: false });
  assert.equal(fleetPeerHeard(peer({}, null), t).line, "Not heard from yet: this machine does not know where it is reached, so it is heard from when it asks this one.");
  for (const h of [{ at: 1, ago: 1, status }, { at: 1, ago: 99, status }, {}]) {
    assert.doesNotMatch(fleetPeerHeard(peer(h), t, 30, 1).line, /dead|lost/i);
  }
});

test("the peers answer is read as its four parts, and a machine that forgot this one is said", () => {
  // Fails if `fleetPeersOf` takes the old bare array as peers, or drops the notes.
  assert.deepEqual(fleetPeersOf([{ name: "x" }]), { peers: [], unread: null, forgottenBy: [], freshFor: 30, protocol: null });
  assert.deepEqual(fleetPeersOf({ peers: [{ name: "x" }], forgotten_by: [{ name: "y" }], fresh_for: 30, protocol: 1 }),
    { peers: [{ name: "x" }], unread: null, forgottenBy: [{ name: "y" }], freshFor: 30, protocol: 1 });
  assert.deepEqual(fleetPeersOf({ peers: null, peers_unread: { says: "s", fix: "f" } }).unread, { says: "s", fix: "f" });
  assert.equal(fleetForgottenByLine({ name: "mini-01", at: 5 }, s => `D${s}`, s => `T${s}`),
    "mini-01 forgot this machine on D5 at T5, so this machine forgot it too. To work with it again, pair again with a new code, at both machines.");
});

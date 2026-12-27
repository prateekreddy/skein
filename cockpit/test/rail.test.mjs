import { strict as assert } from "node:assert";
import { test } from "node:test";
import { groupOf } from "../src/groups.mjs";
import { RAIL_STOPPED, foldedNote, personsBoxes, railDot, railEmpty, tabDot, railMatches, railNote, railOrder, railTree } from "../src/rail.mjs";
import { boxEngineState } from "../src/boxview.mjs";

// The sketch's own fleet, cut down: the repos it draws open and the ones it draws folded.
const FLEET = [
  { name: "master", repo: "storefront", state: "working" },
  { name: "swift-otter", repo: "storefront", state: "needs-input" },
  { name: "amber-fox", repo: "storefront", state: "working" },
  { name: "calm-heron", repo: "skein", state: "needs-decision" },
  { name: "quiet-wren", repo: "skein", state: "ended", age: "25m" },
  { name: "main", repo: "slate", state: "working" },
  { name: "ledger", repo: "billing", state: "working" },
  { name: "invoices", repo: "billing", state: "live" },
  { name: "docs-rewrite", repo: "orders", state: "ended" },
  { name: "old-spike", repo: "slate", state: "stale" },
  { name: "gone", repo: "notes", state: "stale" },
];
const OPEN = ["swift-otter", "master", "main"];
const tree = (over = {}) =>
  railTree(FLEET, { repos: ["design-tokens"], open: OPEN, groupOf, ...over });
const line = (t, repo) => t.repos.find(l => l.repo === repo);

test("a repo opens for a box in a tab or a box that needs you, and folds otherwise", () => {
  const t = tree();
  assert.equal(line(t, "storefront").folded, false, "a box open in a tab opens its repo");
  assert.equal(line(t, "skein").folded, false, "a box that needs you opens its repo, with no tab");
  assert.equal(line(t, "slate").folded, false);
  // Fails on: opening a repo because it has running boxes — the sketch folds `billing` with two.
  assert.equal(line(t, "billing").folded, true, "working boxes alone do not open a repo");
  assert.equal(line(t, "orders").folded, true);
});

test("open repos come first, then folded ones, each in name order", () => {
  assert.deepEqual(tree().repos.map(l => l.repo),
    ["skein", "slate", "storefront", "billing", "design-tokens", "notes", "orders"]);
});

test("stopped boxes leave their repo for one folded line at the end", () => {
  const t = tree();
  assert.deepEqual(t.stopped.boxes.map(b => b.name), ["gone", "old-spike"]);
  assert.equal(t.stopped.folded, true);
  assert.deepEqual(line(t, "slate").boxes.map(b => b.name), ["main"], "the stopped box is not under its repo");
  // A repo whose only box is stopped still has its line, and says none of them run.
  assert.equal(foldedNote(line(t, "notes"), true), "none running");
  assert.equal(foldedNote(line(t, "billing"), true), "2 running");
  // The repos came before the boxes: how many run is not known, and not said to be none.
  assert.equal(foldedNote(line(t, "notes"), false), "");
});

// SKEIN-2095: a box skein cannot tell about may be running. Fails on: it filed under "Stopped boxes",
// noted "stopped", drawn with the hollow dot, or counted as one that runs.
test("a box skein cannot tell about stays under its repo, as neither running nor stopped", () => {
  const t = railTree([
    { name: "dark", repo: "r", state: "unknown" },
    { name: "up", repo: "r", state: "working" },
    { name: "dim", repo: "q", state: "unknown" },
    { name: "off", repo: "r", state: "stale" },
  ], { groupOf, engineState: boxEngineState, now: 0 });
  assert.deepEqual(t.stopped.boxes.map(b => b.name), ["off"]);
  assert.deepEqual(line(t, "r").boxes.map(b => [b.name, b.dot, b.note]), [["dark", "quiet", "unknown"], ["up", "work", ""]]);
  assert.equal(foldedNote(line(t, "r"), true), "1 running, 1 unknown");
  assert.equal(foldedNote(line(t, "q"), true), "1 unknown");
});

// SKEIN-1629 on the rail: the engine's states the groups do not know. Each falls to the last group,
// so without this a failed start, a start under way and a quiet box would all read as unknown.
// Fails on: `railDot` not knowing them, the failed box not opening its repo, or the notes not read from `boxEngineState`.
test("a starting, failed or quiet box stays under its repo, saying what it is", () => {
  const NOW = Date.parse("2026-12-10T12:00:00Z");
  const t = railTree([
    { name: "new", repo: "r", state: "starting", start: { step: "clone", doing: "Cloning", number: 3, of: 7 } },
    { name: "broke", repo: "r", state: "failed", failure: "no space" },
    { name: "hush", repo: "q", state: "not-reporting", engine_seen: "2026-12-10T11:56:00Z" },
    { name: "off", repo: "q", state: "stale" },
  ], { groupOf, engineState: boxEngineState, now: NOW });
  assert.deepEqual(t.stopped.boxes.map(b => b.name), ["off"], "only the stopped box is filed as stopped");
  const r = line(t, "r");
  assert.equal(r.folded, false, "a failed start needs you, so its repo opens");
  assert.deepEqual(r.boxes.map(b => [b.name, b.dot, b.note]), [["broke", "attn", "failed"], ["new", "work", "step 3 of 7"]]);
  assert.deepEqual(line(t, "q").boxes.map(b => [b.name, b.dot, b.note]), [["hush", "quiet", "quiet 4 min"]]);
  assert.deepEqual(["starting", "failed", "not-reporting"].map(s => railDot(s, groupOf)), ["work", "attn", "quiet"]);
});

// SKEIN-2005 on the rail: a box whose agent has not started needs you, so it stays under its repo,
// opens it, and says so. Fails if the groups do not know the state (it is filed under "Stopped
// boxes" with a hollow dot) or the note is not read from `boxEngineState`.
test("a box whose agent has not started stays under its repo and opens it", () => {
  const t = railTree([
    { name: "held", repo: "r", state: "not-started", headline: "Its agent is waiting for you to sign in: open its terminal and sign in to Claude there." },
    { name: "off", repo: "r", state: "stale" },
  ], { groupOf, engineState: boxEngineState, now: 0 });
  assert.deepEqual(t.stopped.boxes.map(b => b.name), ["off"]);
  const r = line(t, "r");
  assert.equal(r.folded, false, "a box that needs you opens its repo");
  assert.deepEqual(r.boxes.map(b => [b.name, b.dot, b.note]), [["held", "wait", "not started"]]);
});

test("a registered repo with no box at all still has its line", () => {
  const l = line(tree(), "design-tokens");
  assert.ok(l, "the repo is missing from the rail");
  assert.equal(l.folded, true);
  assert.equal(l.running, 0);
});

test("a box open in a tab is marked, so the rail can draw it in bold", () => {
  const rows = line(tree(), "storefront").boxes;
  assert.deepEqual(rows.filter(b => b.open).map(b => b.name), ["master", "swift-otter"]);
});

test("a folded repo shows its most urgent dot", () => {
  const t = railTree([
    { name: "a", repo: "r", state: "ended" },
    { name: "b", repo: "r", state: "working" },
  ], { groupOf });
  assert.equal(t.repos[0].dot, "work");
});

test("the person's own click wins over the rule, both ways", () => {
  const t = tree({ folds: { storefront: true, billing: false, [RAIL_STOPPED]: false } });
  assert.equal(line(t, "storefront").folded, true);
  assert.equal(line(t, "billing").folded, false);
  assert.equal(t.stopped.folded, false);
});

test("a filter shows every match unfolded, stopped ones too, and nothing else", () => {
  const t = tree({ filter: "o", folds: { [RAIL_STOPPED]: true, orders: true } });
  assert.ok(t.repos.every(l => !l.folded), "a filtered repo stayed folded");
  assert.equal(t.stopped.folded, false, "a filtered stopped box stayed folded");
  // `design-tokens` has no box to match, so it is not drawn while filtering.
  assert.equal(line(t, "design-tokens"), undefined);
  assert.ok(t.repos.flatMap(l => l.boxes).every(b => b.name.includes("o") || b.repo.includes("o")));
  assert.ok(railMatches({ name: "x", branch: "feat/Enclave" }, "enclave"), "the branch, ignoring case");
  assert.ok(railMatches({ name: "x", headline: "asked about staging" }, "staging"));
  assert.ok(!railMatches({ name: "x" }, "y"));
});

test("a box with no repo is grouped under the empty repo, not dropped", () => {
  const t = railTree([{ name: "loose", repo: "", state: "needs-input" }], { groupOf });
  assert.deepEqual(t.repos.map(l => [l.repo, l.boxes.map(b => b.name)]), [["", ["loose"]]]);
});

test("the dots are the sketch's four colours and the hollow stopped one", () => {
  assert.equal(railDot("error", groupOf), "attn");
  assert.equal(railDot("needs-input", groupOf), "wait");
  assert.equal(railDot("live", groupOf), "work");
  assert.equal(railDot("stale", groupOf), "stop");
  assert.equal(railDot("waiting", groupOf), "done");
});

test("the walk order is the open lines only", () => {
  assert.deepEqual(railOrder(tree()), ["calm-heron", "quiet-wren", "main", "amber-fox", "master", "swift-otter"]);
});

// SKEIN-1657. Fails on: an archived repo keeping its line (`byRepo` seeded from every id), its
// boxes still drawn under it or in "Stopped boxes" (the box loop not skipping them), a filter
// bringing them back, or the archived ids not handed back for the line that reaches their pages.
test("an archived repo and its boxes leave the rail, and only its name is handed back", () => {
  const t = tree({ archived: ["slate", "notes"] });
  assert.equal(line(t, "slate"), undefined, "an archived repo still has its line");
  assert.equal(line(t, "notes"), undefined);
  assert.deepEqual(t.stopped.boxes.map(b => b.name), [], "an archived repo's stopped box is still listed");
  assert.deepEqual(t.archived, ["notes", "slate"]);
  const f = tree({ archived: ["slate"], filter: "main" });
  assert.equal(line(f, "slate"), undefined, "a filter brought an archived repo's box back");
  assert.deepEqual(tree().archived, [], "nothing archived is nothing handed back");
});

// SKEIN-1799. What would make it fail: a visiting box left in the page's list (it would be drawn in
// the rail with a box's actions, for a box with no agent), or a person's box whose name only
// contains the word dropped with it.
test("a visiting box is not one of the page's boxes", () => {
  const listed = [
    { name: "storefront-amber" },
    { name: "visiting-f1ee7abc-storefront-amber" },
    { name: "web-visiting-x" },
    null,
  ];
  assert.deepEqual(personsBoxes(listed).map(b => b.name), ["storefront-amber", "web-visiting-x"]);
  assert.deepEqual(personsBoxes(null), []);
});

// SKEIN-2158. What would make it fail: a tab restored by a reload drawn with a stopped box's hollow dot
// before the boxes have been read.
test("an open tab's dot is a stopped box's only once the boxes have been read", () => {
  const dotOf = state => `of ${state}`;
  assert.equal(tabDot({ state: "working" }, true, dotOf), "of working");
  assert.equal(tabDot(null, true, dotOf), "stop");
  assert.equal(tabDot(null, false, dotOf), "quiet");
});

// Screen 15. What would make it fail: "no repos" said before the repos were read, said while a box or
// a live repo is there, hidden by an archived repos' line, or a filter's "No box matches." lost.
test("with no repo the rail says where repos will be listed, once it has read them", () => {
  const read = { boxesRead: true, reposRead: true };
  const NONE = "No repos yet. Each repo you add is listed here with its boxes.";
  assert.equal(railEmpty({ ...read }), NONE);
  assert.equal(railEmpty({ ...read, repos: ["old"], archived: ["old"], listed: true }), NONE);
  assert.equal(railEmpty({ boxesRead: true }), "No boxes yet.");
  assert.equal(railEmpty({}), "Reading the fleet…");
  assert.equal(railEmpty({ ...read, repos: ["alpha"] }), "No boxes yet.");
  assert.equal(railEmpty({ ...read, repos: ["alpha"], listed: true }), "");
  assert.equal(railEmpty({ ...read, filter: "zz" }), "No box matches.");
});

// What would make it fail: a finished box called something else than the Inbox calls it, a "?" drawn
// for a time the board cannot tell, or a box at work that has asked its owner something reading as
// one that only works.
test("the rail says a finished box is finished, and a working box that asked you something did", () => {
  assert.equal(railNote({ state: "waiting", age: "20m ago" }, groupOf), "finished 20m ago");
  assert.equal(railNote({ state: "waiting", age: "?" }, groupOf), "finished");
  const boxes = [{ name: "asks", repo: "r", state: "working" }, { name: "works", repo: "r", state: "working" }];
  const t = railTree(boxes, { asks: ["asks"], groupOf });
  assert.deepEqual(line(t, "r").boxes.map(b => [b.name, b.dot, b.note]), [["asks", "work", "asked you"], ["works", "work", ""]]);
});

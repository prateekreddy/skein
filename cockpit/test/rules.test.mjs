import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  RULES_TEXT_MAX, rulesAddScope, rulesGoneSays, rulesReachSays, rulesShared, rulesSharedChoices, rulesChange, rulesClean, rulesDoneSays, rulesLists, rulesMatch, rulesMergeDraft, rulesMergeProblem,
  rulesRetractSays, rulesScopeChoices, rulesWho,
} from "../src/rules.mjs";
import { inboxAnswers, inboxRule, inboxRuleNotes } from "../src/inbox.mjs";

// The shape `box_rules::BoxRules` answers with, as src/box_rules.rs serialises it.
const READ = {
  rules: ["never push to main", "run the gates", "one PR per lane"],
  entries: [
    { id: "o-1", text: "never push to main", scope: "box", setBy: "owner", setAt: "2026-12-01T10:00:00Z", state: "active",
      history: [{ op: "add", by: "owner", text: "never push to main", at: "2026-12-01T10:00:00Z" }] },
    { id: "a-1", text: "old rule", scope: "box", setBy: "box", setAt: "2026-12-02T10:00:00Z", state: "retracted",
      history: [{ op: "add", by: "box", text: "old rule", at: "2026-12-02T10:00:00Z" }, { op: "retract", by: "owner", text: "old rule", at: "2026-12-05T10:00:00Z" }] },
    { id: "a-2", text: "run the gates", scope: "box", setBy: "box", setAt: "2026-12-03T10:00:00Z", state: "active", history: [] },
    { id: "a-3", text: "gates first", scope: "box", setBy: "box", setAt: "2026-12-03T11:00:00Z", state: "replaced", replacedBy: "o-2",
      history: [{ op: "merge", by: "owner", text: "gates first", at: "2026-12-06T10:00:00Z" }] },
    { id: "o-3", text: "one PR per lane", scope: "repo", setBy: "owner", setAt: "2026-12-04T10:00:00Z", state: "active", history: [] },
    { id: "o-2", text: "merged rule", scope: "box", setBy: "owner", setAt: "2026-12-06T10:00:00Z", state: "replaced", replacedBy: "o-9",
      history: [{ op: "merge", by: "owner", text: "merged rule", at: "2026-12-07T10:00:00Z" }] },
  ],
  proposals: [
    { id: "p-1", change: "edit", ids: ["o-1"], text: "never push to main or release", scope: "box", reason: "releases too", at: "t", state: "waiting", before: ["never push to main, as shown"] },
    { id: "p-2", change: "retract", ids: ["o-1"], text: "", scope: "box", reason: "", at: "t", state: "declined" },
    { id: "p-3", change: "merge", ids: ["o-1", "gone"], text: "both", scope: "box", reason: "", at: "t", state: "waiting", before: ["never push to main"] },
  ],
  path: "/home/agent/.local/state/skein/rules.jsonl",
  boxRead: true,
  note: "",
};

// Broken by: a retracted or replaced rule kept among the active ones; the history not sorted most
// recently gone first; a merge's target not named; an answered ask kept as waiting.
test("the rules split into the active ones in order, the asks that wait, and the history newest first", () => {
  const { active, past, asks } = rulesLists(READ);
  assert.deepEqual(active.map(r => r.id), ["o-1", "a-2", "o-3"]);
  assert.deepEqual(active.map(r => r.setAt), ["2026-12-01T10:00:00Z", "2026-12-03T10:00:00Z", "2026-12-04T10:00:00Z"]);
  assert.deepEqual(past.map(r => [r.id, r.how, r.goneAt]), [
    ["o-2", "merged into another rule", "2026-12-07T10:00:00Z"],
    ["a-3", "merged into: merged rule", "2026-12-06T10:00:00Z"],
    ["a-1", "retracted", "2026-12-05T10:00:00Z"],
  ]);
  assert.deepEqual(asks.map(a => a.id), ["p-1", "p-3"]);
  assert.deepEqual(rulesLists(null), { active: [], past: [], asks: [] });
  assert.deepEqual(rulesLists({ rules: ["an answer of the old shape"] }).active, []);
});

// Broken by: the scope not put before who set it; an owner's rule said to be the box's.
test("each rule says who set it: you, the box, or repo-wide", () => {
  const { active } = rulesLists(READ);
  assert.deepEqual(active.map(r => r.who.label), ["you", "the box", "repo-wide"]);
  assert.equal(rulesWho({ scope: "repo", setBy: "box" }).label, "repo-wide");
  assert.equal(rulesWho({}).label, "the box");
});

// The tab draws an ask with the Inbox's own words: broken by the rules' texts looked up in the list
// the box's own record makes, instead of read from the ask as skein answers it.
test("an ask is described as the Inbox describes it, with the texts skein says its rules have", () => {
  const { asks } = rulesLists(READ);
  const edit = inboxRule(asks[0].item);
  assert.deepEqual(edit, { change: "edit", what: "Change a rule", before: ["never push to main, as shown"], after: "never push to main or release", repoWide: false, everyBox: false });
  assert.equal(asks[0].reason, "releases too");
  assert.deepEqual(inboxRule(asks[1].item).before, ["never push to main"]);
  assert.equal(inboxRuleNotes(edit).accept, "The rule reads as the box asked, from now on");
  assert.equal(inboxRuleNotes(edit).decline, "The rules stay as they are");
});

// Broken by: the Inbox's notes and the tab's coming apart (the Inbox no longer built from
// `inboxRuleNotes`).
test("the Inbox's Accept and Decline say what the tab's say", () => {
  const item = { source: "rule", id: "p-9", box: "b", ref: "r1", rule: { change: "add", scope: "repo", text: "x", ids: [], before: [] } };
  const notes = inboxRuleNotes(inboxRule(item));
  assert.equal(notes.accept, "Every box of its repo keeps the rule from now on");
  assert.deepEqual(inboxAnswers(item, null).choices.map(c => c.note), [notes.accept, notes.decline]);
});

// Broken by: white space not collapsed as `box_rules::clean` does; the limit counted in UTF-16
// units instead of characters; an empty rule allowed.
test("a rule's text is cleaned and refused as the server would", () => {
  assert.deepEqual(rulesClean("  never\n push   to main "), { text: "never push to main", problem: "" });
  assert.equal(rulesClean(" \n ").problem, "A rule cannot be empty.");
  assert.equal(rulesClean("é".repeat(RULES_TEXT_MAX)).problem, "");
  assert.equal(rulesClean("x".repeat(RULES_TEXT_MAX + 1)).problem, `A rule is at most ${RULES_TEXT_MAX} characters, and this one is ${RULES_TEXT_MAX + 1}.`);
});

// Broken by: one rule allowed as a merge; two scopes allowed together (the server refuses it).
test("a merge takes two rules or more of one scope, and starts from their texts in list order", () => {
  const { active } = rulesLists(READ);
  assert.equal(rulesMergeProblem(new Set(["o-1"]), active), "Pick two rules or more to merge.");
  assert.equal(rulesMergeProblem(new Set(["o-1", "o-3"]), active),
    "Rules that reach different boxes cannot be merged: pick ones that are all for this box, all repo-wide, or all for every box.");
  assert.equal(rulesMergeProblem(new Set(["a-2", "o-1"]), active), "");
  assert.equal(rulesMergeDraft(new Set(["a-2", "o-1"]), active), "never push to main run the gates");
});

// Each body carries only the fields its action reads (CONTRIBUTING rule 4): broken by a field of
// another action sent along, or a scope other than box or repo.
test("each change sends only what it is about", () => {
  const all = { id: "o-1", ids: ["o-1", "a-2"], text: "t", scope: "repo" };
  assert.deepEqual(rulesChange("add", all), { action: "add", text: "t", scope: "repo" });
  assert.deepEqual(rulesChange("add", { text: "t", scope: "nonsense" }), { action: "add", text: "t", scope: "box" });
  assert.deepEqual(rulesChange("edit", all), { action: "edit", id: "o-1", text: "t" });
  assert.deepEqual(rulesChange("retract", all), { action: "retract", id: "o-1" });
  assert.deepEqual(rulesChange("merge", all), { action: "merge", ids: ["o-1", "a-2"], text: "t" });
  assert.deepEqual(rulesChange("accept", all), { action: "accept", id: "o-1" });
  assert.deepEqual(rulesChange("decline", all), { action: "decline", id: "o-1" });
  assert.equal(rulesChange("nonsense", all), null);
});

test("a retract says what goes and for which boxes, and a change says when the box reads it", () => {
  assert.deepEqual(rulesRetractSays({ text: "never push", scope: "box" }),
    ["Retract “never push”?", "The box stops keeping it from its next session start or compaction. It stays in the history below."]);
  assert.match(rulesRetractSays({ text: "x", scope: "repo" })[1], /^Every box of this repo stops keeping it/);
  assert.equal(rulesDoneSays("merge"), "Merged. The box reads it from its next session start or compaction.");
  assert.equal(rulesDoneSays("decline"), "Declined. The rules stay as they are.");
});

// Broken by: words matched as one phrase; case kept; the id not searched.
test("the filter keeps the rules with every word typed, by text or id", () => {
  const { active } = rulesLists(READ);
  assert.deepEqual(rulesMatch(active, "MAIN never").map(r => r.id), ["o-1"]);
  assert.deepEqual(rulesMatch(active, "a-2").map(r => r.id), ["a-2"]);
  assert.equal(rulesMatch(active, "  ").length, 3);
  assert.deepEqual(rulesMatch(active, "never gates"), []);
});

// SKEIN-1525, the owner's decision 12 at the November 2026 checkpoint. Broken by: the Add form
// starting at "this box" for a box with a repo; the repo offered for a box with none; a rule for
// every box offered on the box's tab rather than the Memory page, or sent, kept or drawn as the
// box's own; its retraction said to reach one box or repo.
test("a rule reaches the box's repo by default, and can reach every box in every repo", () => {
  assert.equal(rulesAddScope("web"), "repo");
  assert.equal(rulesAddScope(""), "box");
  assert.deepEqual(rulesScopeChoices("web").map(c => c.scope), ["box", "repo"]);
  assert.deepEqual(rulesScopeChoices("").map(c => c.scope), ["box"]);
  assert.deepEqual(rulesSharedChoices("web").map(c => c.scope), ["repo", "person"]);
  assert.deepEqual(rulesChange("add", { text: "t", scope: "person" }), { action: "add", text: "t", scope: "person" });
  const read = { entries: [{ id: "o-p", text: "narrate first", scope: "person", setBy: "owner", setAt: "t", state: "active", history: [] }] };
  const [row] = rulesLists(read).active;
  assert.equal(row.scope, "person");
  assert.equal(row.who.label, "every box");
  assert.match(rulesRetractSays(row)[1], /^Every box, in every repo, stops keeping it/);
});

// The Memory page's rules (SKEIN-1525). Broken by: the two reaches swapped or mixed; a retracted
// rule listed as active, or not counted as gone; the box counts read from the wrong field; a widen
// sending more than the rule and the reach.
test("the Memory page splits the rules by reach and says how many boxes keep each", () => {
  const read = {
    repo: "web", boxes: 5, repoBoxes: 1,
    person: [
      { id: "o-p", text: "narrate first", scope: "person", setBy: "owner", setAt: "t", state: "active", history: [] },
      { id: "o-q", text: "old", scope: "person", setBy: "owner", setAt: "t", state: "retracted", history: [] },
    ],
    repoRules: [{ id: "o-r", text: "run clippy", scope: "repo", setBy: "owner", setAt: "t", state: "active", history: [] }],
  };
  const { person, repo } = rulesShared(read);
  assert.deepEqual([person.active.map(r => r.id), person.gone], [["o-p"], "1 retracted"]);
  assert.deepEqual([repo.active.map(r => [r.id, r.scope]), repo.gone], [[["o-r", "repo"]], ""]);
  assert.deepEqual(rulesShared(null), { person: { active: [], gone: "" }, repo: { active: [], gone: "" } });
  assert.match(rulesReachSays("person", read, "web"), /^Every box in every repo keeps these, 5 boxes now/);
  assert.match(rulesReachSays("repo", read, "web"), /^Every box of web keeps these, 1 box now/);
  assert.deepEqual(rulesChange("widen", { id: "o-r", ids: ["x"], text: "t", scope: "person" }), { action: "widen", id: "o-r", scope: "person" });
});

// The coordinator's wording (SKEIN-1525): a widened rule's history says where it went, never
// "retracted". Broken by: a widen read as a merge (its first step not looked at), or the reach
// of the copy not read, or the repo not named.
test("a widened rule is said to be widened, to every box or every box of its repo", () => {
  const into = (scope, op) => ({ id: "o-w", text: "keep lanes small", scope, state: "active", history: [{ op }] });
  const old = { id: "a-1", text: "keep lanes small", scope: "box", state: "replaced", replacedBy: "o-w" };
  const past = (scope, op, repo) => rulesLists({ entries: [old, into(scope, op)] }, repo).past[0].how;
  assert.equal(past("repo", "widen", "web"), "widened to every box of web");
  assert.equal(past("person", "widen", "web"), "widened to every box");
  assert.equal(past("box", "merge", "web"), "merged into: keep lanes small");
  assert.equal(rulesGoneSays({ state: "retracted" }, null), "retracted");
  const read = { repo: "web", person: [into("person", "widen")], repoRules: [{ ...old, scope: "repo" }] };
  assert.equal(rulesShared(read).repo.gone, "1 widened to every box");
});

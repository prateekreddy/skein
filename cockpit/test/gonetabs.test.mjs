import { test } from "node:test";
import assert from "node:assert/strict";
import { goneTabs } from "../src/gonetabs.mjs";

const fleet = (...names) => names.map(name => ({ name, state: "running" }));

// Fails on: an empty list (a slow `sbx ls`, or the fleet not read yet) taken as "every box is
// gone", which is the bug the current cockpit shipped and tests/ui/tabs.mjs tells.
test("an empty fleet list drops no tab", () => {
  assert.deepEqual(goneTabs(["a", "b"], []), []);
  assert.deepEqual(goneTabs(["a"], null), []);
  assert.deepEqual(goneTabs(["a"], undefined), []);
});

// Fails on: a box missing from a list that names boxes kept (the tab that stays for ever), or a
// listed box dropped, or the order of what is dropped not the strip's.
test("a box a populated list leaves out is gone, and only that one", () => {
  const known = new Set(["a", "b", "gone-1", "gone-2"]);
  assert.deepEqual(goneTabs(["a", "gone-1", "b", "gone-2"], fleet("b", "a", "c"), known), ["gone-1", "gone-2"]);
  assert.deepEqual(goneTabs(["a", "b"], fleet("a", "b"), known), []);
  assert.deepEqual(goneTabs([], fleet("a"), known), []);
});

// Fails on: a tab for a box no list has named yet closed as gone (a box being created, or the one
// a refused pane waits for — tests/ui/panecover.mjs "the box arriving brings its pane back"), or a
// call with no known set closing anything.
test("a tab for a box the page never saw listed is waiting, not gone", () => {
  assert.deepEqual(goneTabs(["a", "new-box"], fleet("a"), new Set(["a"])), []);
  assert.deepEqual(goneTabs(["a", "was-here"], fleet("a"), new Set(["a", "was-here"])), ["was-here"]);
  assert.deepEqual(goneTabs(["gone"], fleet("a")), []);
});

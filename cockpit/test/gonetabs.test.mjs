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
  assert.deepEqual(goneTabs(["a", "gone-1", "b", "gone-2"], fleet("b", "a", "c")), ["gone-1", "gone-2"]);
  assert.deepEqual(goneTabs(["a", "b"], fleet("a", "b")), []);
  assert.deepEqual(goneTabs([], fleet("a")), []);
});

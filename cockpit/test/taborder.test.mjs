import { strict as assert } from "node:assert";
import { test } from "node:test";
import { tabDropSlot, tabsMoved, tabsNudged } from "../src/taborder.mjs";

const T = ["a", "b", "c", "d"];

// What would make it fail: a rightward move not losing the slot its own tab vacates (it lands one
// too far), a drop on its own edges moving it, a slot past either end not clamped, or the input
// changed in place.
test("a tab dropped at a slot lands there, counting slots with it still in place", () => {
  assert.deepEqual(tabsMoved(T, "a", 0), ["a", "b", "c", "d"]);
  assert.deepEqual(tabsMoved(T, "a", 1), ["a", "b", "c", "d"]);
  assert.deepEqual(tabsMoved(T, "a", 2), ["b", "a", "c", "d"]);
  assert.deepEqual(tabsMoved(T, "a", 4), ["b", "c", "d", "a"]);
  assert.deepEqual(tabsMoved(T, "d", 0), ["d", "a", "b", "c"]);
  assert.deepEqual(tabsMoved(T, "c", 1), ["a", "c", "b", "d"]);
  assert.deepEqual(tabsMoved(T, "c", 3), ["a", "b", "c", "d"]);
  assert.deepEqual(tabsMoved(T, "b", 99), ["a", "c", "d", "b"]);
  assert.deepEqual(tabsMoved(T, "c", -5), ["c", "a", "b", "d"]);
  assert.deepEqual(T, ["a", "b", "c", "d"]);
});

// What would make it fail: a name that is not a tab added or something else dropped.
test("moving a name that is not a tab changes nothing", () => {
  assert.deepEqual(tabsMoved(T, "zz", 0), T);
  assert.deepEqual(tabsMoved(null, "a", 0), []);
});

// What would make it fail: ⌥⇧] moving two places or none, an end wrapping round, or a move of
// nothing (d = 0) or of a name not open changing the order.
test("the keys move a tab one place and stop at either end", () => {
  assert.deepEqual(tabsNudged(T, "b", 1), ["a", "c", "b", "d"]);
  assert.deepEqual(tabsNudged(T, "b", -1), ["b", "a", "c", "d"]);
  assert.deepEqual(tabsNudged(T, "d", 1), T);
  assert.deepEqual(tabsNudged(T, "a", -1), T);
  assert.deepEqual(tabsNudged(T, "b", 0), T);
  assert.deepEqual(tabsNudged(T, "zz", 1), T);
});

// Four 100px tabs in one row from x = 0.
const ROW = [0, 1, 2, 3].map(i => ({ index: i, left: i * 100, top: 0, width: 100, height: 34 }));

// What would make it fail: a drop measured from a tab's left edge rather than its middle, the space
// after the last tab not meaning "after it", or a pointer above or below the strip refused.
test("a drop lands before the first tab whose middle the pointer has not passed", () => {
  assert.equal(tabDropSlot(ROW, 10, 10), 0);
  assert.equal(tabDropSlot(ROW, 49, 10), 0);
  assert.equal(tabDropSlot(ROW, 51, 10), 1);
  assert.equal(tabDropSlot(ROW, 260, 10), 3);
  assert.equal(tabDropSlot(ROW, 399, 10), 4);
  assert.equal(tabDropSlot(ROW, 900, 10), 4);
  assert.equal(tabDropSlot(ROW, 160, -20), 2);
  assert.equal(tabDropSlot(ROW, 160, 80), 2);
  assert.equal(tabDropSlot([], 10, 10), -1);
});

// What would make it fail: a narrow strip's slot counted by place on screen rather than position in
// the list, so a drop by a tab after the hidden ones lands among them.
test("in a strip that hides tabs, the slot is the shown tab's own position in the list", () => {
  const narrow = [
    { index: 0, left: 0, top: 0, width: 100, height: 34 },
    { index: 1, left: 100, top: 0, width: 100, height: 34 },
    { index: 5, left: 200, top: 0, width: 100, height: 34 },
  ];
  assert.equal(tabDropSlot(narrow, 160, 10), 5);
  assert.equal(tabDropSlot(narrow, 260, 10), 6);
});

// What would make it fail: rows ignored, so a pointer at the left of the second row lands after the
// first row's tabs, or its far right before the second row's last tab.
test("in a wrapped strip, the drop is in the row the pointer is over", () => {
  const wrapped = [
    { index: 0, left: 0, top: 0, width: 150, height: 34 },
    { index: 1, left: 150, top: 0, width: 150, height: 34 },
    { index: 2, left: 0, top: 34, width: 150, height: 34 },
    { index: 3, left: 150, top: 34, width: 150, height: 34 },
  ];
  assert.equal(tabDropSlot(wrapped, 10, 50), 2);
  assert.equal(tabDropSlot(wrapped, 290, 50), 4);
  assert.equal(tabDropSlot(wrapped, 290, 10), 2);
  assert.equal(tabDropSlot(wrapped, 10, 200), 2);
});

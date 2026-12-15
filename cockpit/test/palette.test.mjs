import { strict as assert } from "node:assert";
import { test } from "node:test";
import { newBoxRepos, paletteFuzzy, paletteMatches } from "../src/palette.mjs";

test("a query matches its characters in order, ignoring case", () => {
  assert.ok(paletteFuzzy("swo", "swift-otter"));
  assert.ok(paletteFuzzy("SWO", "swift-otter"));
  assert.ok(!paletteFuzzy("ows", "swift-otter"), "out of order is not a match");
  assert.ok(paletteFuzzy("", "anything"));
});

test("the commands kept are in the order given, and an empty query keeps them all", () => {
  const cmds = [{ label: "Inbox" }, { label: "Fleet" }, { label: "Open swift-otter" }];
  assert.deepEqual(paletteMatches(cmds, "  ").map(c => c.label), ["Inbox", "Fleet", "Open swift-otter"]);
  assert.deepEqual(paletteMatches(cmds, "f").map(c => c.label), ["Fleet", "Open swift-otter"]);
});

// ⌘N's repos (SKEIN-1727). Fails on: the repo you are in not moved first (⌘N ↵ would start a box
// somewhere else), an archived repo offered, or an unregistered `here` invented as a choice.
test("⌘N offers every unarchived repo, sorted, the one you are in first", () => {
  assert.deepEqual(newBoxRepos(["gamma", "alpha", "beta", "old"], ["old"], "gamma"), ["gamma", "alpha", "beta"]);
  assert.deepEqual(newBoxRepos(["gamma", "alpha", "beta"], [], ""), ["alpha", "beta", "gamma"]);
  assert.deepEqual(newBoxRepos(["alpha", "old"], ["old"], "old"), ["alpha"], "an archived repo is not offered");
  assert.deepEqual(newBoxRepos(["alpha"], [], "ghost"), ["alpha"], "a repo not registered is not offered");
  assert.deepEqual(newBoxRepos(null, null, "x"), []);
});

// The palette's "N need you" beside Inbox (SKEIN-1943). It counted every row of the queue, so a
// working box and a box that ended its turn each added one. Fails on: the count taken from the rows
// rather than the Inbox's items, or the page passing the palette anything but the Inbox's own list.

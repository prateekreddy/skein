import { strict as assert } from "node:assert";
import { test } from "node:test";
import { paletteFuzzy, paletteMatches } from "../src/palette.mjs";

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

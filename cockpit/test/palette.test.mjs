import { strict as assert } from "node:assert";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { inboxItems } from "../src/inbox.mjs";
import { newBoxRepos, paletteFuzzy, paletteInboxMeta, paletteMatches } from "../src/palette.mjs";

const read = rel => readFileSync(new URL(`../../${rel}`, import.meta.url), "utf8");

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
test("the palette's Inbox count is what the Inbox counts: a working box and a turn-end are not in it", () => {
  const rows = [
    { source: "box", name: "busy", repo: "r", need: "machine", state: "working" },
    { source: "box", name: "ended", repo: "r", need: "your-attention", state: "waiting" },
    { source: "box", name: "asking", repo: "r", need: "you", state: "needs-input", blocked: "question" },
  ];
  assert.equal(paletteInboxMeta(inboxItems(rows)), "1 needs you");
  assert.equal(paletteInboxMeta(inboxItems(rows.slice(0, 2))), "", "nothing to answer says nothing");
  // The page wiring: the palette is handed the Inbox's items, which are built from the queue's rows
  // by `inboxItems`, and the rail's count reads the same list.
  assert.match(read("src/web/next/palette.js"), /label: "Inbox", meta: paletteInboxMeta\(ibItems\(\)\)/);
  assert.match(read("src/web/next/inbox.js"), /const ibItems = \(\) => loginsAndItems\(inboxItems\(NX\.queue\)/);
});

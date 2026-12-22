import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  MEMORY_INDEX, memoryBytes, memoryChanged, memoryDeleteSays, memoryIsFor, memoryRailRepo, memoryRows, memoryStepSays,
} from "../src/memories.mjs";

const LISTING = {
  repo: "acme",
  files: [
    { name: "zebra.md", bytes: 2048, modified: "2026-12-01T10:00:00Z", indexed: true },
    { name: "MEMORY.md", bytes: 300, modified: "2026-12-02T10:00:00Z", indexed: true },
    { name: "apple.md", bytes: 12, modified: "2026-12-03T10:00:00Z", indexed: false },
    // Sorts before MEMORY.md by its letters alone, so the index being first is the rule's doing.
    { name: "ADR.md", bytes: 5000, modified: "2026-12-04T10:00:00Z", indexed: true },
  ],
  deleted: ["old.md"],
};

// Broken by: the index not sorted first (ADR.md leads); the deleted names dropped; `on` set from
// anything but the name.
test("the list puts the index first, then the files by name, then what was deleted", () => {
  const rows = memoryRows(LISTING, "zebra.md");
  assert.deepEqual(rows.map(r => r.name), ["MEMORY.md", "ADR.md", "apple.md", "zebra.md", "old.md"]);
  assert.deepEqual(rows.map(r => r.note), ["the index", "", "not in the index", "", "deleted"]);
  assert.deepEqual(rows.map(r => r.deleted), [false, false, false, false, true]);
  assert.deepEqual(rows.map(r => r.on), [false, false, false, true, false]);
  assert.deepEqual(rows.map(r => r.size), ["300 B", "4.9 KB", "12 B", "2.0 KB", ""]);
  assert.deepEqual(memoryRows(null), []);
});

test("a size is said in bytes, then KB, then MB", () => {
  assert.equal(memoryBytes(0), "0 B");
  assert.equal(memoryBytes(1023), "1023 B");
  assert.equal(memoryBytes(1536), "1.5 KB");
  assert.equal(memoryBytes(20480), "20 KB");
  assert.equal(memoryBytes(3 * 1024 * 1024), "3.0 MB");
  assert.equal(memoryBytes(undefined), "");
});

// Broken by: the repo comparison dropped (another repo's answer is accepted), or the name's.
test("an answer for another repo, or another file, is not the one on screen", () => {
  assert.equal(memoryIsFor({ repo: "acme", files: [] }, "acme"), true);
  assert.equal(memoryIsFor({ repo: "other", files: [] }, "acme"), false);
  assert.equal(memoryIsFor({ repo: "acme", name: "a.md" }, "acme", "a.md"), true);
  assert.equal(memoryIsFor({ repo: "acme", name: "b.md" }, "acme", "a.md"), false);
  assert.equal(memoryIsFor({ repo: "other", name: "a.md" }, "acme", "a.md"), false);
  assert.equal(memoryIsFor(null, "acme"), false);
  assert.equal(memoryIsFor({ files: [] }, "acme"), false);
  assert.equal(memoryIsFor({ repo: "" }, ""), false);
});

// Broken by: the owner's steps worded as from outside, or the start worded as a change.
test("each step of a history says who it is from and what it did", () => {
  assert.equal(memoryStepSays({ by: "owner", change: "changed" }), "You edited it here");
  assert.equal(memoryStepSays({ by: "owner", change: "deleted" }), "You deleted it here");
  assert.equal(memoryStepSays({ by: "owner", change: "added" }), "You put it back here");
  assert.equal(memoryStepSays({ by: "start", change: "added" }), "Here when skein began keeping history");
  assert.match(memoryStepSays({ by: "outside", change: "changed" }), /^Changed outside the cockpit/);
  assert.match(memoryStepSays({ by: "outside", change: "added" }), /^Written outside the cockpit/);
  assert.match(memoryStepSays({ by: "outside", change: "deleted" }), /^Deleted outside the cockpit/);
});

// Broken by: the index line said for every file, or the "still names it" line said for a file the
// index does not name.
test("a delete says what it costs: every box loses it, and the index may still point at it", () => {
  const plain = memoryDeleteSays("acme", { name: "apple.md", indexed: false });
  assert.equal(plain.length, 1);
  assert.match(plain[0], /Every box of acme stops seeing apple\.md/);
  assert.match(plain[0], /can be put back/);
  const named = memoryDeleteSays("acme", { name: "zebra.md", indexed: true });
  assert.equal(named.length, 2);
  assert.match(named[1], /MEMORY\.md still names it/);
  const index = memoryDeleteSays("acme", { name: MEMORY_INDEX, indexed: true });
  assert.equal(index.length, 2);
  assert.match(index[1], /the index acme's agents read first/);
});

test("Save is for a change, and text that was never read is not one", () => {
  assert.equal(memoryChanged("a", "a"), false);
  assert.equal(memoryChanged("a", "b"), true);
  assert.equal(memoryChanged(null, "b"), false);
  assert.equal(memoryChanged("a", undefined), false);
});

// What would make it fail: the last repo kept after it is gone, the box's repo ignored, the first
// taken in the order given rather than by name, or a page opened with no repo at all.
test("the rail's Memory entry opens the repo seen last, else the box's, else the first by name", () => {
  assert.equal(memoryRailRepo(["zeta", "acme", "beta"], "beta", "zeta"), "beta");
  assert.equal(memoryRailRepo(["zeta", "acme", "beta"], "gone", "zeta"), "zeta");
  assert.equal(memoryRailRepo(["zeta", "acme", "beta"], "", "nope"), "acme");
  assert.equal(memoryRailRepo([], "beta", "zeta"), "");
  assert.equal(memoryRailRepo(null), "");
});

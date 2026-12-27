import { strict as assert } from "node:assert";
import { test } from "node:test";
import { groupOf, labelOf } from "../src/groups.mjs";

test("a state this page has never heard of is a box it cannot tell about, not a stopped one", () => {
  assert.equal(groupOf("error"), "error");
  assert.equal(groupOf("needs-decision"), "attn");
  assert.equal(groupOf("compacting"), "working");
  // The fallback is the last group, and it is deliberate: such a state must not vanish from a board
  // that groups by state, nor read as a stopped box (SKEIN-2095).
  assert.equal(groupOf("something-new"), "unknown");
  assert.equal(groupOf(""), "unknown");
  assert.equal(groupOf(undefined), "unknown");
  assert.equal(groupOf("unknown"), "unknown");
  assert.equal(groupOf("stale"), "stale");
});

test("the words a person reads are not the words the wire uses", () => {
  assert.equal(labelOf("needs-decision"), "needs you");
  assert.equal(labelOf("needs-input"), "needs you", "the wire's word is never the one a person reads");
  // The pill uses the word the counts use: a `live` box is counted as working, so it says working.
  assert.equal(labelOf("live"), "working");
  assert.equal(labelOf("running"), "working");
  // The rail files it under "Stopped boxes" (SKEIN-2149).
  assert.equal(labelOf("stale"), "stopped");
  // One word for a box that has finished, as the rail and the Inbox have it.
  assert.equal(labelOf("waiting"), "finished");
  assert.equal(labelOf("not-reporting"), "not reporting");
  assert.equal(labelOf("not-started"), "not started");
  assert.equal(labelOf("compacting"), "compacting");
  assert.equal(labelOf("working"), "working");
});

import { strict as assert } from "node:assert";
import { test } from "node:test";
import { groupOf, labelOf } from "../src/groups.mjs";

test("a state this page has never heard of is a box that is not talking", () => {
  assert.equal(groupOf("error"), "error");
  assert.equal(groupOf("needs-decision"), "attn");
  assert.equal(groupOf("compacting"), "working");
  // The fallback is the last group, `stale`, and it is deliberate: an unknown state must not vanish
  // from a board that groups by state.
  assert.equal(groupOf("something-new"), "stale");
  assert.equal(groupOf(""), "stale");
  assert.equal(groupOf(undefined), "stale");
});

test("the words a person reads are not the words the wire uses", () => {
  assert.equal(labelOf("needs-decision"), "needs you");
  assert.equal(labelOf("needs-input"), "needs you", "the wire's word is never the one a person reads");
  // The pill uses the word the counts use: a `live` box is counted as working, so it says working.
  assert.equal(labelOf("live"), "working");
  assert.equal(labelOf("running"), "working");
  assert.equal(labelOf("compacting"), "compacting");
  assert.equal(labelOf("working"), "working");
});

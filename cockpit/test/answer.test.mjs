// The one reader of a refusal (SKEIN-2111).
import { test } from "node:test";
import assert from "node:assert/strict";
import { refusalOf } from "../src/answer.mjs";

// What would make it fail: the JSON shown raw, or what came beside the reason dropped.
test("a handler's refusal is its reason, with its status and all that came with it", () => {
  const body = JSON.stringify({ error: "web-main is already being restarted.", code: "busy", holder: { pid: 7 } });
  const r = refusalOf(409, "Conflict", body);
  assert.equal(r.message, "web-main is already being restarted.");
  assert.equal(r.status, 409);
  assert.equal(r.answer.code, "busy");
  assert.deepEqual(r.answer.holder, { pid: 7 });
});

// What would make it fail: only JSON read, so what the check on the caller says is lost.
test("a refusal in plain words is said as it came", () => {
  assert.equal(refusalOf(409, "Conflict", " Load the cockpit again.\n").message, "Load the cockpit again.");
  assert.deepEqual(refusalOf(409, "Conflict", "words").answer, {});
  assert.equal(refusalOf(400, "Bad Request", "7").message, "7");
});

// What would make it fail: a proxy's page or the empty body drawn as the reason, or nothing said.
test("a refusal that gives no reason says its status", () => {
  assert.equal(refusalOf(502, "Bad Gateway", "<html>502</html>").message, "Bad Gateway");
  assert.equal(refusalOf(502, "Bad Gateway", "").error, "");
  assert.equal(refusalOf(500, "", "").message, "the server answered 500");
  assert.equal(refusalOf(500, "Internal Server Error", "{}").message, "Internal Server Error");
});

test("a place with one line for it takes the first line of either form, and no more than it holds", () => {
  assert.equal(refusalOf(400, "", "first\nsecond", true).message, "first");
  assert.equal(refusalOf(400, "", JSON.stringify({ error: "first\nsecond" }), 3).message, "fir");
  assert.equal(refusalOf(400, "", "first\nsecond").message, "first\nsecond");
});

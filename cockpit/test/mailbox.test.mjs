import { strict as assert } from "node:assert";
import { test } from "node:test";
import { mailboxCount, mailboxRows, mailboxTo } from "../src/mailbox.mjs";

// Broken by: `broadcast` shown as the raw address; `project:` not stripped; an empty address
// shown as nothing at all.
test("who a message was for is said in words", () => {
  assert.equal(mailboxTo("broadcast"), "every box");
  assert.equal(mailboxTo("all-projects"), "every project");
  assert.equal(mailboxTo("project:acme"), "project acme");
  assert.equal(mailboxTo("alpha-1"), "alpha-1");
  assert.equal(mailboxTo(""), "?");
  assert.equal(mailboxTo(undefined), "?");
});

// Broken by: the server's order re-sorted; `fromYou` read from `from` (which a box writes) rather
// than the server's `sender`; `recipientGone` or `seenBy` dropped; a missing kind left empty.
test("each message keeps the server's order, its attribution, and what became of it", () => {
  const rows = mailboxRows([
    { from: "skein", sender: "alpha-1 (a box; this name is not checked)", to: "broadcast", body: "hi", ts: "2026-12-10T10:00:00Z", seenBy: ["beta-1", "", 3] },
    { from: "skein", sender: "you", to: "beta-1", kind: "handoff", branch: "fix/x", body: "take it", ts: "2026-12-09T10:00:00Z", recipientGone: true },
  ]);
  assert.deepEqual(rows.map(r => r.body), ["hi", "take it"]);
  assert.deepEqual(rows.map(r => r.fromYou), [false, true]);
  assert.deepEqual(rows.map(r => r.from), ["alpha-1 (a box; this name is not checked)", "you"]);
  assert.deepEqual(rows.map(r => r.to), ["every box", "beta-1"]);
  assert.deepEqual(rows.map(r => r.kind), ["note", "handoff"]);
  assert.deepEqual(rows.map(r => r.branch), ["", "fix/x"]);
  assert.deepEqual(rows.map(r => r.gone), [false, true]);
  assert.deepEqual(rows.map(r => r.seenBy), [["beta-1"], []]);
});

// Broken by: a non-list answer read as an empty mailbox, which would tell the owner there is no
// mail when skein could not be asked.
test("an answer that is not a list is not an empty mailbox", () => {
  assert.equal(mailboxRows({ error: "nope" }), null);
  assert.equal(mailboxRows(null), null);
  assert.deepEqual(mailboxRows([]), []);
  assert.equal(mailboxCount(null), "");
  assert.equal(mailboxCount([]), "no messages");
  assert.equal(mailboxCount([{}]), "1 message");
  assert.equal(mailboxCount([{}, {}]), "2 messages");
});

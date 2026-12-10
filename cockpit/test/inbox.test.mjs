import { test } from "node:test";
import assert from "node:assert/strict";
import {
  inboxAnswers, inboxAnsweredToday, inboxDecided, inboxItems, inboxKeyFor, inboxRecord, inboxReply, inboxSentence, inboxStep,
  inboxSteps,
} from "../src/inbox.mjs";

// Rows spelled the way `queue::Row` serialises them.
const row = (source, extra = {}) => ({
  source, need: "you", repo: "web", name: "web-main", headline: "keep the table?",
  state: "waiting", waiting_secs: 60, url: "", ...extra,
});

// What would make it fail: a pull request kept (the review queue is out of the Inbox), a box that
// is only working or finished drawn as waiting on the owner, or the server's order changed.
test("the Inbox keeps the server's order and only what waits on the owner", () => {
  const items = inboxItems([
    row("setup", { name: "login", headline: "The login expires in 2 days", fix: "skein login" }),
    row("question", { id: "q-1", asked: "2026-12-09T10:00:00Z" }),
    row("pull-request", { name: "#12" }),
    row("box", { name: "web-two", blocked: "permission", headline: "Run: git push" }),
    row("box", { name: "web-three", need: "your-attention" }),
    row("box", { name: "web-four", need: "machine" }),
    row("disk", { id: "d-1", disk: { id: "d-1", mb: 20480 } }),
    row("something-new"),
  ]);
  assert.deepEqual(items.map(i => [i.tag, i.box || i.check]), [
    ["Failed check", "login"], ["Question", "web-main"], ["Permission", "web-two"], ["Disk", "web-main"],
  ]);
  assert.equal(items[1].asked, "2026-12-09T10:00:00Z");
  assert.equal(items[0].fix, "skein login");
});

// What would make it fail: a failed check's diagnosis left as the clause the report writes (no
// full stop), its first letter changed (a box's name or a command would be misnamed), its fix
// altered (a command with a full stop after it is not one), or any other row's text touched.
test("a failed check reads as a sentence, and its fix is left as written", () => {
  const items = inboxItems([
    row("setup", { name: "box isolation", headline: "  started before the current isolation: web-main ", fix: "`skein restart web-main`" }),
    row("setup", { name: "self-repair", headline: "The daemon stopped, and the restart failed: no sudo." }),
    row("question", { id: "q-1", headline: "keep the table" }),
  ]);
  assert.deepEqual(items.map(i => i.text), [
    "started before the current isolation: web-main.",
    "The daemon stopped, and the restart failed: no sudo.",
    "keep the table",
  ]);
  assert.equal(items[0].fix, "`skein restart web-main`");
  assert.equal(inboxSentence(""), "");
  assert.equal(inboxSentence("Is it?"), "Is it?");
});

// What would make it fail: a record matched by id alone, which another box can file too.
test("a request's record is matched by box and id together", () => {
  const [item] = inboxItems([row("question", { id: "q-1" })]);
  const asks = [
    { id: "q-1", box: "web-other", question: "not this one" },
    { id: "q-1", box: "web-main", question: "this one", options: ["Yes"] },
  ];
  assert.equal(inboxRecord(item, { asks }).question, "this one");
  assert.equal(inboxRecord(item, { asks: [] }), null);
});

// What would make it fail: the body built from the row's headline instead of the record, a typed
// reply sent without the question it answers, or the options' labels changed on the way.
test("a question's answers send back the question as the page showed it", () => {
  const [item] = inboxItems([row("question", { id: "q 1" })]);
  const record = { id: "q 1", box: "web-main", question: "Staging or <b>stub</b>?", options: ["Staging", "Local stub"] };
  const a = inboxAnswers(item, record);
  const shown = { box: "web-main", question: "Staging or <b>stub</b>?", options: ["Staging", "Local stub"] };
  assert.deepEqual(a.choices.map(c => c.send), [
    { url: "/api/fleet/asks/q%201", method: "POST", body: { ...shown, answer: "Staging" } },
    { url: "/api/fleet/asks/q%201", method: "POST", body: { ...shown, answer: "Local stub" } },
  ]);
  assert.deepEqual(a.dismiss.send.body, { ...shown, dismiss: true });
  assert.deepEqual(inboxReply(a, "  staging, but only once  "), {
    url: "/api/fleet/asks/q%201", method: "POST", body: { ...shown, answer: "staging, but only once" },
  });
  assert.equal(inboxReply(a, "   "), null);
});

test("a request whose record has not been read has nothing to press", () => {
  const [item] = inboxItems([row("package", { id: "p-1" })]);
  assert.deepEqual(inboxAnswers(item, null).choices, []);
});

// What would make it fail: a denial that records ("remember"), an approval that forgets, or the
// packages taken from the headline rather than the record.
test("a package's three answers, and a denial never records", () => {
  const [item] = inboxItems([row("package", { id: "p-1", headline: "apt: libnss3" })]);
  const a = inboxAnswers(item, { id: "p-1", box: "web-main", kind: "apt", packages: ["libnss3", "libvips"] });
  const shown = { box: "web-main", kind: "apt", packages: ["libnss3", "libvips"] };
  assert.deepEqual(a.choices.map(c => [c.label, c.send.body]), [
    ["Approve", { approve: true, remember: true, ...shown }],
    ["Approve once", { approve: true, remember: false, ...shown }],
    ["Deny", { approve: false, remember: false, ...shown }],
  ]);
  assert.equal(a.reply, false);
});

// What would make it fail: "no expiry" sent as anything but 0, which the route reads as no expiry.
test("write access is granted for an hour, a day or with no expiry", () => {
  const [item] = inboxItems([row("git-write", { id: "w-1", headline: "acme/docs" })]);
  const a = inboxAnswers(item, { id: "w-1", box: "web-main", repo: "acme/docs" });
  assert.deepEqual(a.choices.map(c => [c.label, c.send.body.approve, c.send.body.hours]), [
    ["For 1 hour", true, 1], ["For a day", true, 24], ["With no expiry", true, 0], ["Deny", false, 24],
  ]);
  assert.equal(a.choices[0].send.url, "/api/fleet/git-grants/w-1");
});

test("a disk ask is answered from the ask on its row, and a box's dialog only in its terminal", () => {
  const [disk, box] = inboxItems([
    row("disk", { id: "d-1", disk: { id: "d-1", mb: 20480 } }),
    row("box", { blocked: "question" }),
  ]);
  const a = inboxAnswers(disk, null);
  assert.deepEqual(a.choices.map(c => [c.send.url, c.send.body]), [
    ["/api/boxes/web-main/disk-ask", { id: "d-1", mb: 20480, approve: true }],
    ["/api/boxes/web-main/disk-ask", { id: "d-1", mb: 20480, approve: false }],
  ]);
  assert.match(a.choices[0].note, /20 GB/);
  assert.deepEqual(inboxAnswers(box, null).choices.map(c => c.open), ["web-main"]);
});

// What would make it fail: yesterday's decisions kept, an undated one guessed into today, or the
// order oldest first.
test("answered today is today's decisions in the reader's day, newest first", () => {
  const now = new Date(2026, 11, 9, 15, 0);
  const at = (h, d = 9) => new Date(2026, 11, d, h, 0).toISOString();
  const got = inboxAnsweredToday({
    asks: [
      { box: "a", question: "Keep it?", state: "answered", answer: "Yes", decided: at(9) },
      { box: "a", question: "Old?", state: "answered", answer: "No", decided: at(9, 8) },
      { box: "a", question: "Waiting?", state: "waiting" },
      { box: "b", question: "Undated?", state: "dismissed", decided: "" },
    ],
    packages: [{ box: "c", kind: "apt", packages: ["libvips"], state: "installed", decided: at(11) }],
    writes: [{ box: "d", repo: "acme/docs", state: "denied", decided: at(10) }],
  }, now);
  assert.deepEqual(got.map(x => [x.what, x.text, x.box]), [
    ["Approved", "apt libvips", "c"],
    ["Denied", "write to acme/docs", "d"],
    ['Answered "Yes"', "Keep it?", "a"],
  ]);
});

test("leading up to this is one line a step, the agent's tools when it said nothing", () => {
  const ts = new Date(2026, 11, 9, 13, 5).toISOString();
  const steps = inboxSteps({ messages: [
    { role: "user", ts, text: "run the\nattest tests" },
    { role: "assistant", ts, text: "", tools: ["Bash(cargo test)", "Read(ci.yml)"] },
    { role: "assistant", ts, text: "x".repeat(300) },
    { role: "assistant", ts, text: "a subagent", sidechain: true },
  ] });
  assert.deepEqual(steps.slice(0, 2), [
    { time: "13:05", who: "you", text: "run the attest tests" },
    { time: "13:05", who: "agent", text: "Bash(cargo test), Read(ci.yml)" },
  ]);
  assert.equal(steps[2].text.length, 160);
  assert.equal(steps.length, 3);
});

test("the keys, and stepping the selection", () => {
  const k = (key, ctx, mods = {}) => inboxKeyFor({ key, ...mods }, ctx);
  assert.equal(k("j"), "next");
  assert.equal(k("ArrowUp"), "previous");
  assert.equal(k("2"), "answer-2");
  assert.equal(k("0"), null);
  assert.equal(k("j", { inField: true }), null);
  assert.equal(k("Escape", { inField: true }), "close");
  assert.equal(k("Escape", {}), null);
  assert.equal(k("j", {}, { metaKey: true }), null);
  assert.equal(k("j", { dialogOpen: true }), null);
  const items = [{ key: "a" }, { key: "b" }];
  assert.equal(inboxStep(items, "a", 1), "b");
  assert.equal(inboxStep(items, "b", 1), "b");
  assert.equal(inboxStep(items, "gone", 1), "a");
  assert.equal(inboxStep([], "a", 1), null);
});

test("earlier answers are every decision with a time, newest first", () => {
  const got = inboxDecided({
    asks: [
      { box: "a", question: "Old?", state: "answered", answer: "No", decided: "2026-12-01T09:00:00Z" },
      { box: "a", question: "Newer?", state: "dismissed", decided: "2026-12-02T09:00:00Z" },
      { box: "a", question: "Undated?", state: "answered", answer: "x", decided: "" },
    ],
  });
  assert.deepEqual(got.map(x => x.what), ["Dismissed", 'Answered "No"']);
});

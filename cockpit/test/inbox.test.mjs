import { refusalOf } from "../src/answer.mjs";
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  inboxAnswerSaid, inboxAnswers, inboxAnsweredToday, inboxDialog, inboxDialogAnswers, inboxDecided, inboxItems, inboxKeyChooses, inboxKeyFor, inboxPermission, inboxRecord, inboxRecordUnread, inboxRule,
  inboxReply, inboxSentence, inboxStep, inboxSteps, inboxAccessBlocked, inboxAsksFor, inboxWriteBlocked, inboxBoxes, inboxHints, inboxIsNew, inboxSentSays,
  INBOX_STILL_MS, inboxChanged, inboxRefused, inboxStale, inboxLeftSays, inboxSuccessor, inboxPlan, inboxStuck, INBOX_STUCK,
} from "../src/inbox.mjs";

// Rows spelled the way `queue::Row` serialises them, each with the ref the server gives a row the
// owner answers (`reply::give_refs`); a row nobody answers carries it too, and it is not read.
const REF = "a7k3m";
const BY_REF = `/api/queue/${REF}`;
const row = (source, extra = {}) => ({
  source, need: "you", repo: "web", name: "web-main", headline: "keep the table?",
  state: "waiting", waiting_secs: 60, url: "", ref: REF, ...extra,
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

// SKEIN-1839. What would make it fail: `inboxItems` dropping the row's `if_declined`, or putting
// it anywhere but `stops`, which the detail draws under "What it stops"; or a row with none
// growing one.
test("a failed check carries what leaving it costs, where the detail draws it", () => {
  const items = inboxItems([
    row("setup", { name: "cover", headline: "started before the current isolation: web-main", fix: "`skein restart web-main`",
      if_declined: "web-main keeps the isolation it was started with for as long as it runs" }),
    row("question", { id: "q-1" }),
  ]);
  assert.equal(items[0].stops, "web-main keeps the isolation it was started with for as long as it runs");
  assert.equal(items[1].stops, "");
});

// What would make it fail: a CI row drawn as a box (an "Open box" for a repository), red drawn as
// anything but a failure, or a link that is not GitHub's kept.
test("a red default branch is a failure about its repository", () => {
  const items = inboxItems([
    row("ci", { name: "acme/web", state: "red", headline: "clippy failed on master at a1b2c3d",
      fix: "A later commit on master whose checks pass.", url: "https://github.com/acme/web/actions/runs/1/job/2" }),
    row("ci", { name: "acme/api", state: "red", headline: "test failed on main at b2c3d4e", url: "javascript:alert(1)" }),
  ]);
  assert.deepEqual(items.map(i => [i.tag, i.bad, i.box, i.check, i.text]), [
    ["CI failed", true, "", "acme/web", "clippy failed on master at a1b2c3d."],
    ["CI failed", true, "", "acme/api", "test failed on main at b2c3d4e."],
  ]);
  assert.equal(items[0].link, "https://github.com/acme/web/actions/runs/1/job/2");
  assert.equal(items[1].link, "");
  assert.equal(items[0].fix, "A later commit on master whose checks pass.");
  assert.deepEqual(inboxAnswers(items[0], null).choices, []);
  assert.notEqual(items[0].key, items[1].key);
});

// SKEIN-1567. A request queue the server could not read is a row of its own
// (`queue::unread_rows`), and the Inbox draws it rather than reading the queue as empty. What would
// make it fail: the `unread` source unknown to the Inbox (dropped, as an unknown source is, so the
// list reads "Nothing needs you right now"), drawn as a box (an "Open box" for a queue), not drawn
// as a failure, its sentence left open, its cost dropped, or an answer offered for it.
test("a queue the server could not read says so in the Inbox", () => {
  const items = inboxItems([
    row("unread", { name: "questions", state: "unreadable", waiting_secs: null,
      headline: "Could not read questions: the fleet sandbox is not running",
      if_declined: "Anything waiting there is missing from this list until it can be read." }),
  ]);
  assert.equal(items.length, 1, "an unreadable queue was dropped from the Inbox");
  assert.deepEqual([items[0].tag, items[0].bad, items[0].box, items[0].check, items[0].text], [
    "Could not read", true, "", "questions", "Could not read questions: the fleet sandbox is not running.",
  ]);
  assert.equal(items[0].stops, "Anything waiting there is missing from this list until it can be read.");
  assert.deepEqual(inboxAnswers(items[0], null).choices, []);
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

// What would make it fail: only the questions' list being looked at, so a package request whose own
// list has not been read is said to be gone from it.
test("a request's list is unread until that list itself has been read", () => {
  const unread = { asks: [], packages: null, writes: null };
  const [question, wanted, write] = inboxItems([row("question"), row("package"), row("git-write")]);
  assert.equal(inboxRecordUnread(question, unread), false);
  assert.equal(inboxRecordUnread(wanted, unread), true);
  assert.equal(inboxRecordUnread(wanted, { ...unread, packages: [] }), false);
  assert.equal(inboxRecordUnread(write, unread), true);
  assert.equal(inboxRecordUnread({ source: "identity" }, { asks: [], identities: null }), true);
  assert.equal(inboxRecordUnread({ source: "identity" }, { asks: [], identities: [] }), false);
});

// What would make it fail: the body built from the row's headline instead of the record, a typed
// reply sent without the question it answers, or the options' labels changed on the way.
test("a question's answers send back the question as the page showed it", () => {
  const [item] = inboxItems([row("question", { id: "q 1" })]);
  const record = { id: "q 1", box: "web-main", question: "Staging or <b>stub</b>?", options: ["Staging", "Local stub"] };
  const a = inboxAnswers(item, record);
  const shown = { question: "Staging or <b>stub</b>?", options: ["Staging", "Local stub"], recommended: "", item: "" };
  assert.deepEqual(a.choices.map(c => c.send), [
    { url: BY_REF, method: "POST", body: { ...shown, answer: "Staging" } },
    { url: BY_REF, method: "POST", body: { ...shown, answer: "Local stub" } },
  ]);
  assert.deepEqual(a.dismiss.send.body, { ...shown, dismiss: true });
  assert.deepEqual(inboxReply(a, "  staging, but only once  "), {
    url: BY_REF, method: "POST", body: { ...shown, answer: "staging, but only once" },
  });
  assert.equal(inboxReply(a, "   "), null);
});

// SKEIN-1375. What would make it fail: the recommendation not put first, or not marked; the
// options sent back in the order drawn rather than the box's (the route echoes what the box
// wrote); a recommendation that is not one of the options marked anyway, or an item that is not
// a tracker id sent to be posted on.
test("a question's recommendation is first and marked, and its item goes with the answer", () => {
  const [item] = inboxItems([row("question", { id: "q-1" })]);
  const record = { id: "q-1", box: "web-main", question: "Which?", options: ["Staging", "Local stub", "Both"],
    recommended: "Local stub", item: "SKEIN-12" };
  const a = inboxAnswers(item, record);
  assert.deepEqual(a.choices.map(c => [c.label, c.note, c.recommended]),
    [["Local stub", "Recommended", true], ["Staging", "", false], ["Both", "", false]]);
  assert.deepEqual(a.choices[0].send.body, { question: "Which?", options: ["Staging", "Local stub", "Both"],
    recommended: "Local stub", item: "SKEIN-12", answer: "Local stub" });

  const odd = inboxAnswers(item, { ...record, recommended: "Neither", item: "SKEIN-12; rm" });
  assert.deepEqual(odd.choices.map(c => c.label), ["Staging", "Local stub", "Both"]);
  assert.ok(odd.choices.every(c => !c.recommended && !c.note));
  assert.equal(odd.choices[0].send.body.item, "");
  assert.equal(odd.choices[0].send.body.recommended, "");
});

// What would make it fail: a failed post said as posted, the gateway's reason dropped, or a word
// said for an answer that named no item.
test("what the page says once an answer is sent says whether it reached its item", () => {
  assert.deepEqual(inboxAnswerSaid("web-main", { item: "SKEIN-12", ok: true, why: "" }),
    { ok: true, text: "Sent to web-main, and posted on SKEIN-12." });
  assert.deepEqual(inboxAnswerSaid("web-main", { item: "SKEIN-12", ok: false, why: "NOT_FOUND: no item SKEIN-12" }),
    { ok: false, text: "Sent to web-main, but not posted on SKEIN-12: NOT_FOUND: no item SKEIN-12." });
  assert.equal(inboxAnswerSaid("web-main", { item: "SKEIN-12", ok: false, why: "the gateway returned nothing." }).text,
    "Sent to web-main, but not posted on SKEIN-12: the gateway returned nothing.");
  assert.equal(inboxAnswerSaid("web-main", undefined), null);
});

test("a request whose record has not been read has nothing to press", () => {
  const [item] = inboxItems([row("package", { id: "p-1" })]);
  assert.deepEqual(inboxAnswers(item, null).choices, []);
});

// SKEIN-2085: the first key is the narrowest yes. What would make it fail: a denial that records ("remember"), an approval that forgets, or the
// packages taken from the headline rather than the record.
test("a package's three answers, and a denial never records", () => {
  const [item] = inboxItems([row("package", { id: "p-1", headline: "apt: libnss3" })]);
  const a = inboxAnswers(item, { id: "p-1", box: "web-main", kind: "apt", packages: ["libnss3", "libvips"] });
  const shown = { kind: "apt", packages: ["libnss3", "libvips"] };
  assert.deepEqual(a.choices.map(c => [c.label, c.send.body]), [
    ["Approve once", { approve: true, remember: false, ...shown }],
    ["Approve", { approve: true, remember: true, ...shown }],
    ["Deny", { approve: false, remember: false, ...shown }],
  ]);
  assert.equal(a.reply, false);
});

// What would make it fail: "no expiry" sent as anything but 0, which the route reads as no expiry;
// the pair choice sent without `pair`, which the route would read as this box alone; `pair` sent
// on any other choice; a choice that says read only sent without `reads_only`, or one that lets the
// box push sent with it (SKEIN-2153); reading only not the first key.
test("access to another repo is granted for reading only, to push for a while or with no expiry, or for the pair of repos", () => {
  const [item] = inboxItems([row("git-write", { id: "w-1", headline: "acme/docs" })]);
  const a = inboxAnswers(item, { id: "w-1", box: "web-main", repo: "acme/docs" });
  assert.deepEqual(a.choices.map(c => [c.label, c.send.body.approve, c.send.body.hours, c.send.body.reads_only, c.send.body.pair]), [
    ["Read only, for a day", true, 24, true, undefined], ["Read only, with no expiry", true, 0, true, undefined],
    ["Read and push, for 1 hour", true, 1, false, undefined], ["Read and push, for a day", true, 24, false, undefined],
    ["Read and push, with no expiry", true, 0, false, undefined],
    ["Always for this pair of repos", true, 0, undefined, true], ["Deny", false, 24, undefined, undefined],
  ]);
  assert.equal(a.choices[0].note, "It can fetch acme/docs and cannot push to it");
  assert.equal(a.choices[0].send.url, BY_REF);
  assert.deepEqual(a.choices[5].send.body, { approve: true, hours: 0, pair: true, repo: "acme/docs" });
});

// SKEIN-2200. What would make it fail: the days not reaching what is sent, or the label saying another
// number than is sent; a choice that is not for days changed by them; a number the route refuses, or
// no number, sent as some other length instead of not at all; the field offered where no choice uses it.
test("access is given for as many days as the card says, and not at all for a number that is none", () => {
  const [item] = inboxItems([row("git-write", { id: "w-1", headline: "acme/docs" })]);
  const asked = { id: "w-1", box: "web-main", repo: "acme/docs" };
  const said = (record, days) => inboxAnswers(item, record, days).choices.map(c => [c.label, c.off ? null : c.send.body.hours]);
  assert.deepEqual(said(asked, "7"), [["Read only, for 7 days", 168], ["Read only, with no expiry", 0],
    ["Read and push, for 1 hour", 1], ["Read and push, for 7 days", 168], ["Read and push, with no expiry", 0],
    ["Always for this pair of repos", 0], ["Deny", 24]]);
  assert.deepEqual(said({ ...asked, reads_only: true }, "365")[3], ["Let it push too, for 365 days", 8760]);
  for (const none of ["", "0", "-3", "1.5", "366", "1e2", "seven"]) {
    const a = inboxAnswers(item, asked, none);
    assert.deepEqual(a.choices.filter(c => c.off).map(c => [c.label, c.send]),
      [["Read only, for some days", undefined], ["Read and push, for some days", undefined]], none);
    assert.equal(a.days, none);
  }
  assert.equal(inboxAnswers(item, asked).days, "1");
  assert.equal("days" in inboxAnswers(item, { ...asked, blocked: "No token.", read_blocked: "No token." }), false);
});

// SKEIN-2153. What would make it fail: an ask for reading offered a grant to push that does not say
// it is more than was asked, or the pair choice, which is for pushing; the card not saying which of the
// two the box asks for.
test("an ask for reading only is offered reading first, and letting it push as a choice that says it is more", () => {
  const [item] = inboxItems([row("git-write", { id: "w-1", headline: "acme/docs" })]);
  const a = inboxAnswers(item, { id: "w-1", box: "web-main", repo: "acme/docs", reads_only: true });
  assert.deepEqual(a.choices.map(c => [c.label, c.send.body.hours, c.send.body.reads_only]), [
    ["Read only, for a day", 24, true], ["Read only, with no expiry", 0, true],
    ["Let it push too, for 1 hour", 1, false], ["Let it push too, for a day", 24, false], ["Deny", 24, undefined],
  ]);
  assert.equal(inboxAsksFor(item, { repo: "acme/docs", reads_only: true }), "It asks to read acme/docs, and not to push to it.");
  assert.equal(inboxAsksFor(item, { repo: "acme/docs" }), "It asks to push to acme/docs.");
  for (const c of a.choices.slice(2, 4)) assert.match(c.note, /^More than it asked for: it can push to acme\/docs as well/);
});

// SKEIN-2153. What would make it fail: reading only offered when the host says nothing can serve it,
// or the reason not on the card; the grants to push withheld for it; reading only withheld because
// pushing is not possible; "it can only be denied" said while reading only is offered; the one
// reason that stops both said twice.
test("a card says before anything is pressed why reading only, or pushing, is not possible, and offers the other", () => {
  const [item] = inboxItems([row("git-write", { id: "w-1", headline: "acme/docs" })]);
  const asked = { id: "w-1", box: "web-main", repo: "acme/docs" };
  const reading = "The one token for acme/docs can push to it.";
  const noRead = { ...asked, read_blocked: reading };
  assert.deepEqual(inboxAnswers(item, noRead).choices.map(c => c.label), ["Read and push, for 1 hour",
    "Read and push, for a day", "Read and push, with no expiry", "Always for this pair of repos", "Deny"]);
  assert.deepEqual(inboxAccessBlocked(item, noRead).map(b => [b.lab, b.says, b.setting]),
    [["Why reading only is not possible now", reading, "identities"]]);

  const noPush = { ...asked, blocked: "No write token. Add one.", refusal: { by: "credential", says: "No write token." } };
  assert.deepEqual(inboxAnswers(item, noPush).choices.map(c => c.label), ["Read only, for a day", "Read only, with no expiry", "Deny"]);
  const [push, ...more] = inboxAccessBlocked(item, noPush);
  assert.deepEqual(more, []);
  assert.equal(push.lab, "Why it cannot be let push yet");
  assert.match(push.step, /Until then you can let it read only\.$/);

  const neither = { ...noPush, read_blocked: reading };
  assert.deepEqual(inboxAccessBlocked(item, neither).map(b => b.setting), ["identities", ""], "one way to Settings");
  assert.match(inboxWriteBlocked(item, neither).step, /Until then it can only be denied\.$/);
  const nobody = { ...asked, blocked: "No identity.", read_blocked: "No identity.", refusal: { by: "identity", says: "No identity." } };
  assert.deepEqual(inboxAccessBlocked(item, nobody).map(b => b.lab), ["Why it cannot be granted yet"]);
  assert.deepEqual(inboxAccessBlocked(item, asked), []);
});

// A request the host says nothing can serve (`blocked`, and `refusal` in parts, SKEIN-1706).
// What would make it fail: a grant still offered beside the reason, which the route can only
// refuse; Deny lost with them; the reason not given; "add a token" offered as the fix for a box
// whose identity cannot act for the repository at all (a box of a repository that lives only on
// this machine), which no token changes; grants withheld from a request that carries no reason.
test("a write request nothing can serve offers only Deny, says why, and says what to do", () => {
  const [item] = inboxItems([row("git-write", { id: "w-1", headline: "acme/docs" })]);
  const asked = { id: "w-1", box: "web-main", repo: "acme/docs" };
  const noToken = {
    ...asked,
    blocked: "No write token can be made for acme/docs: Personal has no token ticked for it, and no GitHub App. Tick acme/docs on a token of the identity that acts for it, or add one, under Settings → GitHub identities, then grant this.",
    read_blocked: "Nothing here can read acme/docs.",
    refusal: { by: "credential", says: "No write token can be made for acme/docs: Personal has no token ticked for it, and no GitHub App." },
  };
  const a = inboxAnswers(item, noToken);
  assert.deepEqual(a.choices.map(c => [c.label, c.send.body.approve]), [["Deny", false]]);
  const why = inboxWriteBlocked(item, noToken);
  assert.equal(why.says, noToken.refusal.says);
  assert.equal(why.setting, "identities");
  assert.match(why.step, /Add a token that covers acme\/docs/);
  assert.doesNotMatch(why.step + why.says, /Settings →/, "the host's Settings path is not this page's step");

  const machineOnly = {
    id: "w-2", box: "notes-main", repo: "acme/docs",
    blocked: "notes-main cannot be given write access to acme/docs: notes-main belongs to no GitHub repository, so it has no GitHub identity to act as.",
    read_blocked: "It has no GitHub identity.",
    refusal: { by: "identity", says: "notes-main cannot be given write access to acme/docs: notes-main belongs to no GitHub repository, so it has no GitHub identity to act as." },
  };
  const [mine] = inboxItems([row("git-write", { id: "w-2", name: "notes-main", headline: "acme/docs" })]);
  assert.deepEqual(inboxAnswers(mine, machineOnly).choices.map(c => c.label), ["Deny"]);
  const none = inboxWriteBlocked(mine, machineOnly);
  assert.match(none.says, /belongs to no GitHub repository/);
  assert.equal(none.setting, "", "no token fixes an identity's refusal, so no page is offered for one");
  assert.doesNotMatch(none.step, /Add a token/);

  // A box whose own repository has no identity yet (SKEIN-1717): choosing one fixes it, on GitHub
  // identities, so that page is offered and the step says to choose, not to add a token.
  const unassigned = {
    id: "w-3", box: "web-main", repo: "acme/docs",
    blocked: "web-main cannot be given write access to acme/docs: web-main's own repository acme/web has no GitHub identity, so its boxes have no GitHub access until one is chosen for it. Choose one in the Identity column beside acme/web, under Settings → GitHub identities, then grant this.",
    read_blocked: "It has no GitHub identity.",
    refusal: { by: "unassigned", says: "web-main cannot be given write access to acme/docs: web-main's own repository acme/web has no GitHub identity, so its boxes have no GitHub access until one is chosen for it." },
  };
  assert.deepEqual(inboxAnswers(item, unassigned).choices.map(c => c.label), ["Deny"]);
  const choose = inboxWriteBlocked(item, unassigned);
  assert.equal(choose.says, unassigned.refusal.says);
  assert.equal(choose.setting, "identities", "choosing the repo's identity is done on GitHub identities");
  assert.match(choose.step, /Choose an identity for this box's own repo in the Identity column beside it/);
  assert.doesNotMatch(choose.step, /Add a token|Settings →/);

  // One the owner set to no identity (SKEIN-2031): the same page, and the step says whose choice it was.
  const declined = inboxWriteBlocked(item, { ...unassigned, refusal: { by: "declined", says: "acme/web is set to No identity." } });
  assert.equal(declined.setting, "identities");
  assert.match(declined.step, /^You set this box's own repo to No identity\./);

  // Without the parts, the host's whole sentence is shown rather than nothing.
  assert.equal(inboxWriteBlocked(item, { ...asked, blocked: noToken.blocked }).says, noToken.blocked);
  // And a request with no reason is offered every grant.
  assert.equal(inboxWriteBlocked(item, asked), null);
  assert.equal(inboxAnswers(item, asked).choices.length, 7);
});

test("a disk ask is answered from the ask on its row, and a box's dialog only in its terminal", () => {
  const [disk, box] = inboxItems([
    row("disk", { id: "d-1", disk: { id: "d-1", mb: 20480 } }),
    row("box", { blocked: "question" }),
  ]);
  const a = inboxAnswers(disk, null);
  assert.deepEqual(a.choices.map(c => [c.send.url, c.send.body]), [
    [BY_REF, { mb: 20480, approve: true }],
    [BY_REF, { mb: 20480, approve: false }],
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
    ["Denied", "push to acme/docs", "d"],
    ['Answered "Yes"', "Keep it?", "a"],
  ]);
});

// SKEIN-1664. What would make it fail: `lists.rules` not read, a waiting ask listed as answered,
// accepted and declined told apart wrongly, or the rule's words not in the line.
test("answered today lists the boxes' rule asks the owner accepted or declined", () => {
  const now = new Date(2026, 11, 9, 15, 0);
  const at = (h, d = 9) => new Date(2026, 11, d, h, 0).toISOString();
  const ask = (extra) => ({ box: "web-two", id: "p-1", change: "edit", ids: ["o-1"], text: "branch from master",
    scope: "box", before: ["branch from main"], reason: "", at: at(8), state: "waiting", decided: "", ...extra });
  const got = inboxAnsweredToday({
    rules: [
      ask({ state: "accepted", decided: at(12) }),
      ask({ id: "p-2", change: "retract", text: "", before: ["never push"], state: "declined", decided: at(13) }),
      ask({ id: "p-3", change: "add", ids: [], before: [], text: "run clippy", scope: "repo", state: "accepted", decided: at(14) }),
      ask({ id: "p-4" }),
      ask({ id: "p-5", state: "accepted", decided: at(12, 8) }),
    ],
  }, now);
  assert.deepEqual(got.map(x => [x.what, x.text, x.box]), [
    ["Accepted", "a rule for every box of its repo: run clippy", "web-two"],
    ["Declined", "retracting a standing rule: never push", "web-two"],
    ["Accepted", "a standing rule changed to: branch from master", "web-two"],
  ]);
});

// SKEIN-1634. What would make it fail: `lists.disks` not read, a waiting ask listed as decided,
// approved and denied told apart wrongly, or the size not the one the box asked for.
test("answered today lists the boxes' disk asks the owner approved or denied", () => {
  const now = new Date(2026, 11, 9, 15, 0);
  const at = (h, d = 9) => new Date(2026, 11, d, h, 0).toISOString();
  const disk = extra => ({ box: "web-main", id: "d-1", size: "20g", mb: 20480, why: "the index", asked: at(8),
    state: "waiting", decided: "", ...extra });
  const got = inboxAnsweredToday({
    disks: [
      disk({ state: "approved", decided: at(12) }),
      disk({ box: "api-main", mb: 12902, state: "denied", decided: at(13) }),
      disk({ box: "docs-main" }),
      disk({ box: "old-main", state: "approved", decided: at(12, 8) }),
    ],
  }, now);
  assert.deepEqual(got.map(x => [x.what, x.text, x.box]), [
    ["Denied", "a disk allowance of 12.6 GB", "api-main"],
    ["Approved", "a disk allowance of 20 GB", "web-main"],
  ]);
});

test("leading up to this is one line a step, the agent's tools when it said nothing", () => {
  const ts = new Date(2026, 11, 9, 13, 5).toISOString();
  const steps = inboxSteps({ messages: [
    { role: "user", ts, text: "run the\nattest tests" },
    { role: "assistant", ts, text: "", tools: ["Bash(cargo test)", "Read(ci.yml)"] },
    { role: "assistant", ts, text: "x".repeat(300) },
    { role: "assistant", ts, text: "a subagent", sidechain: true },
    { role: "harness", ts, text: "a subagent finished" },
  ] });
  assert.deepEqual(steps.slice(0, 2), [
    { time: "13:05", who: "you", text: "run the attest tests" },
    { time: "13:05", who: "agent", text: "Bash(cargo test), Read(ci.yml)" },
  ]);
  assert.equal(steps[2].text.length, 160);
  assert.deepEqual(steps.slice(3).map(s => [s.who, s.text]), [["system", "a subagent finished"]]);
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
  // Fails on: Enter taken from a focused button, or a digit held down answering each item in turn.
  assert.equal(k("Enter"), "open-box");
  assert.equal(k("Enter", { onControl: true }), null);
  assert.equal(k("2", { onControl: true }), "answer-2");
  assert.equal(k("2", {}, { repeat: true }), null);
  assert.equal(k("j", {}, { repeat: true }), "next");
  assert.equal(k("Enter", {}, { repeat: true }), null);
  // Fails on: a digit answering the item the page moved to by itself, or a key that says nothing
  // about it (a digit, a repeat, a modifier alone) arming it.
  assert.equal(k("1", { moved: true }), null);
  assert.equal(k("j", { moved: true }), "next");
  assert.deepEqual([{ key: "1" }, { key: "x", repeat: true }, { key: "Shift" }, { key: "x" }, { key: "Tab" }].map(inboxKeyChooses), [false, false, false, true, true]);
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
      { box: "a", question: "Late?", state: "answered", answer: "Yes", late: true, decided: "2026-12-03T09:00:00Z" },
    ],
  });
  assert.deepEqual(got.map(x => x.what), ['Answered "Yes", after the box had moved on', "Dismissed", 'Answered "No"']);
});

// A permission prompt, spelled as `queue::Row` with its `PermissionRef` (SKEIN-1592).
const RULES = [{ type: "addRules", behavior: "allow", destination: "localSettings", rules: [{ toolName: "Bash", ruleContent: "git push:*" }] }];
const prompt = (extra = {}) => row("permission", {
  name: "web-two", id: "toolu_01", headline: "Bash: git push origin main", asked: "2026-12-09T10:00:00Z",
  permission: { tool: "Bash", input: { command: "git push origin main", description: "push" }, rules: RULES,
    rule_lines: ["allow Bash(git push:*)"], agent: "" },
  ...extra,
});

// What would make it fail: the prompt's row dropped (it was, before this: `permission` was no kind
// the Inbox knew), the box's own terminal-only row for the same ask kept beside it, or a prompt
// with nothing to echo back offered at all.
test("a permission prompt is one item, and the box's terminal-only row for it is left out", () => {
  const items = inboxItems([
    row("box", { name: "web-two", blocked: "permission", headline: "Run: git push" }),
    prompt(),
    row("box", { name: "web-three", blocked: "permission", headline: "Run: rm" }),
    prompt({ name: "web-four", id: "toolu_02", permission: undefined }),
  ]);
  assert.deepEqual(items.map(i => [i.source, i.tag, i.box]), [
    ["permission", "Permission", "web-two"],
    ["box", "Permission", "web-three"],
  ]);
  assert.equal(items[0].text, "Bash: git push origin main");
});

// What would make it fail: the answer sent with the tool, input or rules rebuilt or trimmed (the
// route refuses any that differ from the ask), the id or box in the wrong place, "Always allow"
// offered with no rule to save or not saying what it saves.
test("a permission prompt is answered with what it showed, and always only when there is a rule to save", () => {
  const item = inboxItems([prompt()])[0];
  const a = inboxAnswers(item, null);
  assert.deepEqual(a.choices.map(c => c.label), ["Allow", "Always allow", "Deny"]);
  assert.match(a.choices[1].note, /allow Bash\(git push:\*\)/);
  for (const [i, decision] of [[0, "allow"], [1, "always"], [2, "deny"]]) {
    assert.deepEqual(a.choices[i].send, {
      url: BY_REF, method: "POST",
      body: { tool: "Bash", input: { command: "git push origin main", description: "push" }, rules: RULES, decision },
    });
  }
  const none = inboxItems([prompt({ permission: { tool: "Read", input: { file_path: "/etc/hosts" }, rules: [], rule_lines: [], agent: "explore" } })])[0];
  assert.deepEqual(inboxAnswers(none, null).choices.map(c => c.label), ["Allow", "Deny"]);
  assert.deepEqual(inboxPermission(none), { tool: "Read",
    fields: [{ name: "file_path", text: "/etc/hosts", note: "", cut: null }], named: false, unshown: "", says: "", agent: "explore", saves: [] });
  assert.deepEqual(inboxPermission(item).saves, ["allow Bash(git push:*)"]);
  const odd = inboxItems([prompt({ permission: { tool: "mcp__x", input: { a: 1 }, rules: [], rule_lines: [], agent: "" } })])[0];
  assert.deepEqual([inboxPermission(odd).named, ...shownFields(inboxPermission(odd))], [true, ["a", "1"]]);
});

// SKEIN-2127. What would make it fail: the agent's words for a command left out, or said a second
// time over an input that is shown whole.
test("a permission prompt carries the agent's own description of the command, once", () => {
  assert.equal(inboxPermission(inboxItems([prompt()])[0]).says, "push");
  const whole = inboxPermission(inboxItems([prompt({ permission: { tool: "Task", input: { description: "look at it", prompt: "x" }, rules: [], rule_lines: [], agent: "" } })])[0]);
  assert.equal(whole.says, "");
  assert.deepEqual(shownFields(whole), [["description", "look at it"], ["prompt", "x"]]);
});

const asks = (tool, input) => inboxPermission(inboxItems([prompt({ permission: { tool, input, rules: [], rule_lines: [], agent: "" } })])[0]);

// SKEIN-2166. What would make it fail: any field of the input left out of what the panel draws, for
// a tool with a field that leads or one with none; a value that is no text drawn as nothing.
test("a permission prompt shows every field of what Allow approves", () => {
  for (const [tool, input, want] of [
    ["Edit", { file_path: "/w/a.rs", old_string: "one", new_string: "", replace_all: false },
      [["file_path", "/w/a.rs"], ["old_string", "one"], ["new_string", "(empty)"], ["replace_all", "false"]]],
    ["Write", { content: "a\nb", file_path: "/w/a.rs" }, [["file_path", "/w/a.rs"], ["content", "a\nb"]]],
    ["Bash", { command: "make", description: "build", timeout: 5, dangerouslyDisableSandbox: true },
      [["command", "make"], ["timeout", "5"], ["dangerouslyDisableSandbox", "true"]]],
    ["Grep", { pattern: "x", path: "/etc" }, [["path", "/etc"], ["pattern", "x"]]],
    ["WebFetch", { url: "https://example.test", prompt: "sum it up" }, [["url", "https://example.test"], ["prompt", "sum it up"]]],
    ["mcp__board__post", { url: "https://example.test", body: { to: ["a"] }, note: null },
      [["url", "https://example.test"], ["body", '{\n  "to": [\n    "a"\n  ]\n}'], ["note", "null"]]],
    ["Bash", { command: "make", description: { a: 1 } }, [["command", "make"], ["description", '{\n  "a": 1\n}']]],
    ["mcp__x", ["a"], [["input", '[\n  "a"\n]']]],
  ]) {
    const shown = asks(tool, input);
    assert.deepEqual(shownFields(shown), want, tool);
    assert.equal(shown.named, true, tool);
  }
});

// SKEIN-2166. What would make it fail: a long field cut with nothing said, or its whole not kept.
test("a long field of a prompt is cut with a note that says how long it is, and kept whole", () => {
  const tall = Array.from({ length: 84 }, (_, i) => `line ${i}`).join("\n");
  const [, content, wide] = asks("Write", { file_path: "/w/a", content: tall, wide: "w".repeat(1200) }).fields;
  assert.equal(content.text, tall);
  assert.equal(content.cut.text, tall.split("\n").slice(0, 12).join("\n"));
  assert.match(content.cut.says, /only its start.* in 84 lines/);
  assert.equal(wide.cut.text.length, 700);
  assert.match(wide.cut.says, /1,200 characters\./);
});

// SKEIN-2166. What would make it fail: a character that draws as nothing or reorders the text passed
// on as it is, an emoji taken for one, or an ask that came without its input shown as if that were all.
test("what a prompt cannot show, it says", () => {
  const [hidden, emoji] = asks("Write", { file_path: "a\u202egpj.sh", content: "done \u26a0\ufe0f\r\n" }).fields;
  assert.equal(hidden.text, "a\\u{202e}gpj.sh");
  assert.match(hidden.note, /do not show/);
  assert.deepEqual([emoji.text, emoji.note], ["done \u26a0\ufe0f\r\n", ""]);
  assert.match(asks("mcp__x", null).unshown, /cannot be shown here/);
  assert.match(asks("mcp__x", {}).unshown, /nothing to work on/);
});

// What a prompt draws of its input: each field's name and its text.
function shownFields(perm) { return perm.fields.map(f => [f.name, f.text]); }

// The agent's own question dialog, carried out as a permission row whose tool is AskUserQuestion
// (SKEIN-1369).
const QS = [{ question: "Which database?", header: "Database", multiSelect: false,
  options: [{ label: "Postgres", description: "as production" }, { label: "SQLite", description: "no server" }] }];
const dialogRow = (questions = QS, extra = {}) => prompt({
  id: "toolu_q1", headline: "Which database?",
  permission: { tool: "AskUserQuestion", input: { questions }, rules: [], rule_lines: [], agent: "" }, ...extra,
});

// What would make it fail: the dialog drawn as a tool to Allow (its answer would answer nothing),
// the box's terminal-only row kept beside it, or a tool prompt row hiding a box that asks a question.
test("a question dialog is a Question item, and the box's terminal-only row for it is left out", () => {
  const items = inboxItems([
    row("box", { name: "web-two", blocked: "question", headline: "Which database?" }),
    dialogRow(),
    row("box", { name: "web-three", blocked: "question", headline: "Which port?" }),
    prompt({ name: "web-three", id: "toolu_b1" }),
  ]);
  assert.deepEqual(items.map(i => [i.source, i.tag, i.box]), [
    ["permission", "Question", "web-two"],
    ["box", "Question", "web-three"],
    ["permission", "Permission", "web-three"],
  ]);
  assert.equal(inboxPermission(items[0]), null);
});

// What would make it fail: the answer not naming the question it answers word for word (the server
// and the plugin refuse any other), the questions not echoed back as they came, a choice that
// sends "allow", or no Dismiss.
test("one question is answered on the press, in its own words, or dismissed, never allowed", () => {
  const item = inboxItems([dialogRow()])[0];
  const a = inboxAnswers(item, null);
  const echo = { tool: "AskUserQuestion", input: { questions: QS }, rules: [] };
  assert.deepEqual(a.choices.map(c => [c.label, c.note]), [["Postgres", "as production"], ["SQLite", "no server"]]);
  assert.deepEqual(a.choices[1].send, { url: BY_REF, method: "POST",
    body: { ...echo, decision: "answer", answers: { "Which database?": "SQLite" } } });
  assert.deepEqual(inboxReply(a, "  the stub, for now "), { url: BY_REF, method: "POST",
    body: { ...echo, decision: "answer", answers: { "Which database?": "the stub, for now" } } });
  assert.deepEqual(a.dismiss.send.body, { ...echo, decision: "deny" });
  assert.ok(![...a.choices.map(c => c.send.body.decision)].includes("allow"));
  assert.equal(a.form, undefined);
});

// What would make it fail: several questions or a multi-select answered on the first press, picks
// joined in the order they were pressed rather than the box's (the engine's own order), a typed
// line not standing in for the picks, or an empty form sending an answer.
test("several questions, or several picks, answer through one form", () => {
  const two = [
    { question: "Which database?", header: "Database", multiSelect: false, options: QS[0].options },
    { question: "Which suites?", header: "Suites", multiSelect: true,
      options: [{ label: "unit" }, { label: "browser" }, { label: "fleet" }] },
  ];
  const item = inboxItems([dialogRow(two)])[0];
  const a = inboxAnswers(item, null);
  assert.deepEqual(a.choices, []);
  assert.equal(a.form.form, true);
  assert.deepEqual(a.form.questions.map(q => [q.question, q.multi]), [["Which database?", false], ["Which suites?", true]]);
  assert.equal(inboxDialogAnswers(a.form, {}, {}), null);
  const said = inboxDialogAnswers(a.form, { 1: ["fleet", "unit"] }, { 0: " MySQL " });
  assert.deepEqual(said, { "Which database?": "MySQL", "Which suites?": "unit, fleet" });
  assert.deepEqual(a.formSend(said).body, { tool: "AskUserQuestion", input: { questions: two }, rules: [], decision: "answer", answers: said });
  const empty = inboxItems([dialogRow([{ question: "  " }])])[0];
  assert.equal(inboxDialog(empty), null);
  // SKEIN-2166: a preview is said to be on its terminal alone. Fails with it dropped without a word.
  assert.equal(inboxDialog(inboxItems([dialogRow()])[0]).unshown, undefined);
  const drawn = [{ ...QS[0], options: [{ label: "Grid", preview: "| a | b |" }, { label: "List" }] }];
  assert.match(inboxDialog(inboxItems([dialogRow(drawn)])[0]).unshown, /only its terminal shows/);
  assert.deepEqual(inboxAnswers(empty, null).choices, [], "a dialog with no question offered Allow");
});

// SKEIN-2031: a repo nobody has chosen an identity for, as `queue::identity_rows` spells its row.
// What would make it fail: it drawn as a fault or as a box; an answer missing (each identity, then
// none), or sent anywhere but the repo's settings; or a failing scope check taken for the question.
test("a repo waiting for its identity is a question answered with an identity or none", () => {
  const asked = row("identity", { name: "web", id: "web", headline: "No GitHub identity is chosen for web.", if_declined: "no token" });
  const [q, fault] = inboxItems([asked, row("setup", { name: "gitgate", headline: "web uses GitHub identity work, which skein no longer has" })]);
  assert.deepEqual([q.tag, q.bad, q.box, q.check, q.stops], ["Choose an identity", false, "", "web", "no token"]);
  assert.deepEqual([fault.tag, fault.bad, fault.check], ["Failed check", true, "gitgate"]);
  assert.deepEqual(inboxAnswers(q, inboxRecord(q, {})).choices, [], "nothing to press until the identities are read");
  const lists = { identities: [{ id: "me", name: "Personal" }, { id: "bot", name: "" }] };
  const { choices } = inboxAnswers(q, inboxRecord(q, lists));
  const sent = choices.filter(c => c.send);
  assert.deepEqual(sent.map(c => [c.label, c.send.body.identity]), [["Personal", "me"], ["bot", "bot"], ["No identity", ""]]);
  assert.deepEqual([...new Set(sent.map(c => c.send.url))], ["/api/repos/web/settings"]);
});

// SKEIN-2127. What would make it fail: a person with no identity yet offered No identity alone, or
// the way to add one answering the question.
test("a repo waiting for its identity can be given one that is not made yet", () => {
  const q = inboxItems([row("identity", { name: "web", id: "web", headline: "No GitHub identity is chosen for web." })])[0];
  const { choices } = inboxAnswers(q, inboxRecord(q, { identities: [] }));
  assert.deepEqual(choices.map(c => c.label), ["Add an identity", "No identity"]);
  assert.equal(choices[0].identities, "new");
  assert.equal(choices[0].send, undefined);
});

// SKEIN-1646: a box's ask to change a standing rule, as `request::waiting::rules` spells its row.
const ruleAsk = (extra = {}) => row("rule", {
  name: "web-two", id: "p-1", headline: "Change a standing rule to: branch from master",
  why: "main is gone", asked: "2026-12-09T10:00:00Z",
  rule: { change: "edit", ids: ["o-1"], before: ["branch from main"], text: "branch from master", scope: "box" },
  ...extra,
});

// What would make it fail: `rule` rows dropped (no kind the Inbox knew), one with no ask to answer
// kept, the box's reason not carried, or the rule before and after not read off the row.
test("a box's ask to change a standing rule is one item, with the rule before and after", () => {
  const items = inboxItems([ruleAsk(), ruleAsk({ name: "web-three", rule: undefined }), ruleAsk({ name: "web-four", id: "" })]);
  assert.deepEqual(items.map(i => [i.source, i.tag, i.box, i.id]), [["rule", "Standing rule", "web-two", "p-1"]]);
  assert.equal(items[0].why, "main is gone");
  assert.deepEqual(inboxRule(items[0]), {
    change: "edit", what: "Change a rule", before: ["branch from main"], after: "branch from master", repoWide: false, everyBox: false,
  });
  const retract = inboxItems([ruleAsk({ rule: { change: "retract", ids: ["o-1"], before: ["never push"], text: "", scope: "box" } })])[0];
  assert.deepEqual([inboxRule(retract).before, inboxRule(retract).after], [["never push"], ""]);
  const repo = inboxItems([ruleAsk({ rule: { change: "add", ids: [], before: [], text: "run clippy", scope: "repo" } })])[0];
  assert.deepEqual([inboxRule(repo).repoWide, inboxRule(repo).after], [true, "run clippy"]);
  assert.equal(inboxRule(inboxItems([prompt()])[0]), null);
});

// What would make it fail: Accept or Decline sent anywhere but the reply path by the row's ref, or
// with another action; or a repo-wide add not saying it reaches every box of the repo.
test("a rule ask is accepted or declined by its ref", () => {
  const a = inboxAnswers(inboxItems([ruleAsk()])[0], null);
  assert.deepEqual(a.choices.map(c => c.label), ["Accept", "Decline"]);
  for (const [i, action] of [[0, "accept"], [1, "decline"]]) {
    assert.deepEqual(a.choices[i].send, { url: BY_REF, method: "POST", body: { action } });
  }
  const repo = inboxItems([ruleAsk({ rule: { change: "add", ids: [], before: [], text: "run clippy", scope: "repo" } })])[0];
  assert.match(inboxAnswers(repo, null).choices[0].note, /every box of its repo/i);
});

// SKEIN-1563: every kind the owner answers goes to the one reply path, by the ref its row carries,
// and nowhere else. What would make it fail: any kind still sending to its own route, or by the
// request's id rather than the ref; the ref not percent-encoded into the path; a row the server
// gave no ref offering an answer it could only send nowhere.
test("every kind is answered through the one reply path, by its row's ref", () => {
  const records = {
    "question": { id: "q-1", box: "web-main", question: "Which?", options: ["A", "B"] },
    "package": { id: "p-1", box: "web-main", kind: "apt", packages: ["libnss3"] },
    "git-write": { id: "w-1", box: "web-main", repo: "acme/docs" },
  };
  const rows = [
    row("question", { id: "q-1", ref: "q2 x" }),
    row("package", { id: "p-1", ref: "q2 x" }),
    row("git-write", { id: "w-1", ref: "q2 x" }),
    row("disk", { id: "d-1", disk: { id: "d-1", mb: 20480 }, ref: "q2 x" }),
    prompt({ ref: "q2 x" }),
    ruleAsk({ ref: "q2 x" }),
  ];
  const items = inboxItems(rows);
  assert.deepEqual(items.map(i => i.source), ["question", "package", "git-write", "disk", "permission", "rule"]);
  for (const item of items) {
    const a = inboxAnswers(item, records[item.source] || null);
    const sends = [...a.choices.map(c => c.send), ...(a.dismiss ? [a.dismiss.send] : [])];
    assert.ok(sends.length >= 2, `${item.source} offers answers`);
    for (const send of sends) {
      assert.deepEqual([send.url, send.method], ["/api/queue/q2%20x", "POST"], `${item.source} sent elsewhere`);
      assert.equal(send.body.box, undefined, `${item.source} names a box the ref already names`);
    }
    const bare = inboxItems([{ ...rows[items.indexOf(item)], ref: undefined }])[0];
    assert.deepEqual(inboxAnswers(bare, records[item.source] || null).choices, [], `${item.source} with no ref`);
  }
});

// What would make it fail: an item that only the agent's sign-in can clear offering nothing to
// press, or something to send; the runtime not carried to the terminal the page opens.
test("an item carrying a login offers one answer, which opens that runtime's sign-in", () => {
  const got = inboxAnswers({ source: "login", login: "claude", key: "login/claude" }, null);
  assert.deepEqual(got.choices.map(c => [c.label, c.login, !!c.send]), [["Log in to claude", "claude", false]]);
  assert.equal(got.reply, false);
  const check = inboxAnswers({ source: "setup", check: "agent_login", login: "claude" }, null);
  assert.deepEqual(check.choices.map(c => c.login), ["claude"]);
  assert.deepEqual(inboxAnswers({ source: "setup", check: "agent_login" }, null).choices, []);
});

// What would make it fail (SKEIN-1760): a row naming boxes to restart offering nothing to press, or
// something to send rather than the box's own Restart; one answer for two boxes.
test("an item carrying boxes to restart offers a restart of each, which the page carries out", () => {
  const got = inboxAnswers({ source: "setup", check: "agent_login", restarts: ["web-main", "api-fix"] }, null);
  assert.deepEqual(got.choices.map(c => [c.label, c.restart, !!c.send]), [["Restart web-main", "web-main", false], ["Restart api-fix", "api-fix", false]]);
  assert.equal(got.reply, false);
  assert.deepEqual(inboxAnswers({ source: "setup", check: "agent_login", restarts: [] }, null).choices, []);
});

// The owner's clock, as the page passes it: the time of day, in UTC here so the test is the same
// in every zone.
const hhmm = iso => new Date(iso).toISOString().slice(11, 16);

// What would make it fail: a refused press for a withdrawn or replaced question said as the
// server's bare words, or without who and when; a withdrawn question's typed answer kept (the
// owner's answer 4); any other refusal read as a stale card.
test("a press on a question the box withdrew or replaced says who and when, and that nothing was sent", () => {
  assert.deepEqual(inboxStale({ stale: "withdrawn", box: "web-main", by: "x-1", at: "2026-12-15T10:03:20Z" }, hhmm),
    { text: "web-main withdrew this at 10:03. Nothing was sent.", withdrawn: true, by: "" });
  assert.deepEqual(inboxStale({ stale: "superseded", box: "web-main", by: "q-2", at: "2026-12-15T10:05:00Z" }, hhmm),
    { text: "web-main changed this at 10:05. Nothing was sent; answer its new version.", withdrawn: false, by: "q-2" });
  assert.equal(inboxStale({ error: "question q-1 is already answered" }, hhmm), null);
  assert.equal(inboxStale(null, hhmm), null);
});

// What would make it fail: an answer that came second said as a generic failure, or cut, rather
// than in the route's sentence naming the first; its typed line kept; a stale card's 409, or any
// other refusal, read as one that came second (SKEIN-1564).
test("an answer that came second says what the first said, whole", () => {
  const lost = "web-main's question was already answered, at 2026-12-15T10:03:20Z: \"Staging\". Yours came second, so it changed nothing.";
  assert.deepEqual(inboxRefused(refusalOf(409, "", `${lost}\n`), hhmm), { text: lost, withdrawn: false, answered: true });
  const stale = JSON.stringify({ stale: "withdrawn", box: "web-main", by: "x-1", at: "2026-12-15T10:03:20Z" });
  assert.deepEqual(inboxRefused(refusalOf(409, "", stale), hhmm),
    { text: "web-main withdrew this at 10:03. Nothing was sent.", withdrawn: true, answered: false });
  assert.deepEqual(inboxRefused(refusalOf(400, "", "an answer is one line of text"), hhmm),
    { text: "an answer is one line of text", withdrawn: false, answered: false });
  assert.deepEqual(inboxRefused(refusalOf(502, "", ""), hhmm), { text: "Not recorded (HTTP 502).", withdrawn: false, answered: false });
});

// What would make it fail: a changed card's answers enabled before it has stood still for five
// seconds, or left disabled after; the old version or the time it changed not shown; a question
// that asks again after an answer drawn as changed, or not said as asking again.
test("a changed card says so, shows its old version, and waits five seconds before it can be answered", () => {
  const changed = Date.parse("2026-12-15T10:05:00Z");
  const record = { id: "q-2", box: "web-main", supersedes: "q-1", changed: "2026-12-15T10:05:00Z",
    before: { question: "keep the table?", options: ["Keep it"] } };
  const early = inboxChanged(record, changed + 1000, hhmm);
  assert.equal(early.text, "Changed by the box at 10:05");
  assert.deepEqual(early.before, { question: "keep the table?", options: ["Keep it"] });
  assert.equal(early.still, false);
  assert.equal(early.waitMs, INBOX_STILL_MS - 1000);
  assert.equal(inboxChanged(record, changed + INBOX_STILL_MS, hhmm).still, true);
  assert.deepEqual(inboxChanged({ id: "q-3", again: { id: "q-2", state: "answered", at: "2026-12-15T09:40:00Z" } }, changed, hhmm),
    { text: "Asks again; the last request was answered at 09:40", before: null, still: true, waitMs: 0 });
  assert.equal(inboxChanged({ id: "q-4" }, changed, hhmm), null);
});

// What would make it fail: the selection jumping to the top when the box replaces the question the
// owner was on, or following a question of another box that happens to name the same id.
test("the card that replaced a question takes over its selection", () => {
  const items = inboxItems([
    row("question", { id: "q-9", name: "web-two" }),
    row("question", { id: "q-2", name: "web-main" }),
  ]);
  const lists = { asks: [{ id: "q-9", box: "web-two", supersedes: "q-1" }, { id: "q-2", box: "web-main", supersedes: "q-1" }] };
  assert.equal(inboxSuccessor(items, "question/web-main/q-1", lists), "question/web-main/q-2");
  assert.equal(inboxSuccessor(items, "question/web-main/q-7", lists), null);
  assert.equal(inboxSuccessor(items, "package/web-main/q-1", lists), null);
});

// SKEIN-2097. What would make it fail: a request said to be answered when its box withdrew it or
// nothing says so, another box's record of the same id read for this one's, or a check spoken of.
test("what a phone's list says of the ask that was open is what its record says", () => {
  const lists = { asks: [{ id: "q-1", box: "web-main", state: "answered" }, { id: "q-1", box: "web-two", state: "withdrawn" }, { id: "q-2", box: "web-main", state: "waiting" }] };
  const answered = "The request you had open from web-main was answered elsewhere.";
  const maybe = "The request you had open from web-main is no longer waiting. It may have been answered elsewhere.";
  assert.equal(inboxLeftSays("question/web-main/q-1", lists), answered);
  assert.equal(inboxLeftSays("question/web-two/q-1", lists), "web-two withdrew the request you had open.");
  assert.equal(inboxLeftSays("question/web-main/q-2", lists), maybe);
  // Each kind skein keeps a record of, by its own list and its own states.
  const each = { packages: ["package", "failed"], writes: ["git-write", "granted"], disks: ["disk", "denied"], rules: ["rule", "declined"] };
  for (const [list, [source, state]] of Object.entries(each)) {
    const of = said => ({ [list]: [{ id: "x-1", box: "web-main", state: said }] });
    assert.equal(inboxLeftSays(`${source}/web-main/x-1`, of(state)), answered, source);
    assert.equal(inboxLeftSays(`${source}/web-main/x-1`, of("pending")), maybe, source);
  }
  assert.equal(inboxLeftSays("permission/web-main/toolu_1", lists), maybe);
  assert.equal(inboxLeftSays("package/web-main/p-1", {}), maybe);
  for (const key of ["", null, "setup/agent_login/", "login/claude", "turn/web-main"]) assert.equal(inboxLeftSays(key, lists), "");
});

// What would make it fail: a withdrawn question missing from what was decided today, said without
// the box that withdrew it, or a replaced one listed as though decided.
test("answered today lists a question the box withdrew, and not one it replaced", () => {
  const decided = inboxDecided({ asks: [
    { id: "q-1", box: "web-main", question: "keep it?", state: "withdrawn", decided: "2026-12-15T10:03:00Z" },
    { id: "q-2", box: "web-main", question: "keep it?", state: "superseded", decided: "2026-12-15T10:04:00Z" },
  ] });
  assert.deepEqual(decided.map(d => [d.what, d.text, d.box]), [["Withdrawn by web-main", "keep it?", "web-main"]]);
});

// SKEIN-2085. The three groups under what needs you.
const NOW = Date.parse("2026-12-25T12:00:00Z");
const grouped = async (rows, boxes, more = {}) => {
  const { groupOf, labelOf } = await import("../src/groups.mjs");
  const { railDot } = await import("../src/rail.mjs");
  return inboxBoxes({ rows, rowsAt: NOW, boxes, boxesAt: NOW, jobs: null, needs: inboxItems(rows), dotOf: s => railDot(s, groupOf), labelOf, now: NOW, ...more });
};
const ended = (name, extra = {}) => ({
  source: "box", need: "your-attention", repo: "web", name, headline: "Tests pass.",
  state: "waiting", waiting_secs: 30, url: `/#box=${name}`, last_said: "Tests **pass**.\nNothing is pushed.", finish: "t1", ...extra,
});

// What would make it fail: a turn-end counted as an item that needs you (SKEIN-1569) or given what a
// chat could send, a box listed twice, one answered or dismissed still listed, one already at work
// again still listed, or skein's own line about a turn lost behind the box's last words.
test("a finished box is one row under Finished, with its last words, until it is answered or works again", async () => {
  const rows = [
    ended("box-a", { waiting_secs: 300 }), ended("box-a"),
    ended("box-b", { aside: true }),
    ended("box-c"),
    ended("box-d", { state: "needs-input", need: "you", blocked: "question" }),
    ended("box-e", { headline: "The model refused this turn." }),
    ended("box-f", { headline: "", last_said: "", finish: "" }),
  ];
  const g = await grouped(rows, [{ name: "box-c", state: "working", headline: "On it" }, { name: "box-d", state: "needs-input" }]);
  assert.deepEqual(g.finished.map(i => [i.box, i.text, i.note, i.secs]), [
    ["box-a", "Tests pass. Nothing is pushed.", "", 300],
    ["box-e", "The model refused this turn.", "The model refused this turn.", 30],
    ["box-f", "It has said nothing yet.", "", 30],
  ]);
  assert.deepEqual(inboxItems(rows).map(i => i.box), ["box-d"]);
  assert.deepEqual(g.working.map(i => i.box), ["box-c"]);
  for (const i of g.finished) assert.ok(!i.ref && !("says" in i), `a finished row carries something to send on: ${JSON.stringify(i)}`);
  // Finished by the board, with the queue's row still the one of its work: listed at once.
  const soon = await grouped([ended("box-a", { state: "working" })], [{ name: "box-a", state: "waiting", headline: "Done.", last_said: "Done.", finish: "t2", waiting_since: "2026-12-25T11:59:00Z" }]);
  assert.deepEqual(soon.finished.map(i => [i.box, i.text, i.finish, i.secs]), [["box-a", "Done.", "t2", 60]]);
  assert.deepEqual(await grouped(undefined, undefined), { finished: [], silent: [], working: [] });
});

// What would make it fail: a box that stopped reporting drawn as working, one with a heavy job queued
// or running called silent, the time taken from anything but its last heartbeat, a stopped box in
// either group, or a box that needs you listed again below.
test("a box that stopped reporting is silent, unless a heavy job of its is queued or running", async () => {
  const quiet = name => ({ name, state: "not-reporting", task: "building", engine_seen: "2026-12-25T11:13:00Z" });
  const boxes = [quiet("box-a"), { ...quiet("box-b"), age_secs: 2820 }, quiet("box-c"), quiet("box-d"), { name: "box-e", state: "stale" },
    { name: "box-f", state: "working", task: "", headline: " Running the tests ", age_secs: 5, working_since: "2026-12-25T11:48:00Z" },
    { name: "box-g", state: "working", age_secs: 720 }];
  const jobs = { jobs: [{ box: "box-b", state: "waiting", short: "cargo test", reason: "needs 4 cores, 1 free" }, { box: "box-c", state: "granted", short: "cargo build" }] };
  const g = await grouped([ended("box-d", { state: "error", need: "you" })], boxes, { jobs });
  assert.deepEqual(g.silent.map(i => [i.box, i.text, i.secs]), [["box-a", "building", 47 * 60]]);
  assert.deepEqual(g.working.map(i => [i.box, i.text, i.secs]), [
    ["box-b", "Waiting to run cargo test: needs 4 cores, 1 free", null],
    ["box-c", "Running cargo build", null],
    ["box-f", "Running the tests", 720],
    ["box-g", "working", 720],
  ]);
});

// SKEIN-2103. What would make it fail: a box whose session ended in no group, or said to be
// finished or silent without how it ended; or one whose heavy job still runs called silent.
test("a box whose session has ended is silent, and says so, unless a heavy job of its is queued or running", async () => {
  const over = "prompt_input_exit. Its session has ended: open the box's terminal to start it again.";
  const boxes = [
    { name: "box-a", state: "ended", task: "building", headline: over, engine_seen: "2026-12-25T11:50:00Z" },
    { name: "box-b", state: "ended", headline: "" },
    { name: "box-c", state: "ended", headline: over },
  ];
  const g = await grouped([], boxes, { jobs: { jobs: [{ box: "box-c", state: "granted", short: "cargo build" }] } });
  assert.deepEqual(g.silent.map(i => [i.box, i.text, i.note, i.secs]), [
    ["box-a", over, over, 600],
    ["box-b", "Its session has ended: open the box's terminal to start it again.", "Its session has ended: open the box's terminal to start it again.", null],
  ]);
  assert.deepEqual(g.finished, []);
  assert.deepEqual(g.working.map(i => [i.box, i.text]), [["box-c", "Running cargo build"]]);
});

// What would make it fail: an item about a box with no field, a message taking the place of an
// answer an ask takes in the owner's words, a field on an item with no box, one shown before its
// request is read, or a message that does not say which finish it answers.
test("every item about a box takes the owner's words, as its answer where it takes one and as a message where not", async () => {
  const words = (item, record, typed = " Go on. ") => {
    const send = inboxReply(inboxAnswers(item, record), typed);
    return send && [send.url, send.body];
  };
  const rows = [
    row("question", { id: "q-1", ref: "abcde" }), row("package", { id: "p-1", ref: "fghjk" }), row("disk", { ref: "mnpqr", disk: { id: "d-1", mb: 1024 } }),
    row("box", { name: "web-two", blocked: "permission" }), row("setup", { name: "hooks" }),
  ];
  const [q, p, d, b, s] = inboxItems(rows);
  const say = (box, text = "Go on.") => [`/api/boxes/${box}/say`, { text }];
  assert.deepEqual(words(q, { question: "keep?", options: [] }), ["/api/queue/abcde", { question: "keep?", options: [], recommended: "", item: "", answer: "Go on." }]);
  assert.equal(words(q, null), null);
  assert.deepEqual(words(p, { kind: "apt", packages: ["x"] }), say("web-main"));
  assert.deepEqual(words(d, null), say("web-main"));
  assert.deepEqual(words(b, null), say("web-two"));
  assert.equal(words(s, null), null);
  assert.equal(words(d, null, "  "), null);
  const g = await grouped([ended("box-a")], [{ name: "box-b", state: "working" }]);
  assert.deepEqual(words(g.finished[0], null), ["/api/boxes/box-a/say", { text: "Go on.", finish: "t1" }]);
  assert.deepEqual(words(g.working[0], null), say("box-b"));
  assert.deepEqual(inboxAnswers(g.finished[0], null).dismiss.send, { url: "/api/boxes/box-a/set-aside", method: "POST", body: { finish: "t1" } });
  assert.equal(inboxAnswers(g.working[0], null).dismiss, null);
});

// What would make it fail: everything new on the first visit, an item of unknown age called new, or
// one that came before the last visit ended.
test("an item is new when it came after the last visit ended", () => {
  assert.equal(inboxIsNew({ secs: 60 }, NOW, NOW - 90_000), true);
  assert.equal(inboxIsNew({ secs: 120 }, NOW, NOW - 90_000), false);
  assert.equal(inboxIsNew({ secs: 60 }, NOW, null), false);
  assert.equal(inboxIsNew({ secs: null }, NOW, 0), false);
});

// What would make it fail: a message said to be read at once by a box that is working, stopped or
// was started before the update that wakes it.
test("the sent line says where it went, what went, and when a message is read", () => {
  const when = (box, more) => inboxSentSays("web-one", "Go **on**.", { words: true, box, ...more }).when;
  assert.deepEqual(inboxSentSays("web-one", "Approve once"), { to: "Sent to web-one:", what: "Approve once", when: "" });
  assert.equal(inboxSentSays("web-one", "Yes", { posted: "SKEIN-1" }).when, "Posted on SKEIN-1.");
  assert.equal(when({ state: "waiting" }), "It reads this within a few seconds.");
  assert.match(when({ state: "waiting", stale: ["kit"] }), /^It reads this with your next message in its terminal/);
  assert.equal(when({ state: "waiting" }, { resets: "14:20" }), "It reads this when your Claude limit resets, at 14:20.");
  assert.equal(when({ state: "working" }), "It reads this when its turn ends.");
  assert.match(when({ state: "stale" }), /not running/);
  // A box in no list read so far, or one skein cannot tell about, is not said to be stopped.
  for (const box of [null, { state: "unknown" }]) assert.equal(when(box), "");
  assert.match(when({ state: "stale" }), /^It is not running/);
  assert.equal(inboxSentSays("w", "x".repeat(200)).what.length, 140);
});

// What would make it fail: a hint for a key that does nothing on the item open, or any with none open.
test("the key hints are the keys that do something on the item open", () => {
  const send = {};
  const does = (item, answers, many) => inboxHints(item, answers, many).map(([keys, d]) => `${keys.join("")} ${d}`);
  assert.deepEqual(does(null, null, true), []);
  assert.deepEqual(does({ box: "a" }, { choices: [send, send], words: () => send }, true), ["jk move", "12 answer", "r reply", "↵ open box"]);
  assert.deepEqual(does({ box: "" }, { choices: [] }, false), []);
});

// The agent's plan, as its permission row carries it (SKEIN-2028).
const PLAN_INPUT = { plan: "# Move the cache\n\n1. Copy it.", planFilePath: "/home/agent/.claude/plans/move.md" };
const planRow = () => prompt({
  id: "toolu_p1", headline: "its plan: Move the cache",
  permission: { tool: "ExitPlanMode", input: PLAN_INPUT, rules: [{ type: "setMode", mode: "acceptEdits", destination: "session" }], rule_lines: ["set the mode to acceptEdits"], agent: "" },
});

// What would make it fail: the plan drawn as a tool prompt (its JSON as a command, an "Always
// allow" that would approve the plans to come), the plan itself not carried to the page, or a
// send-back that does not carry the owner's words, or carries them as an approval.
test("a plan is a Plan item, approved once or sent back with the owner's words", () => {
  const item = inboxItems([planRow()])[0];
  assert.equal(item.tag, "Plan");
  assert.equal(inboxPermission(item), null);
  assert.deepEqual(inboxPlan(item), { plan: PLAN_INPUT.plan, file: PLAN_INPUT.planFilePath, fields: [] });
  // SKEIN-2166: what else approving it approves. Fails with the plan's other fields left out.
  const more = planRow();
  more.permission.input = { ...PLAN_INPUT, allowedPrompts: [{ tool: "Bash", prompt: "run the tests" }] };
  assert.deepEqual(shownFields(inboxPlan(inboxItems([more])[0])),
    [["allowedPrompts", JSON.stringify(more.permission.input.allowedPrompts, null, 2)]]);
  const a = inboxAnswers(item, null);
  const echo = { tool: "ExitPlanMode", input: PLAN_INPUT, rules: planRow().permission.rules };
  assert.deepEqual(a.choices.map(c => [c.label, c.send.body]), [["Approve", { ...echo, decision: "allow" }]]);
  assert.deepEqual(inboxReply(a, " Keep the old path too. ").body, { ...echo, decision: "deny", said: "Keep the old path too." });
  assert.deepEqual(a.dismiss.send.body, { ...echo, decision: "deny" });
  assert.ok(!JSON.stringify(a).includes('"always"'));
});

// What would make it fail: a box the Inbox cannot answer for not saying what it is stuck on or
// where it stopped, a second row kind for it, or a button other than the one that opens the box.
test("a box only its terminal can answer says what it is stuck on and its last message, and opens the box", () => {
  const items = inboxItems([
    row("box", { name: "web-two", blocked: "permission", headline: "Bash: rm -rf target", last_said: "I need to **clean** the build." }),
    row("box", { name: "web-three", headline: "Done with the first half." }),
  ]);
  assert.deepEqual(items.map(i => [i.box, i.tag]), [["web-two", "Permission"], ["web-three", "Needs you"]]);
  assert.deepEqual(inboxStuck(items[0]), { says: INBOX_STUCK.permission, last: "I need to **clean** the build." });
  assert.deepEqual(inboxStuck(items[1]), { says: INBOX_STUCK[""], last: "" });
  // What the headline says already is not said again under it.
  const [same] = inboxItems([row("box", { name: "web-four", headline: "API Error: 529 Overloaded", last_said: "API Error: 529 Overloaded" })]);
  assert.equal(inboxStuck(same).last, "");
  assert.deepEqual(inboxAnswers(items[0], null).choices.map(c => [c.label, c.open]), [["Open the box", "web-two"]]);
  assert.equal(inboxStuck(inboxItems([planRow()])[0]), null);
});

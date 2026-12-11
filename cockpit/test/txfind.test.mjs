import { strict as assert } from "node:assert";
import { test } from "node:test";
import { txFindBack, txFindHead, txFindQuery, txFindRanges, txFindWhere } from "../src/txfind.mjs";

test("a search asks for the trimmed words, whose messages, and one session or all", () => {
  // Fails if `who` is dropped (the you/agent choice then filters nothing), if `scope` is always
  // `session` (all sessions finds nothing older), or if the query is sent untrimmed.
  const q = s => Object.fromEntries(new URLSearchParams(s));
  assert.deepEqual(q(txFindQuery({ q: "  gearbox ", who: "user", all: false })), { q: "gearbox", who: "user", scope: "session" });
  assert.deepEqual(q(txFindQuery({ q: "gearbox", who: "assistant", all: true })), { q: "gearbox", who: "assistant", scope: "all" });
  // A side the server does not know is its own default, not a request it would refuse.
  assert.deepEqual(q(txFindQuery({ q: "x", who: "claude" })), { q: "x", who: "both", scope: "session" });
});

test("the line over the results counts them, says when the server stopped, and across how many sessions", () => {
  const hits = n => Array.from({ length: n }, () => ({}));
  assert.equal(txFindHead({ hits: [] }, false), "no matches");
  assert.equal(txFindHead({ hits: hits(1) }, false), "1 match");
  assert.equal(txFindHead({ hits: hits(2) }, false), "2 matches");
  assert.equal(txFindHead({ hits: hits(200), capped: true }, false), "showing the newest 200 matches");
  // Sessions are said only when every session was asked, and only when there was more than one.
  assert.equal(txFindHead({ hits: hits(3), sessions: 2 }, true), "3 matches in 2 sessions");
  assert.equal(txFindHead({ hits: hits(3), sessions: 2 }, false), "3 matches");
  assert.equal(txFindHead({ hits: [], sessions: 1 }, true), "no matches");
});

test("a hit says which session it is in only when every session was searched", () => {
  const d = { current: "abcdef0123456789" };
  assert.equal(txFindWhere({ session: "abcdef0123456789" }, d, true), "this session");
  assert.equal(txFindWhere({ session: "older-session-id" }, d, true), "session older-se");
  assert.equal(txFindWhere({ session: "older-session-id" }, d, false), "");
});

test("a window opened at a found message offers the way back, and the live tail offers none", () => {
  // Fails if an earlier session is offered "the latest" (that is the current session's word), or
  // if the live tail grows a button that goes nowhere.
  assert.equal(txFindBack({ current: false, latest: true }), "back to the current session");
  assert.equal(txFindBack({ current: false, latest: false }), "back to the current session");
  assert.equal(txFindBack({ current: true, latest: false }), "back to the latest");
  assert.equal(txFindBack({ current: true, latest: true }), "");
  assert.equal(txFindBack(null), "");
});

test("every occurrence is found whatever its case, and a query's regex characters mean themselves", () => {
  assert.deepEqual(txFindRanges("The Gearbox and the gearbox", "GEARBOX"), [[4, 11], [20, 27]]);
  assert.deepEqual(txFindRanges("cost is $1.50 (not 1x50)", "1.50"), [[9, 13]]);
  assert.deepEqual(txFindRanges("a(b)", "(b)"), [[1, 4]]);
  assert.deepEqual(txFindRanges("anything", "  "), []);
  assert.deepEqual(txFindRanges("aaaa", "aa"), [[0, 2], [2, 4]]);
});

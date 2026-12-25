import { strict as assert } from "node:assert";
import { test } from "node:test";
import { letInJoin, letInLine, letInOf, letInSaid, letInUndo, newPeer, peerWays } from "../src/letin.mjs";

const at = [{ address: "192.168.1.20:7879", label: "your local network (en0)" }];
const vm = letInOf({ on: true, open: true, place: "vm", addresses: at, address: at[0].address });
const off = letInOf({ on: false, open: false, place: "vm", addresses: at });

test("the switch says what is true of the port: off, open, stuck, or waiting on a command", () => {
  // Fails if a switch that is on is called open while the server says why it is not, if an answer
  // that never came reads as off, or if the host's command is offered without saying skein cannot
  // see its result.
  assert.match(letInSaid(off).said, /^Off: the port is closed/);
  assert.equal(letInSaid(vm).tone, "ok");
  const stuck = letInOf({ on: true, open: false, problem: "This computer could not open port 7879: Address already in use." });
  assert.deepEqual(letInSaid(stuck), { said: "This computer could not open port 7879: Address already in use.", tone: "bad" });
  assert.equal(letInSaid(letInOf(null)).tone, "bad");
  assert.equal(letInOf({ on: false, open: true }).open, false);
  const sbx = letInOf({ on: true, open: true, command: "sbx ports f --publish x", undo: "sbx ports f --unpublish x" });
  assert.match(letInSaid(sbx).said, /Run this once in a terminal on this computer:$/);
  assert.match(letInUndo(sbx).after, /cannot see from in here/);
  assert.equal(letInUndo(sbx).command, "sbx ports f --unpublish x");
  assert.equal(letInUndo(vm), null);
});

test("a line says it works once and until when, and is gone when its time is over", () => {
  // Fails if an expired line is still shown for copying, or its end is not said.
  const made = { line: "skein-pair://192.168.1.20:7879/AAAA", address: at[0].address, expires_at: 700 };
  const l = letInLine(made, 100, s => `t${s}`);
  assert.equal(l.line, made.line);
  assert.match(l.said, /^Works once, until t700\./);
  assert.equal(letInLine(made, 700, s => `t${s}`), null);
  assert.equal(letInLine(null, 0), null);
});

test("a join sends the pasted line, and an SSH destination only when one was given", () => {
  // Fails if an empty address is sent, which would be read as one the person typed.
  assert.deepEqual(letInJoin(" skein-pair://x/A\n", ""), { line: "skein-pair://x/A" });
  assert.deepEqual(letInJoin("skein-pair://x/A", " ssh://me@mini-01.example.net "), { line: "skein-pair://x/A", address: "ssh://me@mini-01.example.net" });
});

test("the machine that used the line is the one not there before", () => {
  assert.equal(newPeer([{ fleet_id: "a" }], [{ fleet_id: "a" }]), null);
  assert.equal(newPeer([{ fleet_id: "a" }], [{ fleet_id: "a" }, { fleet_id: "b", name: "air" }]).name, "air");
});

test("each pair says which way works, and what to do for the other", () => {
  // Fails if the two directions are swapped, if an answer older than `freshFor` counts, or if the
  // switch that is off is not the one named: this machine's when it cannot be reached, the other's
  // when that cannot.
  const peer = (heard, more) => ({ name: "air", address: "10.0.0.3:7879", heard: { at: 5, ...heard }, ...more });
  assert.deepEqual(peerWays(peer({ answered_ago: 3, asked_ago: 9 }), vm), { line: "Each reaches the other: jobs can go both ways.", fix: "" });

  const out = peerWays(peer({ answered_ago: 3, asked_ago: 31 }), off, 30);
  assert.equal(out.line, "One way works: this machine reaches air, so jobs can go there.");
  assert.match(out.fix, /turn on "Let my other machines reach this skein" above/);
  assert.match(peerWays(peer({ answered_ago: 3 }), vm).fix, /air has to reach one of this machine's addresses \(192\.168\.1\.20:7879\)/);

  const back = peerWays(peer({ asked_ago: 3, status: { lets_in: false } }), vm);
  assert.equal(back.line, "One way works: air reaches this machine, so its jobs can come here.");
  assert.match(back.fix, /turn on "Let my other machines reach this skein" on air/);
  assert.match(peerWays(peer({ asked_ago: 3, status: { lets_in: true, reached_at: ["10.0.0.3:7879"] } }), vm).fix, /reach one of air's addresses \(10\.0\.0\.3:7879\)/);
  assert.match(peerWays(peer({ asked_ago: 3 }, { address: "ssh://me@mini-01.example.net" }), vm).fix, /SSH tunnel to air/);

  // Fails if jobs are said to go to a machine that takes none, here or there.
  const none = peerWays(peer({ answered_ago: 3, asked_ago: 3, status: { takes_jobs: false } }), vm, 30, false);
  assert.equal(none.line, "Each reaches the other.");
  assert.match(none.fix, /run on air, turn on "Takes jobs from other machines" there\. For jobs from air to run here, turn on .* below\.$/);
  assert.doesNotMatch(peerWays(peer({ asked_ago: 3 }), vm, 30, false).line, /jobs/);

  assert.match(peerWays(peer({ answered_ago: 90, asked_ago: 90 }), vm).line, /^Neither/);
  assert.deepEqual(peerWays({ name: "air", heard: {} }, vm), { line: "", fix: "" });
});

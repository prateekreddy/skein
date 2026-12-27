import { strict as assert } from "node:assert";
import { test } from "node:test";
import { trkArmed, trkBoxWire, trkCard, trkName, trkNote, trkSaveBody } from "../src/tracking.mjs";

// Broken by: one sentence for every state (each match below); a usable connection counted among
// the half-configured ones, or the names not joined.
test("the page says whether there are connections, and which are not usable yet", () => {
  assert.match(trkNote({ connections: [] }).says, /^No connections yet\. A connection is one backlog/);
  assert.equal(trkNote(null).tone, "");
  const ready = trkNote({ connections: [{ id: "a", label: "A", ready: true, checked: true }] });
  assert.equal(ready.tone, "ok");
  assert.match(ready.says, /^Ready\. Each box is wired up on its own, from Wire up in its settings/);
  // SKEIN-2149: a gateway and token skein never tried are not said to be ready.
  const untried = trkNote({ connections: [{ id: "a", label: "A", ready: true, checked: true }, { id: "b", label: "B", ready: true, checked: false }] });
  assert.equal(untried.tone, "");
  assert.match(untried.says, /^B is saved and not checked: skein first tries a gateway and its token when a box is wired up/);
  const half = trkNote({ connections: [{ id: "a", label: "A", ready: true }, { id: "b", label: "B", ready: false }, { id: "c", label: "", ready: false }] });
  assert.equal(half.tone, "wait");
  assert.match(half.says, /^B and c are not usable yet: a connection needs both a gateway URL and a token/);
  assert.match(trkNote({ connections: [{ id: "b", label: "B", ready: false }] }).says, /^B is not usable yet/);
});

// Broken by: the state read from `token_set` alone; Remove offered while a repo chooses it (the
// server refuses it, `tracking::remove_connection`); the repos not named.
test("a connection's card says its state, who uses it, and refuses Remove while a repo chooses it", () => {
  const used = trkCard({ id: "p", label: "Plane", ready: true, checked: true, token_set: true, repos: ["acme", "beta"] });
  assert.deepEqual([used.state, used.tone], ["ready", "ok"]);
  const untried = trkCard({ id: "p", label: "Plane", ready: true, checked: false, token_set: true, repos: [] });
  assert.deepEqual([untried.state, untried.tone], ["not checked", "dim"]);
  assert.equal(used.used, "Used by acme and beta.");
  assert.equal(used.canRemove, false);
  assert.match(used.removeSays, /^acme and beta use it: choose another connection on those repos' pages first/);
  assert.equal(used.tokenHint, "stored on this machine");
  const one = trkCard({ id: "p", label: "Plane", ready: false, token_set: true, repos: ["acme"] });
  assert.equal(one.state, "no gateway URL");
  assert.match(one.removeSays, /^acme uses it: choose another connection on that repo's page first/);
  const free = trkCard({ id: "p", label: "", ready: false, token_set: false, repos: [] });
  assert.deepEqual([free.state, free.tone, free.canRemove], ["no token", "wait", true]);
  assert.equal(free.used, "No repo uses it yet.");
  assert.match(free.removeSays, /^Removing p deletes it and its stored Plane token from this machine\.$/);
  assert.match(free.forgetSays, /^Forgetting deletes p's stored Plane token from this machine\. Boxes already wired keep theirs/);
  assert.equal(free.tokenHint, "plane_api_…");
});

// Broken by: a blank token sent (which the server would store as a credential change), the token
// left out when one was typed, or a new card sent with an id.
test("a card saves whole, and a blank token leaves the stored one alone", () => {
  assert.deepEqual(trkSaveBody("p", { label: " Plane ", gateway_url: " https://g.example ", token: "  " }),
    { id: "p", label: "Plane", gateway_url: "https://g.example" });
  assert.deepEqual(trkSaveBody("", { label: "", gateway_url: "https://g.example", token: " plane_api_x " }),
    { id: null, label: "", gateway_url: "https://g.example", token: "plane_api_x" });
});

// Broken by: Wire up offered with no connection or for a stopped box (`sync_provision_box`
// refuses both); a wired box offered "Wire up" rather than a new token; the connection not named.
test("Wire up says what pressing it does, and is offered only for a running box with a connection", () => {
  const none = trkBoxWire({ effective_connection: "" }, true);
  assert.equal(none.disabled, true);
  assert.match(none.says, /claims work from nowhere/);
  const stopped = trkBoxWire({ effective_connection: "Plane" }, false, "stale");
  assert.deepEqual([stopped.disabled, stopped.label], [true, "Wire up Plane"]);
  assert.match(stopped.says, /not running/);
  // Nor of a box skein cannot tell about (SKEIN-2095).
  const unknown = trkBoxWire({ effective_connection: "Plane" }, false, "unknown");
  // Nor of a box in no list read so far, which is not said to be stopped (SKEIN-2158).
  assert.deepEqual(trkBoxWire({ effective_connection: "Plane" }, false), unknown);
  assert.equal(unknown.disabled, true);
  assert.match(unknown.says, /^skein cannot tell whether it is running/);
  // And what starts it (SKEIN-2011): a held-back button names the step that works instead.
  assert.match(stopped.says, /opening its Agent or Shell tab starts it/);
  const fresh = trkBoxWire({ effective_connection: "Plane", wired: false }, true);
  assert.deepEqual([fresh.disabled, fresh.label], [false, "Wire up Plane"]);
  assert.match(fresh.says, /Its agent sees the tracker from its next start/);
  const again = trkBoxWire({ effective_connection: "Plane", wired: true }, true);
  assert.deepEqual([again.disabled, again.label], [false, "Mint a new token at Plane"]);
  assert.equal(trkBoxWire(null, true).disabled, true);
});

// Broken by: Remove or Forget token armed by anything but the connection's name typed (an empty
// field, a prefix, the id of a connection that has a label, another case); the label not trimmed
// as the server trims it; a connection with no label not falling back to its id (SKEIN-1944).
test("Remove and Forget token stay disabled until the connection's name is typed exactly", () => {
  const plane = { id: "plane-1", label: " Work Plane " };
  assert.equal(trkName(plane), "Work Plane");
  for (const typed of ["", undefined, "Work", "work plane", "plane-1", "Work Plane!"]) {
    assert.equal(trkArmed(plane, typed), false, `armed by ${JSON.stringify(typed)}`);
  }
  assert.equal(trkArmed(plane, "Work Plane"), true);
  assert.equal(trkArmed(plane, "  Work Plane "), true, "spaces around it are forgiven, as the server forgives them");
  const bare = { id: "p", label: "" };
  assert.equal(trkName(bare), "p");
  assert.equal(trkArmed(bare, "p"), true);
  assert.equal(trkArmed(null, ""), false, "nothing to name is never armed");
});

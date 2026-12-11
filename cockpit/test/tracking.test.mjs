import { strict as assert } from "node:assert";
import { test } from "node:test";
import { trkBoxWire, trkCard, trkNote, trkSaveBody } from "../src/tracking.mjs";

// Broken by: one sentence for every state (each match below); a usable connection counted among
// the half-configured ones, or the names not joined.
test("the page says whether there are connections, and which are not usable yet", () => {
  assert.match(trkNote({ connections: [] }).says, /^No connections yet\. A connection is one backlog/);
  assert.equal(trkNote(null).tone, "");
  const ready = trkNote({ connections: [{ id: "a", label: "A", ready: true }] });
  assert.equal(ready.tone, "ok");
  assert.match(ready.says, /^Ready\. Each box is wired up on its own, from Wire up in its settings/);
  const half = trkNote({ connections: [{ id: "a", label: "A", ready: true }, { id: "b", label: "B", ready: false }, { id: "c", label: "", ready: false }] });
  assert.equal(half.tone, "wait");
  assert.match(half.says, /^B and c are not usable yet: a connection needs both a gateway URL and a token/);
  assert.match(trkNote({ connections: [{ id: "b", label: "B", ready: false }] }).says, /^B is not usable yet/);
});

// Broken by: the state read from `token_set` alone; Remove offered while a repo chooses it (the
// server refuses it, `tracking::remove_connection`); the repos not named.
test("a connection's card says its state, who uses it, and refuses Remove while a repo chooses it", () => {
  const used = trkCard({ id: "p", label: "Plane", ready: true, token_set: true, repos: ["acme", "beta"] });
  assert.deepEqual([used.state, used.tone], ["ready", "ok"]);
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
  assert.match(free.removeSays, /^Remove p\? skein forgets it and its Plane token/);
  assert.match(free.forgetSays, /^Forget the Plane token for p\? Boxes already wired keep theirs/);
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
  const stopped = trkBoxWire({ effective_connection: "Plane" }, false);
  assert.deepEqual([stopped.disabled, stopped.label], [true, "Wire up Plane"]);
  assert.match(stopped.says, /not running/);
  const fresh = trkBoxWire({ effective_connection: "Plane", wired: false }, true);
  assert.deepEqual([fresh.disabled, fresh.label], [false, "Wire up Plane"]);
  assert.match(fresh.says, /Its agent sees the tracker from its next start/);
  const again = trkBoxWire({ effective_connection: "Plane", wired: true }, true);
  assert.deepEqual([again.disabled, again.label], [false, "Mint a new token at Plane"]);
  assert.equal(trkBoxWire(null, true).disabled, true);
});

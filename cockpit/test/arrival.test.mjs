import { strict as assert } from "node:assert";
import { test } from "node:test";
import { repoIdentityAsk, repoTrackerOffer } from "../src/arrival.mjs";

const IDS = [{ id: "me", name: "Personal" }, { id: "work", name: "Work" }, { id: "spare", name: "" }];
const NOTE = "No identity here can reach synapse.";

// SKEIN-1751. What fails it: asking a repo that has an identity, or one that lives only on this
// machine (its page has its own row); a sentence other than the record's; the identities that each
// reach it not listed first; or a repo with none to pick from offered an empty pick.
test("a repo on GitHub with no identity is asked to pick one, in its record's own words", () => {
  assert.equal(repoIdentityAsk({ id: "synapse", identity: "work" }, IDS), null);
  assert.equal(repoIdentityAsk({ id: "synapse", machine_only: true }, IDS), null);

  const none = repoIdentityAsk({ id: "synapse", identity_note: NOTE }, IDS);
  assert.equal(none.says, NOTE);
  assert.deepEqual(none.choices.map(c => c.label), ["Personal", "Work", "spare"]);
  assert.equal(none.none, "");

  const two = repoIdentityAsk({ id: "synapse", identity_candidates: ["work", "spare"], identity_note: "two reach it" }, IDS);
  assert.deepEqual(two.choices.map(c => c.id), ["work", "spare", "me"], "the identities that reach it come first");

  const empty = repoIdentityAsk({ id: "synapse", identity_note: NOTE }, []);
  assert.deepEqual(empty.choices, []);
  assert.match(empty.none, /Settings → GitHub identities/);
  const bare = repoIdentityAsk({ id: "synapse" }, IDS);
  assert.equal(bare.says, "No GitHub identity is chosen for synapse.");
  assert.match(bare.stops, /no push, no gh and no private repos\. Choose No identity if they need/);
  assert.equal(repoIdentityAsk({ id: "synapse", no_identity: true }, IDS), null, "none on purpose is not asked about");
});

// SKEIN-1751. What fails it: offering for a repo that has a connection or kept no gateway; missing
// a connection added since for the same gateway (a trailing slash on either side included); or,
// with none, not saying where it was tracked and where to connect one.
test("a repo moved here is offered the connection here for the gateway it was tracked at", () => {
  const rec = { id: "synapse", tracker_gateway: "https://plane.example" };
  assert.equal(repoTrackerOffer({ ...rec, sync_connection: "ours" }, []), null);
  assert.equal(repoTrackerOffer({ id: "synapse" }, []), null);

  const conns = [{ id: "x", label: "Elsewhere", gateway_url: "https://x.example" }, { id: "ours", label: "Ours", gateway_url: "https://plane.example/" }];
  const found = repoTrackerOffer(rec, conns);
  assert.deepEqual(found.use, { id: "ours", button: "Use Ours" });
  assert.match(found.says, /tracked at https:\/\/plane\.example\. Ours here is for the same gateway/);

  const missing = repoTrackerOffer(rec, conns.slice(0, 1));
  assert.equal(missing.use, null);
  assert.match(missing.says, /tracked at https:\/\/plane\.example, and no connection here is for that gateway/);
  assert.match(missing.says, /Settings → Work tracking/);
});

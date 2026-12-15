// Approving a package installs it under every box in the fleet, so the decision the cockpit sends
// has to be exactly the one its owner made.
//
// Approving records the package by default, so a rebuilt sandbox installs it again; "Approve once"
// installs it now, and a rebuilt sandbox comes back without it. A denial must never record
// anything. That is the Inbox's (SKEIN-1634): what its answers send is `inboxAnswers` and which
// record they are built from is `inboxRecord`, both in `cockpit/src/inbox.mjs`, imported here
// rather than lifted. None of it needs a browser.
//
// The rest of what this suite held was the old page's packages panel: the announcement and its
// badge, the card of a request already decided and apt's failure output on it, the card's escaping
// and its why line, and a browser request the server fetches by itself. It went with that page
// (SKEIN-1734); the Inbox's item is drawn by `src/web/next/inbox.js` and walked by `next-inbox.mjs`.
//
//   node tests/ui/substrate.mjs
import { harness } from "./lift.mjs";
import { inboxAnswers, inboxItems, inboxRecord } from "../../cockpit/src/inbox.mjs";

const { check, done } = harness();
const ask = (id, over = {}) => ({
  id, box: "web-main", kind: "apt", packages: ["libnss3"], asked: "2026-08-12T09:00:00Z",
  state: "pending", remember: true, log: "", ...over,
});

// --- a decision is about what was on screen: the Inbox ------------------------------------------
// An approved apt or npm package runs maintainer and lifecycle scripts as root for the whole
// sandbox, and the package list is the box's own words in a file the box can rewrite. So an answer
// carries what was DISPLAYED, built from the request's record as `/api/fleet/substrate` returned
// it, and a row whose record has not been read has nothing to press.
//
// What would make this fail: `inboxAnswers` building a package's answers without a record.
// Each row with the ref the server gave it (`reply::give_refs`), which is what an answer is sent by.
const row = (id, box = "web-main", ref = "k7m2p") => ({ source: "package", need: "you", name: box, id, headline: "apt: libnss3", state: "waiting", ref });
const itemOf = r => inboxItems([r])[0];
check("a request whose record was never read offers nothing to press",
  inboxAnswers(itemOf(row("r1")), null).choices.length, 0);

// --- two boxes, one id -------------------------------------------------------------------------
// A box files, in its own drop-box, the id it watched a neighbour use. Keyed by id alone, Approve
// on the neighbour's item sent the copier's packages (ISO-7).
//
// The box an answer reaches is the one its row's ref names, which the server gave that box's row
// alone (SKEIN-1563): the body names no box at all.
//
// What would make this fail: `inboxRecord` matching by the id alone; the answer sent by anything
// but the trusted row's ref.
{
  const lists = { packages: [ask("r1", { box: "copier", packages: ["evil"] }), ask("r1", { box: "trusted" })] };
  const item = itemOf(row("r1", "trusted", "t3ust"));
  const approve = inboxAnswers(item, inboxRecord(item, lists)).choices[0];
  check("Approve on one box's item sends that box's packages, not another box's with the same id",
    approve && approve.send.body.packages, ["libnss3"]);
  check("and is sent by that box's row's ref", approve && approve.send.url, "/api/queue/t3ust");
  check("and names no box of its own", approve && approve.send.body.box, undefined);
}

// --- what each answer carries ----------------------------------------------------------------
// The whole body, not just the two flags: what is sent is the decision AND what was on screen when
// it was made, so the host approves the packages a person read rather than whatever the box's file
// says by the time the request lands.
//
// What would make this fail: Approve not recording, Approve once recording, or Deny carrying a
// `remember` that a later change to the route could read as one.
{
  const item = itemOf(row("r1"));
  const sends = inboxAnswers(item, inboxRecord(item, { packages: [ask("r1")] })).choices.map(c => [c.label, c.send.body]);
  const shown = { kind: "apt", packages: ["libnss3"] };
  check("Approve records it, Approve once does not, and Deny never records", sends, [
    ["Approve", { approve: true, remember: true, ...shown }],
    ["Approve once", { approve: true, remember: false, ...shown }],
    ["Deny", { approve: false, remember: false, ...shown }],
  ]);
}

done();

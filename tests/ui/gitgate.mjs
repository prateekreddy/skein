// Granting write access hands a box a real credential for someone else's repository, so what the
// button sends has to be exactly what its owner chose.
//
// What a grant sends is the Inbox's (SKEIN-1634): `inboxAnswers` and `inboxRecord` in
// `cockpit/src/inbox.mjs`, imported here rather than lifted, for a request whose record was never
// read, two boxes filing one id, and what each grant and the denial carry — and, with
// `inboxWriteBlocked`, a request nothing can mint a token for (SKEIN-1706). None of it needs a
// browser.
//
// The rest of what this suite held was the old page's: its write-access panel (the hours field and
// the keep box, the announcement and its badge, the card and its escaping, the grants list) and its
// Settings (stored tokens, the identity rows, which repository a source names, the add dialog's
// follow-up). It went with that page (SKEIN-1734). Revoking, tokens and identities are on the
// identities page, whose suite is `next-identities.mjs`; the Inbox's card is `next-inbox.mjs`'s.
//
//   node tests/ui/gitgate.mjs
import { harness } from "./lift.mjs";
import { inboxAnswers, inboxItems, inboxRecord, inboxWriteBlocked } from "../../cockpit/src/inbox.mjs";

const { check, done } = harness();
const ask = (id, over = {}) => ({
  id, box: "web-main", repo: "acme/thing", reason: "fix the shared type",
  asked: "2026-08-13T09:00:00Z", state: "pending", decided: "", ...over,
});

// --- the Inbox: built from the record, one box's, and what each answer carries -----------------
// An id is `<time>-<pid>`, chosen by the box that filed it, and every box can read every other
// box's queue — so a box can file the id it watched a neighbour use. Matched by id alone, Grant on
// the trusted box's request sent the copier's name, and the token was minted into the copier
// (ISO-7). The Inbox matches a row to its record by box and id together, and sends the answer by
// the ref the server gave that box's row (SKEIN-1563), so the body names no box at all.
//
// What would make this fail: `inboxAnswers` building a grant without the record; `inboxRecord`
// matching by the id alone; an answer sent by anything but the row's ref; a choice sending other
// hours than it says, the pair choice without `pair`, or Deny as anything but a denial.
{
  const row = (id, box) => ({ source: "git-write", need: "you", name: box, id, headline: "acme/thing", state: "waiting", ref: "t3ust" });
  const item = inboxItems([row("r1", "trusted")])[0];
  check("a request whose record was never read offers nothing to press", inboxAnswers(item, null).choices.length, 0);
  const lists = { writes: [ask("r1", { box: "copier", repo: "acme/other" }), ask("r1", { box: "trusted" })] };
  const sends = inboxAnswers(item, inboxRecord(item, lists)).choices.map(c => [c.label, c.send.url, c.send.body]);
  const shown = { repo: "acme/thing" };
  const url = "/api/queue/t3ust";
  check("each answer sends that box's repository by its row's ref, not another box's request with the same id", sends, [
    ["Read only, for a day", url, { approve: true, hours: 24, reads_only: true, ...shown }],
    ["Read only, with no expiry", url, { approve: true, hours: 0, reads_only: true, ...shown }],
    ["Read and push, for 1 hour", url, { approve: true, hours: 1, reads_only: false, ...shown }],
    ["Read and push, for a day", url, { approve: true, hours: 24, reads_only: false, ...shown }],
    ["Read and push, with no expiry", url, { approve: true, hours: 0, reads_only: false, ...shown }],
    ["Always for this pair of repos", url, { approve: true, hours: 0, pair: true, ...shown }],
    ["Deny", url, { approve: false, hours: 24, ...shown }],
  ]);
}

// --- a request nothing can mint a token for says so, and offers no grant ---------------------------
// The sentence is the host's (`gitgate::list`, `blocked`, and `refusal` in parts); the Inbox shows
// it and offers Deny alone, because a grant can only be refused (SKEIN-1706). The browser half is in
// `next-inbox.mjs`.
//
// Fails on: a grant offered beside the sentence; Deny lost with them, or sent as anything but a
// denial; the sentence not given; grants withheld from a request that carries no reason.
{
  const why = "No write token can be made for acme/thing: no GitHub App is set up, and no stored token covers it.";
  const row = { source: "git-write", need: "you", name: "web-main", id: "a", headline: "acme/thing", state: "waiting", ref: "k7m2p" };
  const item = inboxItems([row])[0];
  const blocked = ask("a", { blocked: `${why} Tick acme/thing on a token of the identity that acts for it, or add one, under Settings → GitHub identities, then grant this.`,
    read_blocked: "No token here can read it.", refusal: { by: "credential", says: why } });
  const offered = inboxAnswers(item, blocked).choices;
  check("a request that cannot be granted yet offers only Deny", offered.map(c => c.label), ["Deny"]);
  check("which denies", offered[0].send.body.approve, false);
  check("and shows why", inboxWriteBlocked(item, blocked).says, why);
  check("an ordinary request is offered its grants", inboxAnswers(item, ask("a")).choices.length, 7);

}

done();

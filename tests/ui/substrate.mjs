// Approving a package installs it under every box in the fleet, so the decision the cockpit sends
// has to be exactly the one its owner made — and it has to say so only once.
//
// Two things are worth testing here and neither needs a browser:
//
//   1. **What the answer sends.** Approving records the package by default, so a rebuilt sandbox
//      installs it again; "Approve once" installs it now, and a rebuilt sandbox comes back without
//      it. A denial must never record anything.
//   2. **How often it announces.** A request sits pending until a person answers it, which is
//      precisely the shape that produced the endless re-announcing this cockpit was fixed for once
//      already. It must be announced once and then be quiet, however long it waits.
//
// **The first is /next's Inbox now** (SKEIN-1634): what its answers send is `inboxAnswers` and
// which record they are built from is `inboxRecord`, both in `cockpit/src/inbox.mjs`, and they are
// imported here rather than lifted. **The rest is still the current cockpit's packages panel,
// because /next has no counterpart for it**: the announcement and its badge (the Inbox announces
// nothing; the tab's count is `next-inbox.mjs`'s), the card of a request already decided and apt's
// failure output on it (the Inbox lists only what waits), the card's escaping and its why line
// (drawn by the page, `src/web/next/inbox.js`, which no node suite lifts), and a browser request
// the server fetches by itself.
//
//   node tests/ui/substrate.mjs
import { grab, harness, pure } from "./lift.mjs";
import { inboxAnswers, inboxItems, inboxRecord } from "../../cockpit/src/inbox.mjs";

const source = [
  // Lifted with `decideSubq`, which closes over it — see the note in `gitgate.mjs`.
  "subqShown", "subqAnnounced", "subqPrimed", "decideSubq", "pollSubq", "paintSubqBadge", "subqCard",
  // A card with a decision in flight is drawn from this set (SKEIN-1296), and a refusal is read by
  // one helper (SKEIN-1299).
  "inFlight", "sendingNow", "markSending", "busyAttr", "sendingNote", "refused", "failText",
].map(grab).join("\n");

const scope = new Function(`
  const sent = [], notes = [];
  let alertsOn = true;
  let checkbox = { checked: true };
  let panelOpen = false;
  let queue = [];
  ${grab("esc")}
  ${pure("ago")}
  const toast = m => notes.push("toast:" + m);
  const notice = m => notes.push("notice:" + m);
  const CSS = { escape: s => s };
  const pushNote = (body, tag) => notes.push({ body, tag });
  const badge = { n: null, title: "" };
  const document = {
    getElementById: id => {
      if (id === "subq") return { classList: { contains: () => panelOpen } };
      if (id.startsWith("sq-rem-")) return checkbox;
      // Modelled with a real child, not a stub that always answers null: clearing the badge works
      // by finding the old one and removing it, so a querySelector that never finds anything would
      // make "the badge went away" untestable — and it did, on the first run of this file.
      if (id === "subqbtn") return {
        querySelector: () => (badge.n === null ? null : { remove: () => { badge.n = null; } }),
        appendChild: el => { badge.n = el.textContent; },
        set title(v) { badge.title = v; },
        get title() { return badge.title; },
      };
      return null;
    },
    createElement: () => ({ className: "", textContent: "" }),
    querySelector: () => null,
  };
  const fetch = (url, opts) => {
    if (opts && opts.method === "POST") {
      sent.push({ id: decodeURIComponent(url.split("/").pop()), body: JSON.parse(opts.body) });
      return Promise.resolve({ ok: true });
    }
    return Promise.resolve({ ok: true, json: () => Promise.resolve(queue) });
  };
  const loadSubq = () => { notes.push("reloaded"); };
  ${source}
  return {
    decideSubq, pollSubq, subqCard,
    sent: () => sent,
    notes: () => notes,
    badge: () => badge,
    setQueue: q => { queue = q; },
    setAlerts: v => { alertsOn = v; },
    tick: () => { checkbox.checked = false; },
    untick: () => { checkbox.checked = false; },
    retick: () => { checkbox.checked = true; },
    reset: () => {
      sent.length = 0; notes.length = 0; queue = [];
      subqAnnounced.clear(); subqPrimed = false; subqShown.clear(); inFlight.clear();
      checkbox = { checked: true }; alertsOn = true;
    },
  };
`);

const { check, done } = harness();
const T = scope();
const ask = (id, over = {}) => ({
  id, box: "web-main", kind: "apt", packages: ["libnss3"], asked: "2026-08-12T09:00:00Z",
  state: "pending", remember: true, log: "", ...over,
});

// --- a decision is about what was on screen: the Inbox at /next ----------------------------------
// An approved apt or npm package runs maintainer and lifecycle scripts as root for the whole
// sandbox, and the package list is the box's own words in a file the box can rewrite. So an answer
// carries what was DISPLAYED, built from the request's record as `/api/fleet/substrate` returned
// it, and a row whose record has not been read has nothing to press.
//
// What would make this fail: `inboxAnswers` building a package's answers without a record.
const row = (id, box = "web-main") => ({ source: "package", need: "you", name: box, id, headline: "apt: libnss3", state: "waiting" });
const itemOf = r => inboxItems([r])[0];
check("a request whose record was never read offers nothing to press",
  inboxAnswers(itemOf(row("r1")), null).choices.length, 0);

// --- two boxes, one id -------------------------------------------------------------------------
// A box files, in its own drop-box, the id it watched a neighbour use. Keyed by id alone, Approve
// on the neighbour's item sent the copier's packages (ISO-7).
//
// What would make this fail: `inboxRecord` matching by the id alone.
{
  const lists = { packages: [ask("r1", { box: "copier", packages: ["evil"] }), ask("r1", { box: "trusted" })] };
  const item = itemOf(row("r1", "trusted"));
  const approve = inboxAnswers(item, inboxRecord(item, lists)).choices[0];
  check("Approve on one box's item sends that box's packages, not another box's with the same id",
    approve && approve.send.body.packages, ["libnss3"]);
  check("and that box's name", approve && approve.send.body.box, "trusted");
  check("and still addresses the request by its id", approve && approve.send.url, "/api/fleet/substrate/r1");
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
  const shown = { box: "web-main", kind: "apt", packages: ["libnss3"] };
  check("Approve records it, Approve once does not, and Deny never records", sends, [
    ["Approve", { approve: true, remember: true, ...shown }],
    ["Approve once", { approve: true, remember: false, ...shown }],
    ["Deny", { approve: false, remember: false, ...shown }],
  ]);
}

// --- announced once, however long it waits -----------------------------------------------------
T.reset();
T.setQueue([ask("a")]);
await T.pollSubq();
check("the first poll seeds rather than announcing", T.notes().filter(n => n.body).length, 0);

await T.pollSubq();
await T.pollSubq();
check("a request already seen is never re-announced", T.notes().filter(n => n.body).length, 0);

// A genuinely new ask does get through.
T.setQueue([ask("a"), ask("b", { box: "api" })]);
await T.pollSubq();
const said = T.notes().filter(n => n.body);
check("but a new request is announced once", said.length, 1);
check("naming the box that asked", said[0].tag, "api");

await T.pollSubq();
check("and then goes quiet too", T.notes().filter(n => n.body).length, 1);

// --- alerts off means silent, not merely quieter -----------------------------------------------
T.reset();
T.setQueue([ask("x")]);
await T.pollSubq();          // seed
T.setAlerts(false);
T.setQueue([ask("x"), ask("y")]);
await T.pollSubq();
check("alerts off says nothing at all", T.notes().filter(n => n.body).length, 0);

// --- the badge counts what needs a person ------------------------------------------------------
T.reset();
T.setQueue([ask("a"), ask("b"), ask("c", { state: "installed" }), ask("d", { state: "denied" })]);
await T.pollSubq();
check("the badge counts only what is still pending", T.badge().n, "2");

T.reset();
T.setQueue([ask("c", { state: "installed" })]);
await T.pollSubq();
check("nothing pending clears the badge", T.badge().n, null);

// --- the card offers a decision only while there is one to make --------------------------------
check("a pending request offers approve and deny", /Approve/.test(T.subqCard(ask("a"))), true);
check("a decided one does not", /Approve/.test(T.subqCard(ask("a", { state: "installed" }))), false);
check(
  "a failure shows what apt actually said",
  /No space left/.test(T.subqCard(ask("a", { state: "failed", log: "E: No space left on device" }))),
  true,
);

// --- the card is drawn out of the box's own words, and it escapes them --------------------------
//
// Every field on this card is written by the thing being judged. The package list is "the box's own
// words in a file the box can rewrite" (above); `log` is whatever apt printed; `box` and `id` come
// off the same request. A box that wanted the cockpit to run something of its choosing would ask to
// install a package whose *name* is the payload — and the person reading the card is the fleet
// owner, in the tab that also holds a terminal.
//
// This suite stubbed `esc` as `s => String(s)` until SKEIN-531, so every assertion above described
// a page that escaped nothing. `${grab("esc")}` puts the page's own in the world now.
//
// Fails on: `esc` returning its argument, or losing any of `& < > " '`.
{
  const hostile = ask("r<1>", {
    packages: [`libnss3</div><script>alert(1)</script>`, `curl"&'`],
    box: `<img src=x onerror=alert(1)>`,
    log: `E: <b>bad</b> & "quoted" & 'quoted'`,
  });
  const card = T.subqCard(hostile);

  // Constructs, not payload strings: the payload is present either way — escaped it reads
  // `&lt;script&gt;` — so a pattern like /script/ would pass on the broken page too.
  check("a package name cannot open a tag", /<script/i.test(card), false);
  check("nor can the box name that asked for it", /<img/i.test(card), false);
  // `/<b>/` will not do here: the card writes a real `<b>` of its own around the box name, so that
  // pattern is satisfied by the template and says nothing about the payload. The payload's own tag
  // is what has to be absent.
  check("nor can apt's own output", card.includes("<b>bad</b>"), false);
  // The box and request id land in an `id=` attribute and in `decideSubq`'s argument, keyed
  // together. A raw `<` there ends the attribute value's element; a raw `"` ends the attribute.
  check("the id in the checkbox attribute cannot end the tag it is in",
    card.includes(`id="sq-rem-&lt;img src=x onerror=alert(1)&gt;/r&lt;1&gt;"`), true);

  // And the text is still shown — an absence check alone is satisfied by rendering nothing, and a
  // card that quietly drops a hostile package name is a worse bug than the one above. Written out
  // literally rather than computed with `esc`, because an expectation built by calling the function
  // under test tracks it however broken it gets. That is SKEIN-531 in one line.
  check("the packages are on screen as the characters the box typed",
    card.includes(`libnss3&lt;/div&gt;&lt;script&gt;alert(1)&lt;/script&gt; curl&quot;&amp;&#39;`), true);
  check("and so is apt's output",
    card.includes(`E: &lt;b&gt;bad&lt;/b&gt; &amp; &quot;quoted&quot; &amp; &#39;quoted&#39;`), true);
}


// --- why the box wants it: its own words, escaped, and only when it gave some -----------------
//
// `skein_request_package` requires a `why` (SKEIN-1061) and the card shows it as the line
// "why: <text>", the way the write card shows its reason. It is the box's words like everything else
// here, so it is escaped. A request the sudo shim filed has no `why` at all, and must still be drawn
// — with no why line rather than an empty one.
//
// Fails on: the why drawn without `esc` (the first two checks); the line drawn whether or not there
// is a why (the last two).
{
  const card = T.subqCard(ask("w1", { why: "chromium needs <b>libnss3</b> to start" }));
  check("a why is shown as the line `why: <text>`, escaped",
    card.includes(`<div class="sq-log">why: chromium needs &lt;b&gt;libnss3&lt;/b&gt; to start</div>`), true);
  check("and `<b>` in it never reaches the page as markup", card.includes("<b>libnss3</b>"), false);
  const old = T.subqCard(ask("w2"));
  check("a request filed with no why is still drawn, with its buttons", /libnss3/.test(old) && /Approve/.test(old), true);
  check("with no why line", /why:/.test(old), false);
  check("and no empty box where one would be", (old.match(/class="sq-log"/g) || []).length, 0);
}

// --- a browser request: skein fetches it, so there is nothing to press and nothing to count ---
//
// A `playwright` request is answered by skein's own request pass with no decision (SKEIN-1341). Its
// card says so and carries no Approve or Deny; and it is not counted on the badge or announced,
// because it is not waiting on the person.
//
// Fails on: the card drawn from `state === "pending"` alone (an Approve button appears); the badge
// counting every pending request (it reads 1).
{
  const card = T.subqCard(ask("pw1", { kind: "playwright", packages: ["chromium@1.62.0"] }));
  check("a browser request has no Approve button", /Approve/.test(card), false);
  check("and no Deny button", /Deny/.test(card), false);
  check("and says skein fetches it itself", card.includes("skein fetches browsers itself; no approval needed"), true);
  const fetching = T.subqCard(ask("pw2", { kind: "playwright", packages: ["chromium@1.62.0"], state: "approved" }));
  check("an approved browser request says it is being fetched, not installed by apt",
    fetching.includes("fetching… a browser can take a few minutes") && !/apt/.test(fetching), true);
  T.reset();
  T.setQueue([ask("pw3", { kind: "playwright", packages: ["chromium@1.62.0"] })]);
  await T.pollSubq();
  check("a waiting browser request is not counted on the badge", T.badge().n, null);
}

done();

// Granting write access hands a box a real credential for someone else's repository, so what the
// button sends has to be exactly what its owner chose — and it has to say so only once.
//
// Five things are worth testing and none needs a browser:
//
//   1. **What the grant carries.** The default expires; "keep indefinitely" is the deliberate act.
//      The two controls must not be able to disagree — a ticked keep with `12` still in the hours
//      box has to mean one thing, not two. A denial must never carry a duration that could be read
//      as an approval by a later change to the endpoint.
//   2. **How often it announces.** A request sits pending until a person answers it, which is the
//      exact shape that produced endless re-announcing once already.
//   3. **What an unconfigured fleet says.** With nothing to issue a token, no box holds one and
//      nobody has asked for anything — an empty panel must say which of those it is showing.
//   4. **Which repository the page thinks a source names.** `repoSlug` decides which field the
//      settings screen offers; `gitgate::slug_from_url` decides which token the host mints. Two
//      implementations of one rule, so the divergence is the thing under test — a form that accepts
//      a token for a repository the host will never issue one for is the failure.
//   5. **That a repo survives its own setup.** The add dialog applies tracker settings after the
//      clone. The clone is the expensive, irreversible part: a settings call that fails must be
//      reported, never allowed to unmake the repository. The token is no longer among them — it
//      goes with the clone (SKEIN-1231), and `addtoken.mjs` drives that against a real server.
//
// **What a grant sends is /next's Inbox now** (SKEIN-1634): `inboxAnswers` and `inboxRecord` in
// `cockpit/src/inbox.mjs`, imported here rather than lifted, for a request whose record was never
// read, two boxes filing one id, and what each grant and the denial carry. **Everything else here
// is still the current cockpit's, because /next's Inbox has no counterpart for it**: the toast a
// press before a render gives; the hours field and the keep box, and what an unusable number in
// them means (the Inbox offers fixed choices); a request nothing can mint a token for, drawn with
// its Grant off (the Inbox offers every grant whatever `blocked` says, SKEIN-1706); the
// announcement and its badge; the card's escaping (drawn by the page); and items 3 to 5 above,
// which are Settings, not the Inbox. Revoking is on /next's identities page, whose suite
// (`next-identities.mjs`) checks the slash is encoded; the check here stays with the old panel.
//
//   node tests/ui/gitgate.mjs
import { grab, harness, page, pure } from "./lift.mjs";
import { inboxAnswers, inboxItems, inboxRecord } from "../../cockpit/src/inbox.mjs";

const source = [
  // `gitqShown` is lifted with the function that owns it. It is module state — what each pending
  // request looked like when it was last seen — and `decideGitq` closes over it, so lifting the
  // function alone gave `ReferenceError: gitqShown is not defined` and this suite stopped running
  // entirely (SKEIN-113). Same reason `voice.mjs` lifts `awaySince`.
  "gitqShown", "gitqAnnounced", "gitqCreds", "gitqPrimed", "decideGitq", "pollGitq", "paintGitqBadge", "gitqCard",
  "gitqGrantRow", "revokeGitq", "gitCredRow", "editGitCred", "credFor", "reposPhrase", "storeGitCred", "rotateGitCred",
  "joinGitShare",
  "addGitCred", "removeGitCred", "renderGitState", "nameable", "slugFromPath", "repoSlug",
  "nonGitHubHost", "repoTokenRow", "arApplySettings",
  "gitLast",
  // The App misconfigured flag (SKEIN-1344), on the status line and the repo card.
  "appReadsNote", "appReadsFor",
  // A token GitHub lets push further than it is stored for, on both rows (`gitgate::reach_beyond`).
  "tokenReachNote",
  // The per-repository "Your GitHub identity" rows (SKEIN-1179) and the words they are drawn in.
  "IDENTITY_WORDS", "renderIdentity",
  // A card with a decision in flight is drawn disabled (SKEIN-1296), a refusal is read by one
  // helper (SKEIN-1299), and a token row for a repo with a card points at the card (SKEIN-1269).
  "inFlight", "sendingNow", "markSending", "busyAttr", "sendingNote", "refused", "failText", "cardFor",
].map(grab).join("\n");

const scope = new Function(`
  const sent = [], notes = [];
  let alertsOn = true;
  let keep = { checked: false };
  let hours = { value: "24" };
  let panelOpen = false;
  let fields = { repo: { value: "" }, token: { value: "", placeholder: "", focus: () => {}, scrollIntoView: () => {} } };
  // review "false" mirrors what the dialog opens with — a new repo starts with its queue OFF
  // (SKEIN-270). A fixture that opened it ON would be testing a form nobody sees. No backticks in
  // here: this whole body is a template literal, and one would end it mid-fixture.
  let form = { plane: { value: "" }, conn: { value: "" }, review: { value: "false" }, token: { value: "" } };
  let state = { className: "", innerHTML: "" };
  let identityRows = { innerHTML: "" };
  let payload = { requests: [], grants: [], app_ready: true, app_problem: "" };
  let failing = null;
  // What a failing route answers (failOn): its text, and the x-skein-sso-url header it carries.
  let failBody = "boom", failSso = null;
  ${grab("esc")}
  ${pure("ago")}
  ${pure("identities")}
  const toast = m => notes.push("toast:" + m);
  const notice = (m, link) => notes.push("notice:" + m + (link ? " link:" + link.href : ""));
  const CSS = { escape: s => s };
  let repos = [];
  const pushNote = (body, tag) => notes.push({ body, tag });
  const badge = { n: null, title: "" };
  const document = {
    getElementById: id => {
      if (id === "gitq") return { classList: { contains: () => panelOpen } };
      if (id.startsWith("gq-keep-")) return keep;
      if (id.startsWith("gq-h-")) return hours;
      if (id === "set-c-repo") return fields.repo;
      if (id === "set-c-token") return fields.token;
      if (id === "set-gitstate") return state;
      if (id === "set-identity") return identityRows;
      if (id === "ar-plane") return form.plane;
      if (id === "ar-conn") return form.conn;
      if (id === "ar-review") return form.review;
      if (id === "ar-token") return form.token;
      if (id === "gitqbtn") return {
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
      sent.push({ url, id: decodeURIComponent(url.split("/").pop()), body: JSON.parse(opts.body) });
      if (failing && url.includes(failing)) {
        return Promise.resolve({
          ok: false, statusText: "boom", text: () => Promise.resolve(failBody),
          headers: { get: n => (n === "x-skein-sso-url" ? failSso : null) },
        });
      }
      return Promise.resolve({ ok: true });
    }
    if (opts && opts.method === "DELETE") {
      sent.push({ deleted: url });
      return Promise.resolve({ ok: true });
    }
    return Promise.resolve({ ok: true, json: () => Promise.resolve(payload) });
  };
  const loadGitCreds = () => { notes.push("reloaded"); return Promise.resolve(payload); };
  const loadRepos = () => Promise.resolve();
  ${source}
  return {
    decideGitq, pollGitq, gitqCard, gitqGrantRow, revokeGitq, gitCredRow, editGitCred,
    addGitCred, removeGitCred, renderGitState, renderIdentity, repoSlug, nonGitHubHost, repoTokenRow, arApplySettings, credFor,
    reposPhrase, storeGitCred, rotateGitCred, joinGitShare,
    failWith: (body, sso) => { failBody = body; failSso = sso; },
    fields: () => fields,
    form: () => form,
    state: () => state,
    setCreds: c => { gitqCreds = c; },
    setGitLast: d => { gitLast = d; },
    identityRows: () => identityRows.innerHTML,
    failOn: u => { failing = u; },
    sent: () => sent,
    notes: () => notes,
    badge: () => badge,
    setPayload: p => { payload = p; },
    setKeep: v => { keep.checked = v; },
    setHours: v => { hours.value = v; },
    reset: () => {
      sent.length = 0; notes.length = 0; failing = null; failBody = "boom"; failSso = null;
      payload = { requests: [], grants: [], app_ready: true, app_problem: "" };
      gitqAnnounced.clear(); gitqPrimed = false; gitqShown.clear(); inFlight.clear();
      keep = { checked: false }; hours = { value: "24" }; alertsOn = true;
      fields = { repo: { value: "" }, token: { value: "", placeholder: "", focus: () => {}, scrollIntoView: () => {} } };
      form = { plane: { value: "" }, conn: { value: "" }, review: { value: "false" }, token: { value: "" } };
      state = { className: "", innerHTML: "" };
      gitLast = { credentials: [], ready: false };
      gitqCreds = [];
    },
  };
`);

const { check, done } = harness();
const T = scope();
const ask = (id, over = {}) => ({
  id, box: "web-main", repo: "acme/thing", reason: "fix the shared type",
  asked: "2026-08-13T09:00:00Z", state: "pending", decided: "", ...over,
});

// --- a decision is about what was on screen -----------------------------------------------------
// The rule `gitqShown` exists for, and it had no test: a decision carries the box and repo AS SHOWN,
// never a re-read. A request is a box's own words in a file the box can rewrite, so approving a
// re-read approves whatever it says at the moment you press the button — and the minted token is
// written into whichever box the grant names. Seen in the wild, which is why the map is there.
//
// So the suite has to render before it decides, exactly as a person does. It did not, and every
// decide below was silently refused once the map existed.
T.reset();
T.decideGitq("web-main/r1", true);
check("a request never rendered cannot be decided", T.sent().length, 0);
check("and says why, rather than failing quietly", T.notes()[0], "toast:that request is no longer on screen — reopen the panel");

// --- the Inbox at /next: built from the record, one box's, and what each answer carries --------
// An id is `<time>-<pid>`, chosen by the box that filed it, and every box can read every other
// box's queue — so a box can file the id it watched a neighbour use. Matched by id alone, Grant on
// the trusted box's request sent the copier's name, and the token was minted into the copier
// (ISO-7). The Inbox matches a row to its record by box and id together.
//
// What would make this fail: `inboxAnswers` building a grant without the record; `inboxRecord`
// matching by the id alone; a choice sending other hours than it says, the pair choice without
// `pair`, or Deny as anything but a denial.
{
  const row = (id, box) => ({ source: "git-write", need: "you", name: box, id, headline: "acme/thing", state: "waiting" });
  const item = inboxItems([row("r1", "trusted")])[0];
  check("a request whose record was never read offers nothing to press", inboxAnswers(item, null).choices.length, 0);
  const lists = { writes: [ask("r1", { box: "copier", repo: "acme/other" }), ask("r1", { box: "trusted" })] };
  const sends = inboxAnswers(item, inboxRecord(item, lists)).choices.map(c => [c.label, c.send.url, c.send.body]);
  const shown = { box: "trusted", repo: "acme/thing" };
  const url = "/api/fleet/git-grants/r1";
  check("each answer sends that box and its repository, not another box's request with the same id", sends, [
    ["For 1 hour", url, { approve: true, hours: 1, ...shown }],
    ["For a day", url, { approve: true, hours: 24, ...shown }],
    ["With no expiry", url, { approve: true, hours: 0, ...shown }],
    ["Always for this pair of repos", url, { approve: true, hours: 0, pair: true, ...shown }],
    ["Deny", url, { approve: false, hours: 24, ...shown }],
  ]);
}

// --- what the hours field and the keep box carry, on the current cockpit's card ----------------
// Pressed through a rendered button's own `onclick`, read out of the card, rather than by calling
// `decideGitq` with a key this suite spelled.
const press = (html, label) => {
  const m = html.match(new RegExp(`onclick="decideGitq\\(([^"]*)\\)">${label}<`));
  if (!m) return "no button";
  const args = m[1].replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&amp;/g, "&");
  return new Function("T", `return T.decideGitq(${args})`)(T);
};
T.reset();
T.gitqCard(ask("r1"));
T.setHours("2");
T.decideGitq("web-main/r1", true);
check("a shorter window is carried through", T.sent()[0].body.hours, 2);

// Ticked keep wins over whatever the number says, so the two controls cannot mean two things.
T.reset();
T.gitqCard(ask("r1"));
T.setHours("12");
T.setKeep(true);
T.decideGitq("web-main/r1", true);
check("keeping indefinitely sends 0, not the leftover number", T.sent()[0].body.hours, 0);

// A number nobody can honour must not become a grant that never expires — 0 means forever here.
T.reset();
T.gitqCard(ask("r1"));
T.setHours("nonsense");
T.decideGitq("web-main/r1", true);
check("an unusable duration falls back to the default", T.sent()[0].body.hours, 24);
T.reset();
T.gitqCard(ask("r1"));
T.setHours("0");
T.decideGitq("web-main/r1", true);
check("and zero typed into the box is not silently forever", T.sent()[0].body.hours, 24);

T.reset();
T.gitqCard(ask("r1"));
T.setKeep(true);
T.decideGitq("web-main/r1", false);
check("denying is a denial", T.sent()[0].body.approve, false);

// --- revoking ----------------------------------------------------------------------------------
T.reset();
T.revokeGitq("web-main", "acme/thing");
check(
  "a revoke encodes the repo's slash so it stays one path segment",
  T.sent()[0].deleted.endsWith("/web-main/acme%2Fthing"),
  true,
);

// --- announced once, however long it waits -----------------------------------------------------
T.reset();
T.setPayload({ requests: [ask("a")], grants: [], app_ready: true });
await T.pollGitq();
check("the first poll seeds rather than announcing", T.notes().filter(n => n.body).length, 0);
check("but the badge is painted straight away", T.badge().n, "1");

await T.pollGitq();
await T.pollGitq();
check("a request already seen is never re-announced", T.notes().filter(n => n.body).length, 0);

T.setPayload({ requests: [ask("a"), ask("b", { box: "api" })], grants: [], app_ready: true });
await T.pollGitq();
const said = T.notes().filter(n => n.body);
check("a new request is announced once", said.length, 1);
check("naming the box that asked", said[0].tag, "api");
check("and saying which repo it wants", said[0].body.includes("acme/thing"), true);

await T.pollGitq();
check("and then goes quiet", T.notes().filter(n => n.body).length, 1);

// --- the badge clears when the last request is answered -----------------------------------------
T.setPayload({ requests: [ask("a", { state: "granted" }), ask("b", { state: "denied" })], grants: [] });
await T.pollGitq();
check("an answered queue leaves no badge", T.badge().n, null);

// --- what the card actually shows ---------------------------------------------------------------
const card = T.gitqCard(ask("a"));
check("the card names the repository", card.includes("acme/thing"), true);
check("and the box that asked", card.includes("web-main"), true);
check("and the reason, which is the whole basis for deciding", card.includes("fix the shared type"), true);

// A decided request offers no buttons — approving twice is not a thing that should be possible.
const decided = T.gitqCard(ask("a", { state: "granted" }));
check("a granted request has no Grant button left", decided.includes("Grant write"), false);

// --- a request nothing can mint a token for says so, by a Grant that is off ----------------------
// The sentence is the host's (`gitgate::list`, `blocked`); the card prints it and turns Grant off,
// because pressing can only be refused. Deny is still a control.
//
// Fails on: the sentence not drawn; Grant drawn enabled beside it; Deny lost or disabled with it;
// Grant disabled on a request that carries no reason.
{
  const why = "No write token can be made for acme/thing: no GitHub App is set up, and no stored token covers it. Store a token for acme/thing under Settings → GitHub & keys → Write tokens, then grant this.";
  const esc = t => t.replace(/&/g, "&amp;"); // the only character of these the card escapes
  T.reset();
  const off = T.gitqCard(ask("a", { blocked: why }));
  check("a request that cannot be granted yet shows why", off.includes(esc(why)), true);
  check("and its Grant is disabled", /\)" disabled[^>]*>Grant write</.test(off), true);
  check("while Deny can still be pressed", press(off, "Deny"), undefined);
  check("and denies", T.sent()[0] && T.sent()[0].body.approve, false);
  check("an ordinary request's Grant is not disabled", /disabled[^>]*>Grant write</.test(T.gitqCard(ask("b"))), false);

  const waiting = { status: "no_token", label: "no token", says: "", can_revoke: true };
  const g = { box: "web-main", repo: "acme/thing", granted: "", expires: "", access: waiting };
  const late = "Granted, but no token can be made for acme/thing: no GitHub App is set up, and no stored token covers it. Store a token for acme/thing under Settings → GitHub & keys → Write tokens.";
  check("a live grant with no token says so", T.gitqGrantRow({ ...g, access: { ...waiting, says: late } }).includes(esc(late)), true);
  // Fails if the row draws the green "approved" style from anything but a derived `granted`.
  check("a grant with no token is not drawn as working", T.gitqGrantRow({ ...g, access: { ...waiting, says: late } }).includes('sq-state approved'), false);
  check("a placed, live one is", T.gitqGrantRow({ ...g, access: { status: "granted", label: "granted", says: "", can_revoke: true } }).includes('sq-state approved'), true);
  // Fails if the request card goes back to printing `state`, which says granted for ever.
  const ended = T.gitqCard(ask("c", { state: "granted", access: { status: "expired", label: "expired", says: "This access has expired.", can_revoke: false } }));
  check("a granted request whose access ended does not say granted", />granted</.test(ended), false);
  check("and says what it is now", ended.includes("This access has expired."), true);
}

// --- and it escapes them, because the box wrote them ---------------------------------------------
//
// `reason` is "the whole basis for deciding" and it is free text composed by the box asking for a
// credential to somebody else's repository. So the card is a surface where the thing under judgement
// writes what the judge reads — and the judge reads it in the cockpit tab, which holds a terminal.
//
// This suite stubbed `esc` as `s => String(s)` until SKEIN-531, so the four checks above described a
// card that escaped nothing; `${grab("esc")}` gives the world the page's own.
//
// Fails on: `esc` returning its argument, or losing any of `& < > " '`.
{
  const hostile = T.gitqCard(ask("q<1>", {
    repo: `acme/<script>alert(1)</script>`,
    box: `<img src=x onerror=alert(1)>`,
    reason: `needs it for "the fix" & <b>urgency</b> — o'clock`,
  }));
  // Constructs, not the payload text: escaped, the payload is still in the card as `&lt;script&gt;`,
  // so a pattern matching the word would pass on the broken page too.
  check("a repository name cannot open a tag", /<script/i.test(hostile), false);
  check("nor can the box that asked", /<img/i.test(hostile), false);
  // Not `/<b>/`: the card writes a real `<b>` of its own around the box name, so that pattern is
  // answered by the template rather than by the payload.
  check("nor can the reason it gave", hostile.includes("<b>urgency</b>"), false);
  // The box and id reach an `id=` attribute (`gq-h-…`, `gq-keep-…`) and `decideGitq`'s argument,
  // keyed together.
  check("the id in the hours field cannot end the tag it is in",
    hostile.includes(`id="gq-h-&lt;img src=x onerror=alert(1)&gt;/q&lt;1&gt;"`), true);

  // And all of it is still readable — an absence check is satisfied by drawing nothing, and a card
  // that silently drops the reason is a worse failure than the one above, because the reason is
  // what the decision is made on. Spelled out rather than computed with `esc`: an expectation built
  // by calling the function under test moves with it and never fails. That is SKEIN-531.
  check("the reason is shown as the characters the box typed",
    hostile.includes(`needs it for &quot;the fix&quot; &amp; &lt;b&gt;urgency&lt;/b&gt; — o&#39;clock`), true);
  check("and the repository it names",
    hostile.includes(`acme/&lt;script&gt;alert(1)&lt;/script&gt;`), true);
}

// --- grants list --------------------------------------------------------------------------------
const live = T.gitqGrantRow({ box: "web-main", repo: "o/r", expires: "2026-08-14T00:00:00Z", access: { status: "granted", label: "granted", says: "", can_revoke: true } });
check("a live grant can be revoked from the list", live.includes("Revoke"), true);
// The expiry is the server's UTC moment shown in the reader's own zone (SKEIN-1264). **What would
// make this fail:** the old `replace("T", " ").replace("Z", "")`, which prints "2026-08-14 00:00"
// in every zone. Kolkata is +5:30, so only a real conversion produces this.
{
  const was = process.env.TZ;
  process.env.TZ = "Asia/Kolkata";
  check("a grant's expiry is shown in local time, not UTC with the Z cut off",
    T.gitqGrantRow({ box: "web-main", repo: "o/r", expires: "2026-08-14T00:00:00Z", access: { status: "granted", label: "granted", says: "", can_revoke: true } }).includes("2026-08-14 05:30"), true);
  if (was === undefined) delete process.env.TZ; else process.env.TZ = was;
}
const dead = T.gitqGrantRow({ box: "web-main", repo: "o/r", expires: "2026-08-12T00:00:00Z", access: { status: "expired", label: "expired", says: "", can_revoke: false } });
check("an expired one is shown", dead.includes("expired"), true);
check("but cannot be revoked twice", dead.includes("Revoke"), false);
const forever = T.gitqGrantRow({ box: "web-main", repo: "o/r", expires: "", access: { status: "granted", label: "granted", says: "", can_revoke: true } });
check("a permanent grant says so rather than showing a blank date", forever.includes("no expiry"), true);

// --- stored repository tokens -------------------------------------------------------------------
// A repo's own token goes to the route that stores one for that repository alone, and the HOST picks
// the id (`gitgate::store_repo_token`, SKEIN-1231): the id the page used to derive could be the one a
// shared token already has, and writing over it would take that token from every repo on it.
T.reset();
T.fields().repo.value = "acme/thing";
T.fields().token.value = "skein-test-11ABC";
await T.addGitCred();
check("storing a token names exactly one repository", T.sent()[0].body.repo, "acme/thing");
check("through the route that stores a repo's own token", T.sent()[0].url, "/api/fleet/repo-token");
check("and carries the token", T.sent()[0].body.token, "skein-test-11ABC");
check("and no id — the host picks it, so a shared token's cannot be written over",
  Object.keys(T.sent()[0].body).sort(), ["repo", "token"]);
check("the token field is cleared after storing", T.fields().token.value, "");

// Half a form is not a credential — storing a repo with no token would report the fleet as ready
// to scope while every box comes up unable to push.
T.reset();
T.fields().repo.value = "a/b";
T.fields().token.value = "";
await T.addGitCred();
check("a repo with no token is refused before it is sent", T.sent().length, 0);
T.reset();
T.fields().repo.value = "";
T.fields().token.value = "github_pat_x";
await T.addGitCred();
check("and a token with no repo likewise", T.sent().length, 0);

// --- rotating one ------------------------------------------------------------------------------
T.reset();
T.setCreds([{ id: "acme-thing", repo: "acme/thing", label: "", has_token: true }]);
T.editGitCred("acme-thing");
check("replacing prefills the repo so a typo cannot store a second credential",
  T.fields().repo.value, "acme/thing");
check("and never prefills the old token", T.fields().token.value, "");
check("saying plainly that the old one goes",
  T.fields().token.placeholder.includes("replaced"), true);

T.fields().token.value = "skein-test-NEW";
await T.addGitCred();
check("the rotation names the same repository, so the host replaces its entry", T.sent()[0].body.repo, "acme/thing");
check("with the new token", T.sent()[0].body.token, "skein-test-NEW");

// --- a shared token: named by its repos, rotated for all, left one repo at a time (SKEIN-1231) ------
check("reposPhrase names one repo", T.reposPhrase(["a/one"]), "a/one");
check("two with an and", T.reposPhrase(["a/one", "a/two"]), "a/one and a/two");
check("three with commas and an and", T.reposPhrase(["a/one", "a/two", "a/three"]), "a/one, a/two and a/three");

// Rotation is the token alone, against the entry's id — never a repo list, which the host would
// read as "cover exactly these" and the share would be lost.
T.reset();
await T.rotateGitCred("a-one", "skein-test-ROTATED");
check("replacing a shared token sends its id and the token, and nothing else",
  [T.sent()[0].url, JSON.stringify(T.sent()[0].body)],
  ["/api/fleet/git-credentials", JSON.stringify({ id: "a-one", token: "skein-test-ROTATED" })]);

const sharedCred = { id: "a-one", repo: "a/one", repos: ["a/one", "a/two", "a/three"], shared: true, label: "", has_token: true, problem: "" };
T.reset();
T.setCreds([sharedCred]);
check("a repo sharing a token finds it by any repo on it", (T.credFor("A/Two") || {}).id, "a-one");
const sharing = T.repoTokenRow({ id: "two", source: "git@github.com:a/two.git", slug: "a/two" });
check("its card names the repos it shares the token with, by name",
  sharing.includes("the token <b>a/two</b> shares with <b>a/one and a/three</b>"), true);
check("and says what that lets their boxes do",
  sharing.includes("Boxes of all 3 repos can push to all of them with it"), true);
check("replacing it there replaces it for all of them", sharing.includes(`data-rotatetoken="a-one"`) && sharing.includes("Replace for all 3"), true);
check("and stopping sharing is one step: a token for this repo alone",
  sharing.includes(`data-storetoken="a/two"`) && sharing.includes("Use for a/two alone"), true);
check("with no Forget, which would take the token from all three", sharing.includes("Forget"), false);

const sharedRow = T.gitCredRow(sharedCred);
check("the settings pane lists every repo on a shared token", sharedRow.includes("a/one, a/two, a/three"), true);
check("marks it shared", sharedRow.includes(">shared<"), true);
check("and offers no per-repo replace, which would break the share", sharedRow.includes("Replace token"), false);

// --- what a credential row shows ----------------------------------------------------------------
const ready = T.gitCredRow({ id: "a-b", repo: "a/b", label: "", has_token: true, problem: "" });
check("a usable token reads as ready", ready.includes("ready"), true);
check("and offers to be replaced", ready.includes("Replace token"), true);

const incomplete = T.gitCredRow({ id: "a-b", repo: "a/b", label: "", has_token: false, problem: "" });
check("one with no token says so", incomplete.includes("incomplete"), true);
check("and offers to add one", incomplete.includes("Add token"), true);

// A hand-edited multi-repo entry is listed and refused — the host will not use it, and a row that
// silently vanished would leave someone staring at a repo whose token "is configured".
const wide = T.gitCredRow({
  id: "wide", repo: "", repos: ["a/one", "a/two"], label: "", has_token: true,
  problem: "names 2 repositories; a stored token must cover exactly one",
});
check("a refused credential is shown, not hidden", wide.includes("refused"), true);
check("and says why", wide.includes("exactly one"), true);

// --- what the pane says is actually on ------------------------------------------------------------
// Every box is scoped (SKEIN-1643), so a fleet with nothing to issue a token has boxes that hold
// nothing — and the line must not claim they hold the account's token, which no box does any more,
// even on a payload that still says one was chosen.
T.reset();
T.renderGitState({ ready: false, app_ready: false, app_problem: "no App configured", credentials: [], account_token: true });
check("a fleet with nothing chosen says so", T.state().innerHTML.includes("No credential chosen"), true);
check("and that boxes cannot push", T.state().innerHTML.includes("cannot push"), true);
check("without claiming they hold the account token", T.state().innerHTML.includes("account&#39;s") || T.state().innerHTML.includes("account's"), false);
check("drawn as a problem, not as success", T.state().className.includes("warn"), true);

T.renderGitState({ ready: true, app_ready: true, app_id: "12345", credentials: [] });
check("with an issuer, it reads as scoped", T.state().innerHTML.includes("Scoped"), true);
check("naming what does the issuing", T.state().innerHTML.includes("12345"), true);
check("and drawn as good", T.state().className.includes("on"), true);
check("with no shared token, a box writes only its own repo", T.state().innerHTML.includes("shared"), false);
T.renderGitState({ ready: true, app_ready: false, credentials: [
  { id: "a-one", repo: "a/one", repos: ["a/one", "a/two"], shared: true, has_token: true, problem: "" },
] });
check("a shared token is the exception the scoped line has to say (SKEIN-1231)",
  T.state().innerHTML.includes("A box writes only its own repo — or every repo its token is shared with — and asks for any other"), true);

// An App that mints without Checks: read or Actions: read is flagged, naming the permission and
// where to grant it (SKEIN-1344). Fails if `appReadsNote` is dropped from the scoped line, or the
// line still draws as good.
T.renderGitState({ ready: true, app_ready: true, app_id: "12345", credentials: [],
  app_cannot_read: [{ slug: "acme/other", needs: ["Actions: read"] }] });
check("an App missing a read is flagged on the status line",
  T.state().innerHTML.includes("The GitHub App is missing a permission.")
  && T.state().innerHTML.includes("grant it Actions: read under the App's Permissions &amp; events"), true);
check("and the line is drawn as a problem", T.state().className.includes("warn"), true);

// A credential that is stored but unusable must not be counted as an issuer in the summary.
T.renderGitState({ ready: true, app_ready: false, credentials: [
  { id: "a", repo: "a/b", has_token: true, problem: "" },
  { id: "c", repo: "", has_token: true, problem: "names 2 repositories" },
] });
check("only usable tokens are counted", T.state().innerHTML.includes("1 write token"), true);

// --- your GitHub identity, per repository (SKEIN-1179) ---------------------------------------------
// The server says which source each repository reads and acts with (`gitgate::credential_for_repo`);
// the page must name each one, and a repository nothing can act on must say so with the fix.
// **What would make these fail**: drawing `reads` in both columns (the read-only row then claims it
// posts with the read token), or dropping the warning on a row that cannot act.
T.renderIdentity({ viewer: "repo", repos: [
  { repo: "one", slug: "acme/one", reads: "repo", writes: "repo" },
  { repo: "two", slug: "acme/two", reads: "read", writes: "none" },
  { repo: "three", slug: "acme/three", reads: "env", writes: "env" },
] });
{
  const rows = T.identityRows();
  const rowOf = slug => (rows.split(`data-identity="${slug}"`)[1] || "").split("</div>")[0];
  check("a repository with its own token reads and acts with it",
    rowOf("acme/one").includes("reads with this repo&#39;s write token · posts and merges with this repo&#39;s write token"), true);
  check("one with only the read token reads with it and acts with nothing",
    /reads with your read token · posts and merges with nothing/.test(rowOf("acme/two")), true);
  check("and says it cannot post, merge or label, and what to add",
    /cannot post, merge or label here — store a write token on its card/.test(rowOf("acme/two")), true);
  check("one covered by the environment names $GH_TOKEN",
    /reads with \$GH_TOKEN · posts and merges with \$GH_TOKEN/.test(rowOf("acme/three")), true);
  check("a repository that can act carries no warning", /cannot post/.test(rowOf("acme/one")), false);
}
T.renderIdentity({ viewer: "none", repos: [] });
check("no repositories says so rather than drawing nothing", /No GitHub repositories yet/.test(T.identityRows()), true);

// --- which repository a source names --------------------------------------------------------------
// Every row here is a case `gitgate::slug_from_url` handles; the two must not disagree.
for (const [source, want] of [
  ["git@github.com:acme/thing.git", "acme/thing"],
  ["https://github.com/acme/thing.git", "acme/thing"],
  ["https://github.com/acme/thing", "acme/thing"],
  ["ssh://git@github.com/acme/thing", "acme/thing"],
  ["acme/thing", "acme/thing"],
  // A local path is the case that matters most: skein adopts repos in place, and without the
  // guard `/Users/me/code/thing` parses to `Users/me` — a repo that does not exist, offered a
  // token field that could never work.
  ["/Users/me/code/thing", ""],
  ["~/code/thing", ""],
  ["./thing", ""],
  // Deep paths are not repositories, and taking the first two segments is how they became ones.
  ["https://github.com/acme/thing/tree/main", ""],
  // Another forge has no App installation and no token to mint.
  ["git@gitlab.com:acme/thing.git", ""],
  ["https://git.example.com/a/b", ""],
  ["", ""],
]) check(`repoSlug(${JSON.stringify(source)})`, T.repoSlug(source), want);

// --- a repo's own token row -----------------------------------------------------------------------
T.reset();
T.setCreds([{ id: "acme-thing", repo: "acme/thing", has_token: true, problem: "" }]);
const owned = T.repoTokenRow({ id: "thing", source: "git@github.com:acme/thing.git", slug: "acme/thing" });
check("a repo with a stored token says so on its own card", owned.includes("token stored"), true);
check("and offers to forget it", owned.includes("Forget"), true);
// The card says the token also runs this repository's queue, reviews and merges (SKEIN-1179) — it
// used to say only that boxes push with it, while it was silently the host's identity too.
check("and says the token also runs this repo's queue, reviews and merges",
  owned.includes("your queue, reviews and merges here run on it"), true);

const fromApp = T.repoTokenRow({ id: "other", source: "git@github.com:acme/other.git", slug: "acme/other" });
check("one without falls back to the App rather than reading as broken", fromApp.includes("from the App"), true);
check("and is not flagged while the App reads CI", fromApp.includes("App misconfigured"), false);
// SKEIN-1344: the card of a repo the App pushes to but cannot read CI on says which to grant.
T.setGitLast({ app_ready: true, app_cannot_read: [{ slug: "acme/other", needs: ["Checks: read", "Actions: read"] }] });
const flagged = T.repoTokenRow({ id: "other", source: "git@github.com:acme/other.git", slug: "acme/other" });
check("an App that cannot read CI here is flagged on the card",
  flagged.includes("App misconfigured") && flagged.includes("grant it Checks: read and Actions: read"), true);
check("and a repo with its own token is not",
  T.repoTokenRow({ id: "thing", source: "git@github.com:acme/thing.git", slug: "acme/thing" }).includes("App misconfigured"), false);
T.setGitLast({ credentials: [], ready: false });

// A token GitHub lets push further than it is stored for: both rows say what that lets the boxes
// do and the two ways out, and the token is still "stored" — warned about, never refused. Fails if
// `tokenReachNote` is dropped from either row, or the flag replaces the row's other state.
T.setCreds([{ id: "acme-thing", repo: "acme/thing", repos: ["acme/thing"], has_token: true, problem: "",
  reaches_more: ["acme/other", "acme/third"] }]);
const reaching = T.repoTokenRow({ id: "thing", source: "git@github.com:acme/thing.git", slug: "acme/thing" });
check("a card whose token reaches more says which repos its boxes can push to with it",
  reaching.includes("reaches more repos")
  && reaching.includes("The boxes of acme/thing can also push to acme/other and acme/third with this token. To stop that, narrow the token on GitHub to acme/thing only. If you want those repos to have it, share it with them on purpose from their cards."),
  true);
check("and the token is still the one stored", reaching.includes("token stored"), true);
const reachingRow = T.gitCredRow({ id: "acme-thing", repo: "acme/thing", repos: ["acme/thing"], label: "", has_token: true, problem: "",
  reaches_more: ["acme/other"] });
check("the settings pane says it too, still ready",
  reachingRow.includes("The boxes of acme/thing can also push to acme/other with this token") && reachingRow.includes("ready")
  && reachingRow.includes("share it with it on purpose from its card"), true);
T.setCreds([{ id: "acme-thing", repo: "acme/thing", repos: ["acme/thing"], has_token: true, problem: "", reaches_all: true }]);
check("a classic token says it reaches every repo the account can push to",
  T.repoTokenRow({ id: "thing", source: "git@github.com:acme/thing.git", slug: "acme/thing" })
    .includes("This is a classic token, so the boxes of acme/thing can push to every repository your GitHub account can push to. To stop that, replace it with a fine-grained token for acme/thing only"),
  true);
T.setCreds([{ id: "acme-thing", repo: "acme/thing", repos: ["acme/thing"], has_token: true, problem: "" }]);
check("and a token that reaches nothing more says nothing about it",
  T.repoTokenRow({ id: "thing", source: "git@github.com:acme/thing.git", slug: "acme/thing" }).includes("reaches more"), false);

// The regression this row was getting wrong: a repo adopted from a local path whose clone has a
// GitHub `origin`. The host resolves that and sends the slug; parsing `source` here called it "not
// GitHub" and offered no token field, on a repo whose boxes need one to push at all.
const adopted = T.repoTokenRow({ id: "skein", source: "/Users/me/code/skein", slug: "acme/skein" });
check("an adopted repo with a GitHub origin gets a token field", adopted.includes(`data-repotoken="acme/skein"`), true);
check("named for the repository the host will mint against", adopted.includes("<b>acme/skein</b>"), true);

// Two different repos reach the no-slug branch, and each gets its own sentence in the owner's
// approved words (SKEIN-812). Asserted whole: a sentence approved verbatim is the thing under test,
// and a `.includes` of one phrase would pass a row that lost the other half.
const rowSaid = row => (/<span class="desc" data-notoken>(.*?)<\/span>/.exec(row) || [])[1];
// A legacy entry registered from a path, whose mirror has no GitHub origin: it has a next step.
const local = T.repoTokenRow({ id: "scratch", source: "/Users/me/code/scratch", slug: "" });
check("a path-registered repo is told to add it again by its GitHub URL", rowSaid(local),
  "this repo was registered from a path, and skein can no longer read a remote from one. Add it again by its GitHub URL and this becomes a token field.");
check("and gets no token field at all", local.includes("data-repotoken"), false);
check("a ~ path is a path too", rowSaid(T.repoTokenRow({ id: "s", source: "~/code/s", slug: "" })), rowSaid(local));
// A repo on another host has none, and the row says the limit is skein's, naming the host.
const gitlab = T.repoTokenRow({ id: "thing", source: "git@gitlab.com:acme/thing.git", slug: "" });
check("a repo on another host is told the limit is skein's", rowSaid(gitlab),
  "gitlab.com is not GitHub, and skein only holds GitHub push credentials, so this repo's boxes can commit but skein gives them nothing to push with. Nothing about your repo needs changing; this is a limit of skein.");
check("and gets no token field either", gitlab.includes("data-repotoken"), false);
check("a self-hosted remote names its own host, without the port",
  rowSaid(T.repoTokenRow({ id: "b", source: "https://git.example.com:8443/a/b.git", slug: "" })).split(" ")[0],
  "git.example.com");
// The host the add dialog warns about is the same parse.
for (const [source, want] of [
  ["git@gitlab.com:acme/thing.git", "gitlab.com"],
  ["https://bitbucket.org/acme/thing", "bitbucket.org"],
  ["ssh://git.example.com:22/a/b.git", "git.example.com"],
  ["https://github.com/acme/thing", ""],
  ["git@github.com:acme/thing.git", ""],
  ["acme/thing", ""],
  ["/Users/me/code/thing", ""],
  ["", ""],
]) check(`nonGitHubHost(${JSON.stringify(source)})`, T.nonGitHubHost(source), want);

// --- the add dialog's follow-up work ---------------------------------------------------------------
// Everything here keys on the repo's id, which the *server* picks — so it runs after the clone. The
// token is NOT among it any more: it goes with the clone, which it is what lets a private repo be
// cloned at all (SKEIN-1231). Storing it here, after an add that had already failed without it, is
// the bug the owner hit, so a token in the field must never be sent from this function.
T.reset();
T.form().plane.value = "https://plane.example/projects/abc/issues";
T.form().conn.value = "backlog-1";
T.form().review.value = "false";
T.form().token.value = "skein-test-11ABC";
let problems = await T.arApplySettings({ id: "thing", source: "git@github.com:acme/thing.git", slug: "acme/thing" });
check("the whole form applied cleanly", problems, []);
const settings = T.sent().find(s => s.url.includes("/settings"));
check("the tracker fields are sent together, in one call", settings.body.plane_project, "https://plane.example/projects/abc/issues");
check("with the connection", settings.body.sync_connection, "backlog-1");
check("and a deliberate off for the review queue", settings.body.review_queue, false);
check("and the token is not stored after the clone — it went with it",
  T.sent().some(s => s.url.includes("git-credentials") || s.url.includes("repo-token")), false);
check("nor anywhere in what was sent", JSON.stringify(T.sent()).includes("skein-test-11ABC"), false);

// Turning it ON is sent too. It used to send only a deliberate off and ride on the server's
// default — and that default has since MOVED (`repos::add` registers a new repo with the queue off,
// while serde's default for an absent field stays true so an upgrade cannot switch off a queue
// somebody has been using). A body that omits the field cannot say which of those two it meant, so
// the form states its value either way (SKEIN-270).
T.reset();
T.form().review.value = "true";
await T.arApplySettings({ id: "thing", source: "git@github.com:acme/thing.git", slug: "acme/thing" });
const on = T.sent().find(x => x.url.includes("/settings"));
check("turning the queue on is sent as a real value, not left to a default", !!on, true);
check("and the value is the one that was chosen", on && on.body.review_queue, true);

// The dialog itself. The default is a choice about SPENDING — every watched repo costs a GitHub
// request per refresh, and eight of them exhausted the owner's rate limit and emptied the one queue
// they were actually reading — so the control opens off and says what turning it on costs.
const control = page.slice(page.indexOf('<select id="ar-review"'));
const chooser = control.slice(0, control.indexOf("</select>"));
check("the new-repo control offers off first", chooser.indexOf('value="false"') < chooser.indexOf('value="true"'), true);
check("and opens on it", /<option value="false" selected>/.test(chooser), true);
check("re-opening the dialog does not quietly turn it back on",
  page.includes('document.getElementById("ar-review").value = "false";'), true);
// In the option's own words, not a sentence under the control: the dialog is already as tall as
// the viewport, and a line added below it pushed the Add button off screen — onboarding.mjs caught
// exactly that, as a click that could never land.
check("and the ON choice says what it spends", /a GitHub request per refresh, per repo/.test(chooser), true);

// The clone is the expensive, irreversible part and it already succeeded. A tracker field that
// failed to save is a ten-second fix on the card; throwing the repo away over one is not.
T.reset();
T.failOn("/settings");
T.form().plane.value = "p";
problems = await T.arApplySettings({ id: "thing", source: "git@github.com:acme/thing.git", slug: "acme/thing" });
check("a failed settings call is reported", problems.length, 1);
check("naming what did not happen", problems[0].includes("settings not saved"), true);

// --- a refusal for single sign-on carries GitHub's link (SKEIN-1700) ------------------------------
// The routes this page stores and shares a token through answer a token GitHub turned down for an
// organisation's single sign-on with GitHub's address in `x-skein-sso-url`, as the identities page's
// route does. `refused` reads it into `e.link`, as /next's `idsSend` does, and the notice draws it.
// Fails if `refused` ignores the header (no link), if a caller drops `e.link` on its way to
// `notice`, or if an address off github.com is linked.
const SAML_REFUSAL = "This token was not saved: GitHub rejected it for acme/api (403: Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization.). Paste a fine-grained token with Contents read and write on acme/api.";
const SSO = "https://github.com/orgs/acme/sso?authorization_request=skein-test-request";
T.reset();
T.failOn("repo-token");
T.failWith(SAML_REFUSAL, SSO);
T.fields().repo.value = "acme/api";
T.fields().token.value = "skein-test-sso";
await T.addGitCred();
const ssoSaid = T.notes().find(n => typeof n === "string" && n.startsWith("notice:")) || "";
check("a refusal for single sign-on is shown with GitHub's link", ssoSaid.endsWith(` link:${SSO}`), true);
check("and says to authorise the token for the organisation", ssoSaid.startsWith("notice:Authorise this token for acme: GitHub gave the link below"), true);
check("with GitHub's words kept", ssoSaid.includes("SAML enforcement"), true);

T.reset();
T.failOn("repo-share");
T.failWith("the token a/one uses cannot push to acme/api: GitHub rejected it for acme/api (403: Resource protected by organization SAML enforcement.). Nothing was saved.", SSO);
const joined = await T.joinGitShare("acme/api", "work").then(() => null, e => e);
check("joining a token GitHub refused for single sign-on carries the link", joined && joined.link && joined.link.href, SSO);
check("naming the organisation", joined && joined.link && joined.link.text, "Authorise it for acme on GitHub");

T.reset();
T.failOn("repo-share");
T.failWith(SAML_REFUSAL, "https://github.com.example.net/orgs/acme/sso");
const off = await T.joinGitShare("acme/api", "work").then(() => null, e => e);
check("an address off github.com is not linked", off && off.link, null);

T.reset();
T.failOn("repo-token");
T.fields().repo.value = "acme/api";
T.fields().token.value = "skein-test-sso";
await T.addGitCred();
check("any other refusal reads as it did", T.notes().includes("notice:boom"), true);

done();

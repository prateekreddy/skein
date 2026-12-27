import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  IDN_PAGE, idnAddBody, idnAddOffer, idnApp, idnAppInstall, idnAppSetupBody, idnCredential, idnIdentityBody, idnSlugs, idnGrants, idnGrantsUnread, idnNewId, idnPairs, idnPairsUnread, idnOrgToAuthorise, idnProbe,
  idnReadToken, idnRefusal, idnRemoval, idnRemoveArmed, idnRemoveName, idnRows, idnTickBody, idnTicks,
  idnTable, idnTableFilter, idnAttention, idnHealthRow, idnRepoGone, idnUnread, idnTickEffect, idnPickToken, idnRenameBody, idnTokenName, idnShortDate, idnHere, idnSwitchOffer,
  IDN_ASKS_AGAIN, IDN_WARN_DAYS, idnExpiryAt, idnMore, idnWithMore, idnExpiryOf, idnSsoLink, idnSsoUrl, idnOrgPending, idnTypedClassic,
} from "../src/identities.mjs";

// The shapes are `GET /api/fleet/git-grants`'s. No token is in it, and none is in this file.
const GRANTS = {
  identities: [
    { id: "personal", name: "personal", login: "me", commit_name: "Me", commit_email: "me@example.org",
      credentials: [{ id: "app", kind: "app", repos: [] }] },
    { id: "work", name: "work", login: "wk", commit_name: "W K", commit_email: "wk@example.com",
      credentials: [
        { id: "work-pat", kind: "fine_grained", repos: ["acme/synapse", "acme/slate"] },
        { id: "infra-pat", kind: "fine_grained", repos: ["acme/slate", "acme/infra"] },
        { id: "read", kind: "fine_grained", repos: [], reads_only: true },
      ] },
    { id: "lab", name: "", login: "", commit_name: "", commit_email: "", credentials: [] },
  ],
  credentials: [
    { id: "work-pat", label: "work-pat", has_token: true, reaches_more: ["acme/billing"] },
    { id: "infra-pat", label: "", has_token: true, turned_down: "GitHub rejected it for acme/infra (403: Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization.)" },
  ],
  grants: [{ box: "synapse-amber", repo: "acme/docs", expires: "2026-12-10T13:00:00Z" }, { box: "slate-one", repo: "acme/docs" }],
};
const REPOS = [
  { id: "synapse", slug: "acme/synapse", identity: "work" },
  { id: "slate", slug: "acme/slate", identity: "work" },
  { id: "infra", slug: "Acme/Infra", identity: "work" },
  { id: "skein", slug: "me/skein", identity: "personal" },
  { id: "notes", slug: "", identity: null },
  { id: "orders", slug: "acme/orders", identity: null, identity_candidates: ["work", "personal"] },
];
const BOXES = [
  { name: "synapse-amber", repo: "synapse" }, { name: "synapse-zed", repo: "synapse" },
  { name: "slate-one", repo: "slate" }, { name: "infra-a", repo: "infra" }, { name: "skein-x", repo: "skein" },
];
const work = GRANTS.identities[1];

// Broken by: the worst credential not deciding the line (work reads Working); the filter not
// reading the login; the count of repos taken from every repo.
test("each identity is one line with who it commits as, what it holds, its repos and its worst state", () => {
  const rows = idnRows(GRANTS, REPOS, "");
  assert.deepEqual(rows.map(r => r.name), ["personal", "work", "lab"]);
  assert.equal(rows[0].who, "Me <me@example.org>");
  assert.equal(rows[0].holds, "GitHub App");
  assert.equal(rows[0].used, "1 repo uses it");
  assert.equal(rows[0].state, "Working");
  assert.equal(rows[1].holds, "2 tokens");
  assert.equal(rows[1].used, "3 repos use it");
  assert.equal(rows[1].state, "Authorise it for acme");
  assert.equal(rows[1].tone, "bad");
  assert.equal(rows[2].who, "the fleet's own committer");
  assert.equal(rows[2].state, "Nothing stored");
  assert.equal(rows[2].used, "No repo uses it yet");
  // One on neither GitHub nor this machine alone uses no identity, whatever its record says.
  const lab = extra => idnRows(GRANTS, [{ id: "x", identity: "lab", ...extra }], "")[2].used;
  assert.equal(lab({ slug: "" }), "No repo uses it yet");
  assert.equal(lab({ machine_only: true }), "1 repo uses it");
  assert.deepEqual(idnRows(GRANTS, REPOS, "WK").map(r => r.id), ["work"]);
  assert.deepEqual(idnRows(GRANTS, REPOS, "nobody"), []);
});

// Broken by: a token with no file read as Working; an unchecked token read as refused; the App
// offered Replace.
test("a credential says what state it is in, and only a token can be replaced, removed or ticked", () => {
  const app = idnCredential({ id: "app", kind: "app", repos: [] }, null);
  assert.equal(app.token, false);
  assert.equal(app.ticks, false);
  const ok = idnCredential(work.credentials[0], GRANTS.credentials[0]);
  assert.equal(ok.title, "Token work-pat");
  assert.equal(ok.state, "Working");
  assert.match(ok.says, /^Fine-grained\. Allowed for the 2 repos ticked\. It can also reach 1 other repo; not allowed for it here\.$/);
  assert.equal(idnCredential({ id: "t", kind: "classic", repos: ["a/b"] }, { has_token: true }).says,
    "Classic. Allowed for the one repo ticked. It can reach every repo the account can push to; it is allowed only for the ones ticked.");
  assert.equal(idnCredential({ id: "t", kind: "fine_grained", repos: ["a/b"] }, { has_token: false }).state, "No token stored");
  const unchecked = idnCredential({ id: "t", kind: "fine_grained", repos: ["a/b"] }, { has_token: true, unchecked: "the network was down" });
  assert.equal(unchecked.state, "Not checked yet");
  assert.equal(unchecked.tone, "wait");
  const refused = idnCredential({ id: "t", kind: "fine_grained", repos: ["a/b"] }, { has_token: true, turned_down: "GitHub rejected it for a/b (401: Bad credentials)" });
  assert.equal(refused.state, "Refused by GitHub");
  assert.match(refused.says, /Bad credentials/);
  // Broken by: the line not saying the server asks again (SKEIN-1688).
  assert.ok(refused.says.endsWith(` ${IDN_ASKS_AGAIN}`), refused.says);
  assert.equal(idnCredential({ id: "read", kind: "fine_grained", repos: [], reads_only: true }, null).token, false);
});

// Broken by: every 403 read as an organisation's; the organisation not taken from the repo named.
test("a token an organisation has not authorised says which organisation, and any other refusal is GitHub's words alone", () => {
  const sso = GRANTS.credentials[1].turned_down;
  assert.equal(idnOrgToAuthorise(sso), "acme");
  assert.match(idnRefusal(sso), /^Authorise this token for acme: /);
  assert.ok(idnRefusal(sso).includes(sso));
  const other = "GitHub rejected it for acme/infra (403: Resource not accessible by personal access token)";
  assert.equal(idnOrgToAuthorise(other), "");
  assert.equal(idnRefusal(other), other);
});

// GitHub's 404 for a fine-grained token on a repo of an organisation, as the server words it. The
// body is GitHub's for any repo a token may not see; none is documented for a token pending approval.
const HIDDEN = "GitHub rejected it for acme/api (404: Not Found)";

// Broken by: any 404 read as waiting for an admin (no `token` asked, a classic token, a repo of the
// identity's own account, an unknown account); the org or the repo not taken from the refusal.
test("a fine-grained token GitHub hides an organisation's repo from may be waiting for that organisation's admin, and only that", () => {
  const fine = { login: "wk", classic: false };
  assert.deepEqual(idnOrgPending(HIDDEN, fine), { org: "acme", slug: "acme/api" });
  assert.deepEqual(idnOrgPending(`This token was not saved: ${HIDDEN}. Paste a fine-grained token.`, fine), { org: "acme", slug: "acme/api" });
  assert.equal(idnOrgPending(HIDDEN), null, "a 404 alone says nothing about approval");
  assert.equal(idnOrgPending(HIDDEN, { login: "wk", classic: true }), null, "a classic token is not approved by an organisation");
  assert.equal(idnOrgPending(HIDDEN, { login: "ACME", classic: false }), null, "the account's own repo is not an organisation's");
  assert.equal(idnOrgPending(HIDDEN, { login: "", classic: false }), null, "with no account known, it cannot be told from one's own");
  assert.equal(idnOrgPending("GitHub rejected it for acme/api (403: Resource not accessible by personal access token)", fine), null);
  assert.equal(idnOrgPending("GitHub rejected it for acme/api (401: Bad credentials)", fine), null);

  const said = idnRefusal(HIDDEN, "", fine);
  assert.ok(said.startsWith("Waiting for an acme admin, or not given acme/api. GitHub does not show this token acme/api. "), said);
  assert.match(said, /reads only public repos until an acme admin approves it, if acme asks for that, and GitHub emails you when they decide\./);
  assert.match(said, /If it is not waiting, add acme\/api to the token's repositories on GitHub, or use a token that has it\./);
  assert.ok(said.endsWith(`GitHub said: ${HIDDEN}`), "GitHub's own words are kept");
  assert.equal(idnRefusal(HIDDEN), HIDDEN, "without what is known of the token, GitHub's words alone");
  assert.equal(idnRefusal(HIDDEN, "", { login: "acme" }), HIDDEN);

  const line = idnCredential({ id: "t", kind: "fine_grained", repos: ["acme/api"] }, { has_token: true, turned_down: HIDDEN }, 0, "wk");
  assert.equal(line.state, "Waiting for an acme admin, or not given acme/api");
  assert.equal(line.tone, "bad");
  assert.ok(line.says.startsWith("Waiting for an acme admin"), line.says);
  assert.ok(line.says.endsWith(` ${IDN_ASKS_AGAIN}`), "it says skein asks again, so the line clears once approved");
  assert.equal(idnCredential({ id: "t", kind: "classic", repos: ["acme/api"] }, { has_token: true, turned_down: HIDDEN }, 0, "wk").state, "Refused by GitHub");
  assert.equal(idnCredential({ id: "t", kind: "fine_grained", repos: ["acme/api"] }, { has_token: true, reaches_all: true, turned_down: HIDDEN }, 0, "wk").state, "Refused by GitHub");
  assert.equal(idnCredential({ id: "t", kind: "fine_grained", repos: ["acme/api"] }, { has_token: true, turned_down: HIDDEN }, 0, "acme").state, "Refused by GitHub");
  // The identity's login reaches the line through the identity's row.
  const rows = idnRows({ identities: [{ id: "w", login: "wk", credentials: [{ id: "t", kind: "fine_grained", repos: ["acme/api"] }] }],
    credentials: [{ id: "t", has_token: true, turned_down: HIDDEN }] }, [], "", 0);
  assert.equal(rows[0].creds[0].state, "Waiting for an acme admin, or not given acme/api");

  assert.equal(idnTypedClassic("ghp_x"), true);
  assert.equal(idnTypedClassic(" gho_x"), true);
  assert.equal(idnTypedClassic("github_pat_x"), false);
  assert.equal(idnTypedClassic("typed-in-a-test"), false);
});

// Broken by: a repo reached by another credential listed for this one; unticked sorted first; the
// search ignored; the page size ignored; a repo the token can only read made tickable.
test("a token's repos are the ticked ones and the ones GitHub says it reaches, ticked first, searched and paged", () => {
  const listing = { repos: [
    { slug: "acme/web", push: true, credential: "work-pat" },
    { slug: "acme/handbook", push: false, credential: "work-pat" },
    { slug: "acme/synapse", push: true, credential: "work-pat" },
    { slug: "acme/other", push: true, credential: "infra-pat" },
  ] };
  const t = idnTicks(work.credentials[0], GRANTS.credentials[0], listing, REPOS, BOXES, "", 0);
  assert.deepEqual(t.rows.map(r => r.slug), ["acme/slate", "acme/synapse", "acme/billing", "acme/handbook", "acme/web"]);
  assert.deepEqual(t.rows.map(r => r.on), [true, true, false, false, false]);
  assert.equal(t.rows[1].note, "2 boxes");
  assert.equal(t.rows[0].note, "1 box");
  assert.deepEqual(t.rows.find(r => r.slug === "acme/handbook"), { slug: "acme/handbook", on: false, can: false, note: "read only" });
  assert.equal(t.rows.find(r => r.slug === "acme/web").can, true);
  assert.deepEqual(idnTicks(work.credentials[0], GRANTS.credentials[0], listing, REPOS, BOXES, "WEB", 0).rows.map(r => r.slug), ["acme/web"]);
  // A classic token reaches whatever the identity can push to, whichever credential listed it.
  const classic = idnTicks({ id: "c", kind: "classic", repos: [] }, null, listing, REPOS, BOXES, "", 0);
  assert.deepEqual(classic.rows.map(r => r.slug), ["acme/other", "acme/synapse", "acme/web"]);
  const many = { repos: Array.from({ length: IDN_PAGE * 2 + 3 }, (_, i) => ({ slug: `acme/r${String(i).padStart(3, "0")}`, push: true, credential: "c" })) };
  const p0 = idnTicks({ id: "c", kind: "fine_grained", repos: [] }, null, many, [], [], "", 0);
  assert.equal(p0.rows.length, IDN_PAGE);
  assert.equal(p0.pages, 3);
  assert.equal(p0.total, IDN_PAGE * 2 + 3);
  const p2 = idnTicks({ id: "c", kind: "fine_grained", repos: [] }, null, many, [], [], "", 2);
  assert.deepEqual(p2.rows.map(r => r.slug), ["acme/r048", "acme/r049", "acme/r050"]);
  assert.equal(idnTicks({ id: "c", kind: "fine_grained", repos: [] }, null, many, [], [], "", 9).page, 2);
});

// Broken by: the tick body carrying a token field; the label dropped (the server would blank it);
// the last tick sent, which the server refuses.
test("a tick sends the id, the label as it was and the new repos, never a token, and the last tick is refused in words", () => {
  const c = work.credentials[0];
  assert.deepEqual(idnTickBody(c, GRANTS.credentials[0], "acme/web", true), { body: { id: "work-pat", label: "work-pat", repos: ["acme/synapse", "acme/slate", "acme/web"] } });
  assert.deepEqual(idnTickBody(c, GRANTS.credentials[0], "ACME/Slate", false), { body: { id: "work-pat", label: "work-pat", repos: ["acme/synapse"] } });
  assert.deepEqual(Object.keys(idnTickBody(c, GRANTS.credentials[0], "acme/web", true).body), ["id", "label", "repos"]);
  const last = idnTickBody({ id: "t", repos: ["a/b"] }, null, "a/b", false);
  assert.equal(last.body, undefined);
  assert.match(last.problem, /Remove the token instead/);
});

// Broken by: an id with a capital or a space; an id an identity already has; "app" handed out.
test("a new token's id is its name in the server's alphabet, and none already taken", () => {
  assert.equal(idnNewId("Work PAT (2026)", []), "work-pat-2026");
  assert.equal(idnNewId("work pat", ["work-pat", "work-pat-2"]), "work-pat-3");
  assert.equal(idnNewId("App", []), "app-2");
  assert.equal(idnNewId("  ", []), "");
  assert.match(idnAddBody({ label: "", repos: ["a/b"], hasToken: true }, []).problem, /name/);
  assert.match(idnAddBody({ label: "x", repos: ["a/b"], hasToken: false }, []).problem, /Paste the token/);
  assert.match(idnAddBody({ label: "x", repos: [], hasToken: true }, []).problem, /Tick at least one/);
  assert.deepEqual(idnAddBody({ label: " New one ", repos: ["a/b"], hasToken: true }, ["new-one"]), { body: { id: "new-one-2", label: "New one", repos: ["a/b"] } });
});

// Broken by: boxes of a repo another token also covers listed as losing push; the boxes of every
// repo listed; a repo matched by case.
test("removing a token lists the boxes of the repos ticked on it alone", () => {
  const r = idnRemoval(work.credentials[0], work, REPOS, BOXES);
  assert.deepEqual(r.lines, [{ box: "synapse-amber", slug: "acme/synapse" }, { box: "synapse-zed", slug: "acme/synapse" }]);
  assert.equal(r.says, "2 boxes would have nothing to push with:");
  assert.equal(r.button, "Remove it, and 2 boxes stop pushing");
  assert.ok(r.notes.some(n => n === "acme/slate stays ticked on another token."));
  const infra = idnRemoval(work.credentials[1], work, REPOS, BOXES);
  assert.deepEqual(infra.lines, [{ box: "infra-a", slug: "acme/infra" }]);
  assert.equal(infra.button, "Remove it, and 1 box stops pushing");
  const none = idnRemoval({ id: "x", repos: ["acme/slate"] }, { credentials: [{ id: "x", repos: ["acme/slate"] }, work.credentials[0]] }, REPOS, BOXES);
  assert.deepEqual(none.lines, []);
  assert.match(none.says, /no box loses push access/);
  assert.equal(none.button, "Remove token");
  const idle = idnRemoval({ id: "x", repos: ["acme/gone"] }, { credentials: [{ id: "app", kind: "app" }] }, REPOS, BOXES);
  assert.equal(idle.says, "No box pushes with this token now.");
  assert.ok(idle.notes.some(n => n.startsWith("acme/gone has no box here")));
  assert.ok(idle.notes.some(n => n.includes("GitHub App")));
});

// SKEIN-2158. Broken by: a list not read yet (null) taken for one with no boxes in it.
test("before the boxes are read, no token is said to have none", () => {
  const gone = { id: "x", repos: ["acme/synapse"] };
  const r = idnRemoval(gone, { credentials: [gone] }, REPOS, null);
  assert.equal(r.says, "skein is still reading which boxes push with this token.");
  assert.ok(!r.notes.some(n => n.includes("has no box here")), r.notes.join(" "));
  const t = idnTicks({ id: "c", kind: "classic", repos: ["acme/synapse"] }, null, { repos: [{ slug: "acme/synapse", push: true, credential: "c" }] }, REPOS, null, "", 0);
  assert.equal(t.rows[0].note, "");
});

// Broken by: the time left read from the wrong clock; a grant with no expiry given one.
test("access given for a while says how long is left, and a probe says what it found", () => {
  const now = Date.parse("2026-12-10T12:12:00Z");
  assert.deepEqual(idnGrants(GRANTS, now), [
    { box: "synapse-amber", repo: "acme/docs", left: "48 min left", may: "may push to" },
    { box: "slate-one", repo: "acme/docs", left: "Until you end it", may: "may push to" },
  ]);
  assert.equal(idnGrants({ grants: [{ ...GRANTS.grants[1], reads_only: true }] }, now)[0].may, "may read, and not push to,");
  const good = idnProbe([{ repo: "a", ok: true, detail: "app" }, { repo: "b", ok: true, detail: "t" }]);
  assert.equal(good.tone, "ok");
  assert.equal(good.text, "GitHub would let a box push to each of the 2 repos.");
  const bad = idnProbe([{ repo: "a", ok: true, detail: "app" }, { repo: "b", ok: false, detail: "no credential" }]);
  assert.equal(bad.tone, "bad");
  assert.equal(bad.text, "1 repo of 2 failed the push check. It is under Needs attention.");
});

// SKEIN-1702. Broken by: `pairs` not read, an entry that names no pair drawn (its Withdraw would
// send nothing the route could find), or the time it was given dropped.
test("each standing grant for a pair of repos is listed with when it was given", () => {
  assert.deepEqual(idnPairs({ pairs: [
    { from: "acme/web", repo: "acme/docs", granted: "2026-12-10T09:30:00Z" },
    { from: "", repo: "acme/docs", granted: "2026-12-10T09:30:00Z" },
    { from: "acme/api", repo: "acme/docs" },
  ] }), [
    { from: "acme/web", repo: "acme/docs", granted: "2026-12-10T09:30:00Z" },
    { from: "acme/api", repo: "acme/docs", granted: "" },
  ]);
  assert.deepEqual(idnPairs(GRANTS), []);
  assert.deepEqual(idnPairs(null), []);
});

// Broken by: only the identity's own repos offered (an identity no repo uses can then be given no
// token); a repo GitHub lists as read-only offered; the identity left out of the body (the server
// then files the token under the identity of its first repo); a typed word that is no repo sent.
test("a token is added to the identity that is open, for repos offered or typed", () => {
  const listing = { repos: [{ slug: "acme/Synapse", push: true }, { slug: "acme/web", push: true }, { slug: "acme/handbook", push: false }] };
  assert.deepEqual(idnAddOffer("work", REPOS, listing), ["acme/synapse", "acme/slate", "Acme/Infra", "acme/web"]);
  assert.deepEqual(idnAddOffer("lab", REPOS, null), []);
  assert.deepEqual(idnSlugs(" acme/one, acme/two.js\nnot-a-repo https://github.com/a/b "), { slugs: ["acme/one", "acme/two.js"], bad: ["not-a-repo", "https://github.com/a/b"] });
  assert.deepEqual(idnAddBody({ label: "Lab", repos: [], typed: "lab/one LAB/One lab/two", hasToken: true, identity: "lab" }, []),
    { body: { id: "lab", label: "Lab", repos: ["lab/one", "lab/two"], identity: "lab" } });
  assert.match(idnAddBody({ label: "Lab", repos: ["a/b"], typed: "one two/", hasToken: true, identity: "lab" }, []).problem, /^one, two\/ are not a repo on GitHub/);
  assert.match(idnAddBody({ label: "Lab", repos: [], typed: "  ", hasToken: true, identity: "lab" }, []).problem, /or type one as owner\/name/);
});

// Broken by: an edit sending every field (a committer the owner did not touch is then rewritten);
// an identity made with no name; an edit that changes nothing sent anyway.
test("an identity is made with what was typed, and an edit sends only what changed", () => {
  assert.deepEqual(idnIdentityBody({ name: " Client A ", commitName: "Pat", commitEmail: " pat@a.example " }),
    { body: { name: "Client A", commit_name: "Pat", commit_email: "pat@a.example" } });
  assert.match(idnIdentityBody({ name: " " }).problem, /Give the identity a name/);
  assert.match(idnIdentityBody({ name: "x", commitEmail: "pat" }).problem, /pat is not an email address/);
  assert.deepEqual(idnIdentityBody({ name: "Day job", commitName: "W K", commitEmail: "wk@example.com" }, work), { body: { name: "Day job" } });
  assert.deepEqual(idnIdentityBody({ name: "work", commitName: "W K", commitEmail: "" }, work), { body: { commit_email: "" } });
  assert.equal(idnIdentityBody({ name: "work", commitName: "W K", commitEmail: "wk@example.com" }, work).problem, "Nothing is changed.");
  // An identity with no name is listed by its id, and saving that back is not a rename.
  assert.equal(idnIdentityBody({ name: "lab" }, GRANTS.identities[2]).problem, "Nothing is changed.");
});

// Broken by: the App offered to the identity that holds it; the identity it leaves not named; a
// button offered while this machine has no App set up.
test("using the GitHub App says which identity it leaves, and is not offered where it is", () => {
  const ready = { ...GRANTS, app_id: "123" };
  assert.deepEqual(idnApp("personal", ready), { can: false, says: "", button: "" });
  const a = idnApp("work", ready);
  assert.equal(a.ready, true);
  assert.equal(a.button, "Use the App here");
  assert.match(a.says, /^work's repos will push through GitHub App 123/);
  assert.match(a.says, /It leaves personal, whose repos then push with their tokens alone\./);
  assert.doesNotMatch(idnApp("lab", { identities: [GRANTS.identities[2]], app_id: "123" }).says, /It leaves/);
  assert.match(idnApp("work", { ...ready, app_problem: "the GitHub App key is not at /x" }).says, /cannot make tokens just now: the GitHub App key is not at \/x\./);
  const none = idnApp("work", GRANTS);
  assert.equal(none.ready, false);
  assert.equal(none.setup, true);
  assert.equal(none.offer, "Set up a GitHub App");
  assert.match(none.says, /^skein has no GitHub App set up on this machine yet/);
  assert.match(none.says, /give its App ID and that key here/);
  assert.equal(a.setup, undefined);
});

// Broken by: an id that is not a number sent; a key that is not one sent; a problem that quotes
// what was typed as the key; the open identity left out of the body.
test("setting up the App sends its id, its key and the open identity, and refuses what is neither", () => {
  // Shaped like a key and not one; put together so the tree holds no key header (residue-check).
  const KEY = ["-----BEGIN", "RSA PRIVATE KEY-----MIIEtypedinatest-----END RSA PRIVATE KEY-----"].join(" ");
  assert.match(idnAppSetupBody({ appId: "", key: KEY }).problem, /^Give the App ID/);
  assert.match(idnAppSetupBody({ appId: "12a", key: KEY }).problem, /is a number/);
  assert.match(idnAppSetupBody({ appId: "123", key: "" }).problem, /^Paste the App's private key/);
  const notKey = idnAppSetupBody({ appId: "123", key: "skein-test-typedinatest" });
  assert.match(notKey.problem, /^That is not a private key/);
  assert.doesNotMatch(notKey.problem, /typedinatest/);
  assert.deepEqual(idnAppSetupBody({ appId: " 123 ", key: KEY, identity: "work" }), { body: { app_id: "123", key: KEY, identity: "work" } });
});

// Broken by: a repo another credential reaches counted as the App's; the page stopping its asking
// before the App is seen installed, or going on after; a link drawn that is not GitHub's.
test("the App's line says it is waiting to be installed, with its link, until a repo is reached through it", () => {
  const g = { app_install_url: "https://github.com/apps/skein-test-app/installations/new" };
  const asking = idnAppInstall(g, null, "");
  assert.equal(asking.watch, true);
  const waiting = idnAppInstall(g, { repos: [{ slug: "acme/x", credential: "work-pat", credentials: ["work-pat"] }], notes: [] }, "");
  assert.equal(waiting.state, "waiting");
  assert.equal(waiting.watch, true);
  assert.deepEqual(waiting.link, { href: g.app_install_url, text: "Install it on GitHub" });
  assert.equal(idnAppInstall({ app_install_url: "https://evil.example/apps/x" }, { repos: [], notes: [] }, "").link, null);
  const failed = idnAppInstall(g, { repos: [], notes: ["The GitHub App could not be asked: GitHub said 401: Bad credentials"] }, "");
  assert.equal(failed.state, "unknown");
  assert.equal(failed.watch, true);
  const done = idnAppInstall(g, { repos: [
    { slug: "acme/a", credential: "app", credentials: ["app"] },
    { slug: "me/b", credential: "work-pat", credentials: ["work-pat", "app"] },
  ], notes: [] }, "");
  assert.equal(done.state, "installed");
  assert.equal(done.watch, false);
  assert.equal(done.link, null);
  assert.match(done.says, /^Installed: it reaches 2 repos of acme, me\./);
});

// ---------- the repos table, Needs attention and the filter (SKEIN-1988) ----------

// Broken by: the token in use taken from any identity's tokens rather than the repo's own; a repo
// with no token offered Add where another identity has one (Switch is the fix); a token's problem
// not making its repos' Status; the App not covering a repo with no token.
test("each repo's row says its identity and token, a ✓ when nothing is wrong, and the one fix when something is", () => {
  const now = Date.parse("2026-12-10T12:00:00Z");
  const t = Object.fromEntries(idnTable(GRANTS, REPOS, BOXES, now, null).map(r => [r.repo, r]));
  assert.equal(t.synapse.identityName, "work");
  assert.equal(t.synapse.token, "work-pat");
  assert.equal(t.synapse.boxes, 2);
  assert.equal(t.synapse.status.tone, "ok");
  // The menu: the identity's tokens that reach it, with how many repos each covers.
  assert.deepEqual(t.slate.tokens, [{ id: "work-pat", name: "work-pat", repos: 2 }, { id: "infra-pat", name: "infra-pat", repos: 2 }]);
  assert.deepEqual(t.synapse.tokens.map(x => x.id), ["work-pat"]);
  // infra-pat is refused for an organisation's SAML: its repo says which identity and which token.
  assert.equal(t.infra.status.short, "Token refused");
  assert.equal(t.infra.status.says, "Token infra-pat of work is refused by GitHub.");
  assert.deepEqual(t.infra.status.fix, { kind: "replace", label: "Replace token", identity: "work", cred: "infra-pat" });
  assert.equal(t.skein.app, true);
  assert.equal(t.skein.status.tone, "ok");
  assert.equal(t.notes.status.short, "Not on GitHub");
  assert.equal(t.orders.status.short, "Not chosen yet");
  assert.match(t.orders.status.says, /^2 identities can reach it\. Until you choose/);
  assert.equal(t.orders.status.fix.kind, "pick");
  // A repo whose identity has no token for it: Add, or Switch where another identity has one.
  const extra = { identities: [...GRANTS.identities, { id: "side", name: "Side", credentials: [{ id: "side-pat", kind: "fine_grained", repos: ["o/x"] }] }], credentials: GRANTS.credentials };
  const [bare] = idnTable(extra, [{ id: "y", slug: "o/y", identity: "lab" }], [], now, null);
  assert.equal(bare.status.says, "lab has no token for it, so its boxes cannot push.");
  assert.deepEqual(bare.status.fix, { kind: "add", label: "Add token", repo: "y", identity: "lab", slug: "o/y" });
  const [moved] = idnTable(extra, [{ id: "x", slug: "o/x", identity: "lab" }], [], now, null);
  assert.equal(moved.status.short, "No token");
  assert.equal(moved.status.says, "lab has no token for it. Side has one.");
  assert.deepEqual(moved.status.fix, { kind: "switch", label: "Switch to Side", repo: "x", to: "side" });
  // A push check that failed is the repo's Status, without its pointer back to this page.
  const probed = idnTable(GRANTS, REPOS, BOXES, now, [{ repo: "synapse", ok: false, detail: "work cannot write acme/synapse — tick one under Settings → GitHub identities" }]);
  assert.equal(probed[0].status.short, "Push check failed");
  assert.equal(probed[0].status.says, "work cannot write acme/synapse.");
});

// SKEIN-2031. Broken by: a repo not chosen for drawn as a fault, or offered only an identity; one set
// to no identity drawn as something to fix, or under Needs attention; one whose identity is gone
// drawn as either of them.
test("a repo not chosen for is a warning with both choices, one set to no identity is quiet, and a gone identity is a fault", () => {
  const repos = [{ id: "a", slug: "o/a" }, { id: "b", slug: "o/b", no_identity: true }, { id: "c", slug: "o/c", identity: "left" }];
  const table = idnTable(GRANTS, repos, [], 0, null);
  const [a, b, c] = table;
  assert.deepEqual([a.none, a.status.tone, a.status.fix.kind, a.status.also.kind], [false, "wait", "pick", "none"]);
  assert.match(a.status.says, /no push, no gh and no private repos/);
  assert.deepEqual([b.none, b.status.tone, b.status.short, b.status.fix], [true, "dim", "No GitHub access", null]);
  assert.deepEqual([c.none, c.status.tone, c.status.short], [false, "bad", "Identity gone"]);
  // Its own page says the same words, and says nothing of an identity that is there.
  assert.equal(idnRepoGone(repos[2], GRANTS.identities).says, c.status.says);
  assert.equal(idnRepoGone({ id: "d", identity: "work" }, GRANTS.identities), null);
  assert.equal(idnRepoGone(repos[0], GRANTS.identities), null);
  assert.deepEqual(idnAttention(table, GRANTS, null, 0).map(x => [x.repos[0], x.tone, x.also.kind]), [["a", "wait", "none"], ["c", "bad", "none"]]);
  assert.equal(idnTickEffect("work", "o/b", repos, GRANTS).says, "b is set to No identity, so this tick does nothing until it uses work.");
});

// Broken by: the pairs' own field not read, or `pairs: null` breaking the list beside it.
test("standing grants skein cannot read are said, and none is listed", () => {
  const g = { pairs: null, pairs_unread: { says: "skein cannot read the standing access you gave (parsing /x/git-pair-grants.json: EOF)", fix: "make that file readable" } };
  assert.equal(idnPairsUnread(g), "Skein cannot read the standing access you gave (parsing /x/git-pair-grants.json: EOF). To mend it, make that file readable.");
  assert.deepEqual(idnPairs(g), []);
  assert.equal(idnPairsUnread({ pairs: [], pairs_unread: null }), "");
  assert.equal(idnUnread(g), "");
});

// Broken by: the boxes' own field not read, or `grants: null` breaking the list.
test("write access skein cannot read is said, and none is listed", () => {
  const g = { grants: null, grants_unread: { says: "skein cannot read the write access you gave to boxes (parsing /x/git-grants.json: EOF)", fix: "make that file readable" } };
  assert.equal(idnGrantsUnread(g), "Skein cannot read the write access you gave to boxes (parsing /x/git-grants.json: EOF). To mend it, make that file readable.");
  assert.deepEqual(idnGrants(g, 0), []);
  assert.equal(idnGrantsUnread({ grants: [], grants_unread: null }), "");
  assert.equal(idnPairsUnread(g), "");
});

// Broken by: `idnTable` reading null identities as an empty list ("Identity gone", and a row in
// Needs attention for every repo), or the page's sentence leaving out the file or what to do.
test("identities skein cannot read are said once, and no repo's identity is called gone", () => {
  const g = { identities: null, credentials: [], identities_unread: { says: "skein cannot read your GitHub identities (parsing /x/identities.json: EOF)", fix: "make that file readable" } };
  assert.equal(idnUnread(g), "Skein cannot read your GitHub identities (parsing /x/identities.json: EOF). To mend it, make that file readable.");
  assert.equal(idnUnread(GRANTS), "");
  assert.equal(idnUnread({ identities: [], identities_unread: null }), "");
  const repos = [{ id: "a", slug: "o/a", identity: "work" }, { id: "b", slug: "o/b", no_identity: true }];
  const [a, b] = idnTable(g, repos, [], 0, null);
  assert.deepEqual([a.identity, a.unread, a.status.tone, a.status.short, a.status.fix], ["work", true, "dim", "Not known", null]);
  assert.deepEqual(a.options.map(o => o.id), ["work"]);
  assert.equal(b.status.short, "No GitHub access");
  assert.deepEqual(idnAttention([a, b], g, null, 0), []);
});

// Broken by: the expiry counted in UTC days or said with "day(s)"; the warning starting before the
// week; a token whose name is only a repo's called by that repo alone.
test("a token expiring inside the week is its repos' Status and one row of Needs attention, with its date", () => {
  const now = Date.parse("2026-12-10T12:00:00Z");
  const at = now + 5 * 86400000 + 3600000;
  const g = {
    identities: [{ id: "pr", name: "prateekreddy", credentials: [{ id: "prateekreddy-skein", kind: "fine_grained", repos: ["prateekreddy/skein", "o/sync"] }] }],
    credentials: [{ id: "prateekreddy-skein", label: "", has_token: true, expires: new Date(at).toISOString().slice(0, 19).replace("T", " ") + " UTC", expiry_asked: "2026-12-01T00:00:00Z" }],
  };
  const repos = [{ id: "skein", slug: "prateekreddy/skein", identity: "pr" }, { id: "sync", slug: "o/sync", identity: "pr" }];
  const table = idnTable(g, repos, [{ name: "a", repo: "sync" }, { name: "b", repo: "sync" }], now, null);
  assert.equal(table[1].tokenName, "for prateekreddy/skein");
  assert.equal(table[1].status.short, "Expires in 5 days");
  const day = idnShortDate(at, now);
  assert.equal(day, `${new Date(at).getDate()} ${["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][new Date(at).getMonth()]}`);
  assert.equal(table[1].status.says, `The token for prateekreddy/skein expires in 5 days (${day}). Boxes using it lose GitHub access then.`);
  const attn = idnAttention(table, g, null, now);
  assert.equal(attn.length, 1, JSON.stringify(attn));
  assert.deepEqual(attn[0].repos, ["skein", "sync"]);
  assert.equal(attn[0].boxes, 2);
  assert.equal(attn[0].fix.kind, "replace");
  // Eight days off is no warning.
  const far = { ...g, credentials: [{ ...g.credentials[0], expires: new Date(now + 8 * 86400000).toISOString().slice(0, 19).replace("T", " ") + " UTC" }] };
  assert.deepEqual(idnAttention(idnTable(far, repos, [], now, null), far, null, now), []);
});

// Broken by: the health line drawn for a stored token the page already reads (said twice); its
// detail said whole, with "day(s)" and its long paragraph.
test("the health report's expiry is a short row only for a credential this page does not hold", () => {
  const now = Date.parse("2026-12-10T12:00:00Z");
  const gh = { token_expiry: { level: "unsatisfied", detail: "$GH_TOKEN expires in 3 days, on 2026-12-13 13:19:49 UTC. Nothing inside the fleet can renew it, and when it goes every box loses GitHub at once", fix: "regenerate it on github.com, then on your HOST run: sbx secret set github" } };
  const row = idnHealthRow(gh, GRANTS, now);
  assert.equal(row.says, `$GH_TOKEN expires in 3 days (${idnShortDate(Date.UTC(2026, 11, 13, 13, 19, 49), now)}). Boxes that use it lose GitHub access then.`);
  assert.equal(row.fix.kind, "recipe");
  assert.equal(row.fix.text, "Regenerate it on github.com, then on your HOST run: sbx secret set github.");
  assert.equal(idnHealthRow({ token_expiry: { level: "unsatisfied", detail: "work-pat (acme/synapse, acme/slate) expires in 1 day, on 2026-12-11 10:00:00 UTC. …" } }, GRANTS, now), null);
  assert.equal(idnHealthRow({ token_expiry: { level: "unsatisfied", detail: "acme/slate, acme/infra expires in 1 day, on 2026-12-11 10:00:00 UTC" } }, GRANTS, now), null);
  assert.equal(idnHealthRow({ token_expiry: { level: "satisfied", detail: "the nearest deadline is …" } }, GRANTS, now), null);
  assert.match(idnHealthRow({ token_expiry: { level: "unsatisfied", detail: "the gh login expired 2 days ago, on 2026-12-08 10:00:00 UTC" } }, GRANTS, now).says, /^the gh login expired \(\d+ Dec\)\. Boxes that use it have no GitHub access\.$/);
});

// Broken by: the filter reading identity names alone (the token label and repo names find nothing);
// the table not narrowed with it.
test("the filter finds an identity by its name, a token's name, or a repo that uses it, and narrows the repos alike", () => {
  const ids = f => idnRows(GRANTS, REPOS, f).map(r => r.id);
  assert.deepEqual(ids("lab"), ["lab"]);
  assert.deepEqual(ids("infra-pat"), ["work"]);
  assert.deepEqual(ids("synapse"), ["work"]);
  assert.deepEqual(ids("me/skein"), ["personal"]);
  assert.deepEqual(ids("orders"), []);
  const table = idnTable(GRANTS, REPOS, BOXES, 0, null);
  assert.deepEqual(idnTableFilter(table, "SLATE").map(r => r.repo), ["slate"]);
  assert.deepEqual(idnTableFilter(table, "personal").map(r => r.repo), ["skein"]);
  assert.deepEqual(idnTableFilter(table, "infra-pat").map(r => r.repo), ["infra"]);
  assert.equal(idnTableFilter(table, "").length, REPOS.length);
});

// SKEIN-1986. Broken by: a tick under another identity said as taking effect; the offer naming the
// identity the repo has rather than the one it would switch to.
test("a tick under an identity the repo does not use offers to switch it, and one that takes effect offers nothing", () => {
  const e = idnTickEffect("personal", "acme/slate", REPOS, GRANTS);
  assert.deepEqual(e, { repo: "slate", to: "personal", button: "Switch slate to personal",
    says: "slate uses work, so this tick does nothing until slate switches to personal." });
  assert.equal(idnTickEffect("work", "ACME/slate", REPOS, GRANTS), null);
  // A repo that is not in skein has no boxes of its own: the tick alone gives it to nobody (SKEIN-2152).
  const away = idnTickEffect("personal", "acme/not-here", REPOS, GRANTS);
  assert.equal(away.to, "", "nothing to switch");
  assert.equal(away.says, "acme/not-here is not a repo in skein, so no box gets the token by this alone. A box of personal gets it once it asks for acme/not-here and you allow it in the Inbox.");
  // And a token for reading only goes to no box by a tick, its repo's own included (SKEIN-2153).
  assert.equal(idnTickEffect("work", "acme/slate", REPOS, GRANTS, true).says,
    "A box of work gets it once it asks for acme/slate and you allow it in the Inbox.");
  assert.equal(idnTickEffect("work", "acme/orders", REPOS, GRANTS).says, "orders has no identity yet, so this tick does nothing until it uses work.");
  // And the token's own list shows which repos another identity holds.
  const t = idnTicks(work.credentials[0], GRANTS.credentials[0], null, [...REPOS, { id: "bill", slug: "acme/billing", identity: "personal" }], BOXES, "", 0, { identity: "work", grants: GRANTS });
  assert.equal(t.rows.find(r => r.slug === "acme/billing").note, "bill uses personal");
  assert.equal(t.rows.find(r => r.slug === "acme/synapse").note, "2 boxes");
});

// The owner's decision of 2026-12-21: a token's ticks are an allow-list. Broken by: an identity with
// nothing ticked for a repo offered as if it could act for it; a token GitHub says reaches the repo
// put in its menu without a tick; choosing such an identity switching at once.
test("the menus mark an identity not allowed for a repo, and choosing it asks to allow the repo on a token first", () => {
  const g = { ...GRANTS, credentials: [...GRANTS.credentials.slice(0, 1).map(c => ({ ...c, reaches_more: ["acme/billing", "acme/other"] })), GRANTS.credentials[1]] };
  const repos = [{ id: "synapse", slug: "acme/synapse", identity: "work" }, { id: "other", slug: "acme/other", identity: "work" }];
  const [syn, other] = idnTable(g, repos, [], 0, null);
  assert.deepEqual(syn.options.map(o => o.label), ["personal", "work", "lab — not allowed for synapse"]);
  assert.deepEqual(other.tokens, []);
  assert.deepEqual(other.others.map(t => t.id), ["work-pat", "infra-pat"]);
  assert.deepEqual(other.status.fix, { kind: "allow", label: "Allow on work-pat", repo: "other", identity: "work", slug: "acme/other", cred: "work-pat" });
  assert.deepEqual(idnSwitchOffer(syn, "personal", g), { now: true });
  const lab = idnSwitchOffer(syn, "lab", g);
  assert.equal(lab.now, false);
  assert.equal(lab.says, "lab has no token yet. Add one for synapse, then switch.");
  const g2 = { ...g, identities: g.identities.map(i => i.id === "lab" ? { ...i, credentials: [{ id: "lab-pat", kind: "fine_grained", repos: ["lab/one"] }] } : i) };
  const [syn2] = idnTable(g2, repos, [], 0, null);
  const offer = idnSwitchOffer(syn2, "lab", g2);
  assert.equal(offer.says, "lab has no token allowed for synapse. Allow synapse on lab's token lab-pat?");
  assert.deepEqual(offer.tokens.map(t => t.id), ["lab-pat"]);
});

// The owner's decision of 2026-12-21: picking a token never shrinks the allow-list. Broken by: the
// pick unticking the token in use (any body for work-pat); the choice not recorded (no `token`);
// a token not yet allowed picked without its tick; the recorded choice not deciding the table.
test("picking a token records it as the repo's, ticks it if it is not allowed yet, and unticks nothing", () => {
  assert.deepEqual(idnPickToken(GRANTS, "work", "acme/slate", "infra-pat"),
    { tick: null, token: "infra-pat", name: "token infra-pat", kept: ["token work-pat"] });
  const add = idnPickToken(GRANTS, "work", "acme/billing", "infra-pat");
  assert.deepEqual(add.tick, { id: "infra-pat", label: "", repos: ["acme/slate", "acme/infra", "acme/billing"] });
  assert.deepEqual(add.kept, []);
  assert.ok(idnPickToken(GRANTS, "work", "acme/slate", "nope").problem);
  const chosen = REPOS.map(r => (r.id === "slate" ? { ...r, token: "infra-pat" } : r));
  const slate = idnTable(GRANTS, chosen, BOXES, 0, null).find(r => r.repo === "slate");
  assert.equal(slate.token, "infra-pat");
  assert.deepEqual(slate.tokens.map(t => t.id), ["work-pat", "infra-pat"]);
  // A choice no longer ticked is not used.
  const stale = idnTable(GRANTS, REPOS.map(r => (r.id === "synapse" ? { ...r, token: "infra-pat" } : r)), BOXES, 0, null)[0];
  assert.equal(stale.token, "work-pat");
});

// Broken by: a token named after the repo it was added for read as that repo's only one; a rename
// sending a token or dropping its ticks.
test("a token named only after a repo says it is for that repo, says how many it covers, and can be renamed", () => {
  assert.equal(idnTokenName({ id: "prateekreddy-skein", repos: ["o/sync", "prateekreddy/skein"] }, { label: "" }).title, "Token for prateekreddy/skein");
  assert.equal(idnTokenName({ id: "acme-first", repos: [] }, { label: "acme/first" }).name, "for acme/first");
  assert.equal(idnTokenName({ id: "w", repos: [] }, { label: "work" }).ref, "token work");
  assert.equal(idnCredential(work.credentials[0], GRANTS.credentials[0]).covers, "covers 2 repos");
  assert.deepEqual(idnRenameBody(work.credentials[0], GRANTS.credentials[0], " Work "), { body: { id: "work-pat", label: "Work", repos: ["acme/synapse", "acme/slate"] } });
  assert.equal(idnRenameBody(work.credentials[0], GRANTS.credentials[0], "work-pat").problem, "Nothing is changed.");
  assert.equal(idnHere("No token — tick one under Settings → GitHub identities"), "No token");
});

// Broken by: the repos left with no token counted whatever identity they use, or counted where the
// identity holds the App.
test("removing a token counts the repos of its identity it leaves with no token", () => {
  assert.deepEqual(idnRemoval(work.credentials[0], work, REPOS, BOXES).bare, ["synapse"]);
  assert.deepEqual(idnRemoval(work.credentials[1], work, REPOS, BOXES).bare, ["infra"]);
  assert.deepEqual(idnRemoval({ id: "x", repos: ["me/skein"] }, GRANTS.identities[0], REPOS, BOXES).bare, []);
});

// ---------- expiry, counted from a pinned "now" (SKEIN-1669) ----------

const DAY = 86400000;
const EXPIRES = "2026-10-15 13:19:49 UTC";          // GitHub's spelling, as measured
const AT = Date.UTC(2026, 9, 15, 13, 19, 49);
const asked = { expires: EXPIRES, expiry_asked: "2026-10-01T00:00:00Z" };
const TICKED = ["acme/synapse", "acme/slate"];

test("GitHub's spelling of an expiry is read as the UTC moment it names, and nothing else is", () => {
  assert.equal(idnExpiryAt(EXPIRES), AT);
  assert.equal(idnExpiryAt("  2026-10-15 13:19:49  "), AT, "the zone is UTC whether or not it is written");
  for (const bad of ["", "soon", "2026-10-15", "2026-10-15T13:19:49Z", "2026-02-31 00:00:00 UTC", "2026-13-01 00:00:00 UTC", "2026-10-15 25:00:00 UTC", null]) {
    assert.ok(Number.isNaN(idnExpiryAt(bad)), String(bad));
  }
});

test("a token's expiry warns from exactly seven days ahead, and counts whole days left", () => {
  assert.equal(IDN_WARN_DAYS, 7);
  const at = left => idnExpiryOf(asked, AT - left, TICKED);

  // One millisecond outside the week it is only said; at seven days exactly it is a warning.
  const outside = at(7 * DAY + 1);
  assert.deepEqual([outside.level, outside.state, outside.tone], ["far", "", ""]);
  assert.equal(outside.says, "It expires on 15 October 2026, in 7 days.");
  const edge = at(7 * DAY);
  assert.deepEqual([edge.level, edge.state, edge.tone], ["soon", "Expires in 7 days", "wait"]);
  assert.equal(edge.says, "It expires on 15 October 2026 at 13:19 UTC. After that the boxes of acme/synapse and acme/slate cannot push with it. Replace token stores a new one and keeps its ticks.");

  // Days are rounded down, so each boundary is a day's own first millisecond.
  assert.equal(at(7 * DAY - 1).state, "Expires in 6 days");
  assert.equal(at(3 * DAY + 5 * 3600000).state, "Expires in 3 days");
  assert.equal(at(2 * DAY).state, "Expires in 2 days");
  assert.equal(at(DAY).state, "Expires in 1 day");
  assert.equal(at(DAY - 1).state, "Expires within a day");
  assert.equal(at(1).state, "Expires within a day");
  assert.equal(at(40 * DAY + 3).says, "It expires on 15 October 2026, in 40 days.");
  assert.equal(at(8 * DAY).says, "It expires on 15 October 2026, in 8 days.");
});

test("a token is expired from the moment GitHub named, and says how long ago", () => {
  const past = by => idnExpiryOf(asked, AT + by, ["acme/synapse"]);
  const now = past(0);
  assert.deepEqual([now.level, now.state, now.tone], ["expired", "Expired", "bad"]);
  assert.equal(now.says, "It expired on 15 October 2026, less than a day ago, so GitHub refuses it and the boxes of acme/synapse cannot push with it. Replace token stores a new one and keeps its ticks.");
  assert.match(past(DAY - 1).says, /less than a day ago/);
  assert.match(past(DAY).says, /, 1 day ago,/);
  assert.match(past(3 * DAY + 1).says, /, 3 days ago,/);
  assert.match(idnExpiryOf(asked, AT + 1, []).says, /and its boxes cannot push/);
  assert.match(idnExpiryOf(asked, AT - DAY, ["a/one", "a/two", "a/three"]).says, /the boxes of a\/one, a\/two and a\/three cannot/);
});

test("an expiry GitHub was not asked about says nothing, and one it does not have or skein cannot read says so", () => {
  assert.deepEqual(idnExpiryOf({ expires: EXPIRES }, AT, TICKED), { level: "", state: "", tone: "", says: "" }, "a date with no time it was asked is not a reading");
  assert.deepEqual(idnExpiryOf(undefined, AT, TICKED).level, "");
  assert.deepEqual(idnExpiryOf({ expires: "", expiry_asked: "2026-10-01T00:00:00Z" }, AT, TICKED), { level: "none", state: "", tone: "", says: "GitHub gives it no expiry date." });
  assert.deepEqual(idnExpiryOf({ expires: "next spring", expiry_asked: "2026-10-01T00:00:00Z" }, AT, TICKED), { level: "unread", state: "", tone: "", says: "GitHub says it expires next spring." });
});

test("a token's line carries its expiry: said while far, a warning inside the week, and Expired before anything GitHub said", () => {
  const c = { id: "work-pat", kind: "fine_grained", repos: TICKED };
  const d = { label: "work-pat", has_token: true, ...asked };
  const far = idnCredential(c, d, AT - 30 * DAY);
  assert.deepEqual([far.state, far.tone], ["Working", "ok"]);
  assert.equal(far.says, "Fine-grained. Allowed for the 2 repos ticked. It expires on 15 October 2026, in 30 days.");
  const soon = idnCredential(c, d, AT - 3 * DAY);
  assert.deepEqual([soon.state, soon.tone], ["Expires in 3 days", "wait"]);
  assert.match(soon.says, /^Fine-grained\. It expires on 15 October 2026 at 13:19 UTC\. After that the boxes of acme\/synapse and acme\/slate cannot push/);
  const gone = idnCredential(c, { ...d, turned_down: "GitHub rejected it for acme/synapse (401: Bad credentials)" }, AT + 2 * DAY);
  assert.deepEqual([gone.state, gone.tone], ["Expired", "bad"]);
  assert.match(gone.says, /It expired on 15 October 2026, 2 days ago/);
  // Not yet asked: the line is the one it always was.
  assert.equal(idnCredential(c, { label: "work-pat", has_token: true }, AT).says, "Fine-grained. Allowed for the 2 repos ticked.");
  assert.match(idnCredential(c, { ...d, expires: "" }, AT).says, /ticked\. GitHub gives it no expiry date\.$/);
  // What needs doing first still leads: a token not checked yet, and one with no token stored.
  assert.equal(idnCredential(c, { ...d, unchecked: "a/one: timed out" }, AT - DAY).state, "Not checked yet");
  assert.equal(idnCredential(c, { ...d, has_token: false }, AT - DAY).state, "No token stored");

  // The closed identity's line shows the warning, counted from the same now.
  const grants = { identities: [{ id: "work", name: "work", credentials: [c] }], credentials: [{ id: "work-pat", ...d }] };
  assert.deepEqual([idnRows(grants, [], "", AT - 3 * DAY)[0].state, idnRows(grants, [], "", AT - 3 * DAY)[0].tone], ["Expires in 3 days", "wait"]);
  assert.equal(idnRows(grants, [], "", AT - 30 * DAY)[0].state, "Working");
});

// ---------- the address GitHub gives for single sign-on ----------

const SSO = "https://github.com/orgs/acme/sso?authorization_request=skein-test-sso-request";
const SAML = "GitHub rejected it for acme/infra (403: Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization.)";

test("only a page on github.com is ever a link", () => {
  assert.equal(idnSsoUrl(SSO), SSO);
  for (const bad of [
    "", null, undefined, "https://github.com", "http://github.com/orgs/acme/sso", "https://github.com.example.net/orgs/acme/sso",
    "https://github.com@example.net/x", "https://example.net/https://github.com/", "javascript:alert(1)", " https://github.com/orgs/acme/sso",
    "https://github.com/orgs/acme/sso x", "https://github.com/a\"onclick=\"b", "https://github.com/a'b", "https://github.com/<script>", "https://github.com/a\\b",
    "https://github.com/a\nb", "HTTPS://GITHUB.COM/orgs/acme/sso", `https://github.com/${"a".repeat(600)}`,
  ]) assert.equal(idnSsoUrl(bad), "", String(bad));
});

test("a single sign-on refusal with GitHub's address is a link naming the organisation, and no other refusal is", () => {
  const NOW = Date.parse("2026-12-10T12:00:00Z");
  const fresh = idnSsoLink(SAML, SSO, "2026-12-10T11:30:00Z", NOW);
  assert.equal(fresh.href, SSO);
  assert.equal(fresh.text, "Authorise it for acme on GitHub");
  // The server asks again on its tick (SKEIN-1688), so the line says it clears without a press.
  assert.equal(fresh.note, "Once it is authorised, this line clears on its own: skein asks GitHub again every twenty minutes for the first hour and then less often, at most six hours apart, with a new link each time GitHub still refuses it. Replace token with the same token asks at once.");
  // GitHub's links for this run out: one given more than an hour ago says so. The hour is exact.
  assert.equal(idnSsoLink(SAML, SSO, "2026-12-10T11:00:00Z", NOW).note, fresh.note);
  assert.match(idnSsoLink(SAML, SSO, "2026-12-10T10:59:59Z", NOW).note, /^GitHub gave this link more than an hour ago/);
  assert.equal(idnSsoLink(SAML, SSO, "", NOW).note, fresh.note, "one just received has no time to be old by");
  assert.equal(idnSsoLink("GitHub rejected it for acme/infra (401: Bad credentials)", SSO, "", NOW), null, "an address is only for the refusal it answers");
  assert.equal(idnSsoLink(SAML, "https://github.com.example.net/orgs/acme/sso", "", NOW), null);
  assert.equal(idnSsoLink(SAML, "", "", NOW), null);

  assert.equal(idnRefusal(SAML, SSO), `Authorise this token for acme: GitHub gave the link below for it. GitHub said: ${SAML}`);
  assert.match(idnRefusal(SAML, "https://example.net/"), /choose Configure SSO beside it/, "without an address it says where to click");
  assert.ok(!idnRefusal(SAML, SSO).includes(SSO), "the address is a link, not words");

  const c = { id: "infra-pat", kind: "fine_grained", repos: ["acme/infra"] };
  const d = { label: "infra-pat", has_token: true, turned_down: SAML, sso_url: SSO, sso_asked: "2026-12-10T11:30:00Z" };
  const line = idnCredential(c, d, NOW);
  assert.deepEqual([line.state, line.tone, line.link.href], ["Authorise it for acme", "bad", SSO]);
  assert.match(line.says, /GitHub gave the link below/);
  assert.ok(!line.says.includes(IDN_ASKS_AGAIN), "said once, beside the link, not twice");
  const bare = idnCredential(c, { ...d, sso_url: "" }, NOW);
  assert.equal(bare.link, null);
  assert.match(bare.says, /choose Configure SSO beside it/);
  assert.equal(idnCredential(c, { ...d, turned_down: "", sso_url: SSO }, NOW).link, null, "no refusal, no link");
});

// Broken by: `credentials` ignored, so a repo the App reached first is not this token's to tick;
// `idnMore` reading a page that is not a whole number; `idnWithMore` dropping a repo already
// listed, listing one twice, or keeping the page to ask for after the last one (SKEIN-1669).
test("a token's list names every repo it reaches, and asks GitHub for more one page at a time", () => {
  const c = { id: "work-pat", kind: "fine_grained", repos: [] };
  const listing = { repos: [{ slug: "acme/both", push: true, credential: "app", credentials: ["app", "work-pat"] }], notes: [], cut: true, more: { "work-pat": 4 } };
  assert.deepEqual(idnTicks(c, { has_token: true }, listing, [], [], "", 0).rows.map(r => r.slug), ["acme/both"]);
  assert.deepEqual(idnTicks({ ...c, id: "infra-pat" }, { has_token: true }, listing, [], [], "", 0).rows, []);

  assert.equal(idnMore(listing, "work-pat"), 4);
  assert.equal(idnMore(listing, "infra-pat"), 0);
  assert.equal(idnMore({ more: { "work-pat": "4" } }, "work-pat"), 0);
  assert.equal(idnMore(null, "work-pat"), 0);

  const got = { repos: [{ slug: "ACME/both", push: true, credential: "work-pat", credentials: ["work-pat"] }, { slug: "acme/far", push: true, credential: "work-pat", credentials: ["work-pat"] }], more: { "work-pat": 5 } };
  const next = idnWithMore(listing, "work-pat", got);
  assert.deepEqual(next.repos.map(r => [r.slug, r.credentials]), [["acme/both", ["app", "work-pat"]], ["acme/far", ["work-pat"]]]);
  assert.equal(idnMore(next, "work-pat"), 5);
  assert.deepEqual(listing.more, { "work-pat": 4 }, "the listing it was given is not changed");
  const last = idnWithMore(next, "work-pat", { repos: [], more: {} });
  assert.equal(idnMore(last, "work-pat"), 0);
  assert.equal(last.repos.length, 2);
});

// Broken by: `idnReadToken` reading a stored token from the identities alone rather than from
// `read_pat_set`; and the forget line not naming whose boxes lose their reads.
test("the read-only token is said from read_pat_set, names whose boxes read with it, and says what Forget costs", () => {
  const none = idnReadToken({ ...GRANTS, read_pat_set: false });
  assert.equal(none.set, false);
  assert.equal(none.offer, "Add a read-only token");
  assert.equal(none.forget, "");
  const held = idnReadToken({ ...GRANTS, read_pat_set: true });
  assert.equal(held.set, true);
  assert.deepEqual([held.state, held.tone], ["Stored, not checked", "dim"]);
  assert.equal(held.offer, "Replace token");
  assert.match(held.says, /^work's boxes read with it/);
  assert.match(held.forget, /stop being readable to work's boxes/);
  // Stored, and no identity lists it (an identities file written before it joined one).
  const loose = idnReadToken({ identities: [], read_pat_set: true });
  assert.match(loose.says, /^Boxes read with it/);
  assert.match(loose.forget, /readable to the boxes\./);
  assert.equal(idnReadToken(null).set, false);
  // The read token's own line under its identity sends the owner to where it is changed.
  assert.match(idnCredential({ id: "read", kind: "fine_grained", repos: [], reads_only: true }, null).says, /under Read-only token/);
});

// SKEIN-2149. Broken by: an identity whose one token skein never asks GitHub about read as
// "Working", or one that also has a token GitHub answered for read as not checked.
test("an identity that holds only a read-only token is not checked, rather than working", () => {
  const read = { id: "read", kind: "fine_grained", repos: [], reads_only: true };
  const row = credentials => idnRows({ identities: [{ id: "me", name: "me", credentials }], credentials: [{ id: "pat", has_token: true, repos: ["a/b"] }] }, [], "", 0)[0];
  assert.deepEqual([row([read]).state, row([read]).tone], ["Not checked", "dim"]);
  const both = row([{ id: "pat", kind: "fine_grained", repos: ["a/b"] }, read]);
  assert.deepEqual([both.state, both.tone], ["Working", "ok"]);
});

// SKEIN-2153. Broken by: a token for reading read as the identity's one read-only token, which has no
// ticks and no Remove; one GitHub says can push read as fine; its Remove naming boxes that would lose
// push access; the add form's choice not sent, or sent for an ordinary token; its last days said with
// no date; one GitHub refuses still read as fine (SKEIN-2163).
test("a token for reading only is ticked, replaced and removed as a token, and says it lets no box push", () => {
  const c = { id: "docs-read", kind: "fine_grained", repos: ["acme/docs"], reads_only: true };
  const line = idnCredential(c, { label: "docs-read", has_token: true });
  assert.deepEqual([line.title, line.state, line.tone, line.token, line.ticks], ["Token docs-read", "Reading only", "ok", true, true]);
  assert.match(line.says, /gives it to a box you let read the repo ticked, and to no other/);
  const wide = idnCredential(c, { has_token: true, reaches_more: ["acme/web"] });
  assert.deepEqual([wide.state, wide.tone], ["It can push", "bad"]);
  assert.match(wide.says, /push to acme\/web, so skein gives it to no box/);
  const dated = { has_token: true, expiry_asked: "2026-12-01T00:00:00Z", expires: "2027-01-05 09:00:00 UTC" };
  const soon = idnCredential(c, dated, Date.UTC(2027, 0, 1));
  assert.deepEqual([soon.state, soon.tone], ["Expires in 4 days", "wait"]);
  assert.match(soon.says, /It expires soon: 5 Jan\.$/);
  const refused = { ...dated, turned_down: "GitHub rejected it (401: Bad credentials)" };
  const revoked = idnCredential(c, refused, Date.UTC(2027, 0, 1));
  assert.deepEqual([revoked.state, revoked.tone], ["Refused by GitHub", "bad"]);
  assert.match(revoked.says, /401: Bad credentials/);
  assert.equal(idnCredential(c, refused, Date.UTC(2027, 1, 1)).state, "Expired", "its date is why");
  assert.equal(idnReadToken({ identities: [{ id: "work", name: "work", credentials: [c] }], read_pat_set: false }).set, false);
  assert.match(idnRemoval(c, "work", REPOS, BOXES).says, /No box loses push access/);
  const ticks = idnTicks(c, {}, null, REPOS, BOXES, "", 0, { identity: "work", grants: GRANTS });
  assert.ok(ticks.rows.some(r => r.slug === "acme/slate" && r.can && !r.on), "a repo in skein can be ticked");
  const typed = { label: "docs", repos: ["acme/docs"], hasToken: true, identity: "work" };
  assert.equal(idnAddBody({ ...typed, reading: true }, []).body.reads_only, true);
  assert.equal("reads_only" in idnAddBody(typed, []).body, false);
});

// Broken by: Remove armed by anything but the token's name typed (an empty field, a prefix, the id
// of a token that has a label, another case); the name read from somewhere other than the line's
// label; a token with no label not falling back to its id (SKEIN-1944).
test("a token's Remove stays disabled until its name is typed exactly", () => {
  const line = idnCredential({ id: "work-pat", repos: ["a/one"], kind: "fine_grained" }, { label: "work laptop", has_token: true }, 0, "");
  assert.equal(idnRemoveName(line), "work laptop");
  for (const typed of ["", undefined, "work", "Work laptop", "work-pat", "work laptop."]) {
    assert.equal(idnRemoveArmed(line, typed), false, `armed by ${JSON.stringify(typed)}`);
  }
  assert.equal(idnRemoveArmed(line, "work laptop"), true);
  assert.equal(idnRemoveArmed(line, " work laptop "), true, "spaces around it are forgiven, as the server forgives them");
  const bare = idnCredential({ id: "old-pat", repos: ["a/one"], kind: "classic" }, { has_token: true }, 0, "");
  assert.equal(idnRemoveName(bare), "old-pat");
  assert.equal(idnRemoveArmed(bare, "old-pat"), true);
  assert.equal(idnRemoveArmed(null, ""), false, "nothing to name is never armed");
});

// Settings → GitHub identities at /next (SKEIN-1602), in a real browser against a real `skein-server`.
//
// Real: the repo records (`repos.json`, two repos recorded under the identity `work`) as
// `GET /api/repos` serves them, `DELETE /api/fleet/git-credentials/<id>`, whose answer the page
// reads, and every write of SKEIN-1668: `POST /api/fleet/identities` and `/<id>` and `/<id>/app`
// against a real `identities.json` holding the same three identities with no credential, and
// `POST /api/repos/<id>/settings`, whose move is read back through the real `GET /api/repos`, and
// `POST /api/fleet/git-pairs/withdraw` against a real `git-pair-grants.json` (SKEIN-1702). Each
// passes through the browser's route so what was sent is seen, and the fake list below is changed
// only by what the real server answered. Faked in the BROWSER: the identities and their credentials (`GET /api/fleet/git-grants`),
// because a real one needs a token GitHub answers for; GitHub's listing; the writes to
// `POST /api/fleet/git-credentials`, which the real route answers only after asking GitHub about the
// token; the probe; the grant's end; the box list; and the health report, of which the page reads the
// expiry line alone. The shapes
// faked are the ones the routes serve (`api_git_grants`, `gitgate::Listing`, `gitgate::ProbeResult`).
// What is under test is what the PAGE asks, what it sends, and what it shows.
//
// The token typed here is the string below, which is not one and starts with no prefix GitHub uses.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - `showSetting` loading the identities whatever page is chosen: "identities are asked for only
//   when their page is opened".
// - `idnHealthRow` drawing nothing for a credential the page does not hold: "a credential this page
//   does not hold that expires soon is one short row, its recipe a button away".
// - the filter field's typing thrown away: "one identity is open at a time, and the filter narrows
//   the list".
// - `drawIds` keeping the caret and not the selection: the same check, "a redraw lost what was
//   selected, and the filter is left at \"k\"".
// - `idnTicks` without its page slice: "a token's repos are searched and shown a page at a time".
// - `idsTick` sending the token field too: "a tick sends the id, the label and the repos, and no token".
// - `idnTickBody` letting the last tick through: "the last tick is refused in words and nothing is sent".
// - `idsReplace` sending the credential's repos with the token: "Replace sends the token alone, says
//   the ticks are kept, and leaves no token on the page".
// - `idnRefusal` returning the text as it came: "a token an organisation has not authorised says
//   which organisation". The same check went red when `drawIds` kept a typed token by writing it
//   into the field's `value` attribute, which is the page's HTML.
// - Remove's button deleting at once: "Remove first lists the boxes that lose push access, and
//   removes only when confirmed".
// - `idnRemoveArmed` answering true whatever was typed: the same check, "Remove can be pressed
//   before the token's name is typed" (SKEIN-1944).
// - `idsAdd` sending the label as the id: "a token is added under a name with the repos ticked for it".
// - `idsAdd` not sending the identity that is open: "a token is added under a name with the repos
//   ticked for it" and "an identity no repo uses is given a token for a repo that is typed".
// - `idnSlugs` taking any word as a repo: the second of those.
// - `idsSaveIdentity` posting an empty name instead of saying so: "an identity is made from the
//   page, and a name already taken is refused in the server's words".
// - `idnIdentityBody` sending every field of an edit: "Edit renames an identity and sends only what
//   changed, and its tokens and repos stay".
// - the App's button posting at once, with nothing said first: "the GitHub App is put under another
//   identity only after saying which one it leaves".
// - `idsMoveRepo` sending the identity's name for its id: "the Identity menu moves a repo to
//   another identity through the real route, and says so once".
// - `idnProbe` reading every answer as a pass: "Check all now says which repo cannot be pushed to".
// - `idnTable` naming an identity's first token whatever it is ticked for: "each repo says which
//   identity it uses and with what".
// - `idnRows` matching identity names alone: "the filter finds identities and repos by a repo's
//   name or a token's" (SKEIN-1988).
// - `idnTable` giving a repo with no token no fix: "a repo with no token says so and its button
//   fixes it" (SKEIN-1988).
// - `idnPickToken` unticking the token in use: "picking another token for a repo records it and
//   leaves the first one allowed".
// - `idnTickEffect` answering null for every tick: "ticking a repo on a token of another identity
//   offers to switch the repo there" (SKEIN-1986).
// - `idsEndGrant` ending the grant by box alone: "ending a box's access names the box and the repo".
// - `idnExpiryOf` warning only once the date has passed (`left <= 0` for the week's test): "a
//   token's own line counts the days to its expiry and warns inside the week".
// - `idsSend` not reading the refusal's `sso_url`: "the address GitHub gives for authorising a
//   token is a link the owner opens, and the page never asks for it".
// - `idnSsoUrl` passing any address: "an address that is not on github.com is never a link".
// - `idsMore` asking the identity's whole listing again instead of the page named (`credential` left
//   off), and `idnTicks` ignoring `credentials`: "a token GitHub has more repos for asks for the
//   next page of that token alone".
// - the SSO note left saying Replace token is the only way to ask again (SKEIN-1688): "the address
//   GitHub gives for authorising a token is a link the owner opens, and the page never asks for it".
// - `idsSend` not passing on what is known of the token, and `idnRows` not giving the identity's
//   login to its lines: "a fine-grained token GitHub hides an organisation's repo from says it may
//   be waiting for that organisation's admin".
// - `saveView` forgetting the setting: "a reload comes back to the identities, and a repo's name
//   there opens its page".
// - `idnPairs` drawing no pair, and separately `gitgate::withdraw_pair` withdrawing every pair:
//   "each standing grant for a pair of repos is listed, and Withdraw ends that one alone"
//   (SKEIN-1702).
// - `idsStoreRead` sending an empty field, which the route reads as Forget; the read form drawn
//   without `idform`, so a redraw drops what is typed in it; and the typed token written into the
//   field's `value` attribute: "the read-only token is stored from its own field through the real
//   route, and what is typed survives a redraw and is never on the page" (SKEIN-1728).
// - Forget's button forgetting at once: "Forget says whose boxes stop reading, and forgets only
//   when confirmed, through the real route".
//
//   node tests/ui/next-identities.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "c".repeat(64);
const TYPED = "typed-in-a-test-and-not-a-token-1602";
const READ_TYPED = "typed-in-a-test-and-not-a-read-token-1728";
const root = freshFixture(fixtureRoot(), "skein-next-identities-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
// An App id and no key: enough for the App to be put under an identity, and nothing can be minted.
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ github_app_id: "123" }));
fs.writeFileSync(path.join(home, "identities.json"), JSON.stringify({ identities: ["personal", "work", "lab"].map(id => ({ id, name: id })) }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([
  { id: "alpha", source: "https://github.com/acme/alpha.git" },
  { id: "beta", source: "https://github.com/acme/beta.git" },
].map(r => ({
  ...r, identity: "work", work: path.join(root, "work", r.id), store: path.join(root, "store", r.id),
  check: "", plane_project: "", sync_connection: "", review_queue: false,
}))));

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const json = (body, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });

await page.route("**/api/boxes", route => route.fulfill(json([
  { name: "alpha-main", repo: "alpha", state: "working", branch: "main" },
  { name: "alpha-two", repo: "alpha", state: "stale", branch: "fix" },
  { name: "beta-one", repo: "beta", state: "working", branch: "main" },
])));

// What the server would hold: three identities, `work` with two tokens. The fake write route
// changes it as the real one would, so what the page shows next is read back, not assumed.
const SSO = "GitHub rejected it for acme/alpha (403: Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization.)";
const held = {
  identities: [
    { id: "personal", name: "personal", login: "me", commit_name: "Me", commit_email: "me@example.org", credentials: [{ id: "app", kind: "app", repos: [] }] },
    { id: "work", name: "work", login: "wk", commit_name: "W K", commit_email: "wk@example.com", credentials: [
      { id: "work-pat", kind: "fine_grained", repos: ["acme/alpha", "acme/beta"] },
      { id: "infra-pat", kind: "fine_grained", repos: ["acme/beta"] },
    ] },
    { id: "lab", name: "lab", login: "", commit_name: "", commit_email: "", credentials: [] },
  ],
  labels: { "work-pat": "work-pat", "infra-pat": "infra" },
  // More of a credential's entry, by id, as `api_git_grants` serves it: `expires` and
  // `expiry_asked`, `turned_down`, `sso_url` and `sso_asked`. Set by the check that reads it.
  more: {},
  // Whether a read-only token is stored, as `api_git_grants` says it: set from what the real
  // `POST /api/fleet/git-read-token` did, by the check that sends one.
  readSet: false,
  grants: [{ box: "alpha-main", repo: "acme/docs", granted: "2026-12-10T12:00:00Z", expires: new Date(Date.now() + 48 * 60e3 + 20e3).toISOString(), access: "granted" }],
};
// Two standing grants for a pair of repos, where `gitgate::pair_grants` reads them.
const PAIRS = path.join(home, "git-pair-grants.json");
fs.writeFileSync(PAIRS, JSON.stringify([
  { from: "acme/alpha", repo: "acme/docs", granted: "2026-12-10T09:30:00Z" },
  { from: "acme/beta", repo: "acme/docs", granted: "2026-12-10T10:00:00Z" },
]));
const pairsOnDisk = () => JSON.parse(fs.readFileSync(PAIRS, "utf8"));
const grantsBody = () => ({
  identities: held.unread ? null : held.identities,
  identities_unread: held.unread || null,
  app_id: "123",
  credentials: held.identities.flatMap(i => i.credentials).filter(c => c.kind !== "app").map(c => ({
    id: c.id, label: held.labels[c.id] || "", kind: c.kind, repos: c.repos, has_token: true, unchecked: "", turned_down: "", cannot_read: "", reaches_more: [], reaches_all: false, problem: "",
    expires: "", expiry_asked: "", sso_url: "", sso_asked: "", ...(held.more[c.id] || {}),
  })),
  grants: held.grantsUnread ? null : held.grants,
  grants_unread: held.grantsUnread || null,
  // The standing grants for a pair of repos, read from the real file the real withdraw route
  // writes (SKEIN-1702), so what the page shows after a withdrawal is what the server left.
  pairs: held.pairsUnread ? null : pairsOnDisk(),
  pairs_unread: held.pairsUnread || null,
  read_pat_set: held.readSet,
});
let grantsAsks = 0;
const grantEnds = [];
await page.route("**/api/fleet/git-grants", route => { grantsAsks++; route.fulfill(json(grantsBody())); });
await page.route("**/api/fleet/git-grants/**", route => {
  grantEnds.push(`${route.request().method()} ${new URL(route.request().url()).pathname}`);
  held.grants = [];
  route.fulfill({ status: 204, body: "" });
});
const posts = [];
let refuse = "";
let refuseSso = "";     // the address the refusal carries, as the route's `sso_url`
await page.route("**/api/fleet/git-credentials", route => {
  const body = JSON.parse(route.request().postData() || "null");
  posts.push(body);
  if (refuse) {
    const why = refuse, sso = refuseSso;
    refuse = ""; refuseSso = "";
    return route.fulfill({ status: 400, json: { error: why, ...(sso ? { sso_url: sso } : {}) } });
  }
  const c = held.identities.flatMap(i => i.credentials).find(x => x.id === body.id);
  if (c && body.repos && body.repos.length) c.repos = body.repos;
  else if (!c) { (held.identities.find(i => i.id === body.identity) || held.identities[1]).credentials.push({ id: body.id, kind: "fine_grained", repos: body.repos }); held.labels[body.id] = body.label; }
  route.fulfill({ status: 204, body: "" });
});
// The identity writes and the repo move go to the real server; `held` follows its answers.
const writes = [];
const passThrough = after => async route => {
  const req = route.request();
  const real = await route.fetch();
  const text = await real.text();
  const w = { method: req.method(), path: new URL(req.url()).pathname, body: JSON.parse(req.postData() || "null"), status: real.status(), text };
  writes.push(w);
  if (real.ok() && after) after(w, text ? JSON.parse(text) : null);
  route.fulfill({ response: real, body: text });
};
await page.route("**/api/fleet/identities", passThrough((w, made) => {
  held.identities.push({ id: made.id, name: made.name, login: "", commit_name: made.commit_name, commit_email: made.commit_email, credentials: [] });
}));
await page.route("**/api/fleet/identities/**", passThrough(w => {
  const [id, what] = w.path.split("/api/fleet/identities/")[1].split("/");
  const i = held.identities.find(x => x.id === decodeURIComponent(id));
  if (what === "app") {
    for (const o of held.identities) o.credentials = o.credentials.filter(c => c.kind !== "app");
    i.credentials.unshift({ id: "app", kind: "app", repos: [] });
  } else Object.assign(i, w.body);
}));
// A repo's token choice (`token`) is answered here, since the real server holds no token to check
// it against, and laid over the real `GET /api/repos`; every other setting goes to the real server.
const repoTokens = {};
const tokenWrites = [];
const realSettings = passThrough();
await page.route("**/api/repos/*/settings", route => {
  const body = JSON.parse(route.request().postData() || "null");
  if (!body || !("token" in body)) return realSettings(route);
  const id = decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]);
  tokenWrites.push({ id, body });
  repoTokens[id] = body.token;
  route.fulfill(json({ id, token: body.token }));
});
await page.route("**/api/repos", async route => {
  const real = await route.fetch();
  const list = await real.json();
  route.fulfill(json(Array.isArray(list) ? list.map(r => (r.id in repoTokens ? { ...r, token: repoTokens[r.id] } : r)) : list));
});
// The read-only token goes to the real route, which keeps it in `private/github-read-token` and records it
// in the real `identities.json`; `held` follows what is on disk afterwards.
const READ_FILE = path.join(home, "private", "github-read-token");
const realIdentities = () => JSON.parse(fs.readFileSync(path.join(home, "identities.json"), "utf8")).identities || [];
await page.route("**/api/fleet/git-read-token", passThrough(() => {
  held.readSet = fs.existsSync(READ_FILE);
  const holder = realIdentities().find(i => (i.credentials || []).some(c => c.id === "read"));
  for (const i of held.identities) i.credentials = i.credentials.filter(c => c.id !== "read");
  if (holder) held.identities.find(i => i.id === holder.id).credentials.push({ id: "read", kind: "fine_grained", repos: [], reads_only: true });
}));
const deletes = [];
const UNTOLD = "alpha-main: its token could not be taken back";
await page.route("**/api/fleet/git-credentials/*", async route => {
  const id = decodeURIComponent(new URL(route.request().url()).pathname.split("/").pop());
  const real = await route.fetch();
  deletes.push({ id, method: route.request().method(), sent: route.request().postData(), status: real.status(), body: await real.text() });
  held.identities[1].credentials = held.identities[1].credentials.filter(c => c.id !== id);
  route.fulfill({ response: real, json: { ...(await real.json()), problems: [UNTOLD] } });
});
const listed = [];
const morePages = [];    // each `credential=…&page=…` the page asked, as "<credential> <page>"
await page.route("**/api/github/repos*", route => {
  const q = new URL(route.request().url()).searchParams;
  const id = q.get("identity");
  if (q.has("credential")) {
    morePages.push(`${q.get("credential")} ${q.get("page")}`);
    // One more page for infra-pat alone: a repo only it reaches, and one the App reached first.
    return route.fulfill(json({ repos: [
      { slug: "acme/far", visibility: "private", pushed_at: "", push: true, credential: "infra-pat", credentials: ["infra-pat"], clone_url: "" },
      { slug: "acme/both", visibility: "private", pushed_at: "", push: true, credential: "app", credentials: ["app", "infra-pat"], clone_url: "" },
    ], notes: [], cut: false, more: {} }));
  }
  listed.push(id);
  if (id !== "work") return route.fulfill(json({ repos: [], notes: [], cut: false, more: {} }));
  route.fulfill(json({ repos: [
    ...Array.from({ length: 28 }, (_, i) => ({ slug: `acme/r${String(i).padStart(2, "0")}`, visibility: "private", pushed_at: "", push: true, credential: "work-pat", clone_url: "" })),
    { slug: "acme/web", visibility: "private", pushed_at: "", push: true, credential: "work-pat", clone_url: "" },
    { slug: "acme/handbook", visibility: "private", pushed_at: "", push: false, credential: "work-pat", clone_url: "" },
    { slug: "acme/alpha", visibility: "private", pushed_at: "", push: true, credential: "work-pat", clone_url: "" },
  ], notes: [], cut: true, more: { "infra-pat": 4 } }));
});
let probes = 0;
await page.route("**/api/fleet/git-probe", route => {
  probes++;
  route.fulfill(json([{ repo: "alpha", ok: true, detail: "work-pat" }, { repo: "beta", ok: false, detail: "infra cannot write acme/beta — expired, revoked, or scoped to another repository" }]));
});
let healthAsks = 0;      // the Inbox reads the health report too (its login items), so this counts every reader
await page.route("**/api/health", route => { healthAsks++; route.fulfill(json({
  token_expiry: { level: "unsatisfied", detail: "$GH_TOKEN expires in 3 days, on 2026-12-13 10:00:00 UTC. Nothing inside the fleet can renew it", fix: "regenerate it on github.com, then on your HOST run: sbx secret set github" },
})); });

// Every request the page makes to GitHub itself. There must be none: an address GitHub gave is a
// link the owner opens, and nothing here follows it.
const toGithub = [];
page.on("request", r => { if (/^https?:\/\/([^/]*\.)?github\.com\b/.test(r.url())) toGithub.push(r.url()); });
// GitHub's own spelling of a moment, as its expiry header writes it.
const githubTime = ms => `${new Date(ms).toISOString().slice(0, 19).replace("T", " ")} UTC`;
// The identities read again, as the page does whenever its own page is chosen.
const readAgain = async () => {
  const before = grantsAsks;
  await page.locator('.setnav [data-setting="identities"]').click();
  await until(() => grantsAsks > before);
};

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const text = sel => page.locator(sel).innerText();
const visible = async sel => (await page.locator(sel).count()) > 0 && page.locator(sel).first().isVisible();
const said = key => text(`#identities [data-said="${key}"]`);
const names = async sel => (await page.locator(sel).allInnerTexts()).map(s => s.trim());
const tokenOnPage = async () => (await page.content()).includes(TYPED);

// The board above, through the event stream the page draws it from (lift.mjs).
await streamFromRoutes(page);
await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

console.log("\nthe list");
await check("identities are asked for only when their page is opened", async () => {
  await page.locator("#nav-settings").click();
  if (!(await visible("#cost"))) throw new Error("Settings did not open on Cost");
  await page.waitForTimeout(400);
  // The Inbox reads health and git-grants as well, so the page's own state says whether it loaded.
  const loaded = () => page.evaluate(() => ({ grants: IDS.grants !== null, health: IDS.health !== null }));
  const before = await loaded();
  if (before.grants || before.health) throw new Error(`the identities page loaded with Cost on screen: ${JSON.stringify(before)}`);
  const asked = { grants: grantsAsks, health: healthAsks };
  await page.locator('.setnav [data-setting="identities"]').click();
  if (!(await until(async () => (await page.locator("#identities .idrow").count()) === 3))) throw new Error("the three identities were not listed");
  if (await visible("#cost")) throw new Error("Cost is still on screen");
  if (!(await until(async () => grantsAsks > asked.grants && healthAsks > asked.health && (await loaded()).grants && (await loaded()).health, 3000))) throw new Error(`opening it asked for the identities ${grantsAsks - asked.grants} times and the expiry ${healthAsks - asked.health}`);
  const rows = await names("#identities .idrow");
  if (!rows[0].includes("personal") || rows[0].includes("me@example.org") || !rows[0].includes("GitHub App") || !rows[0].includes("No repo uses it yet")) throw new Error(`personal reads ${rows[0]}`);
  if (!rows[1].includes("2 tokens") || !rows[1].includes("2 repos use it") || !rows[1].includes("Working")) throw new Error(`work reads ${rows[1]}`);
  if (!rows[2].includes("Nothing stored")) throw new Error(`lab reads ${rows[2]}`);
  if (!(await text("#idssub")).startsWith("3 identities.")) throw new Error(`the heading says ${await text("#idssub")}`);
});
await check("a credential this page does not hold that expires soon is one short row, its recipe a button away", async () => {
  const row = '#idsattn [data-attn="health"]';
  if (!(await until(async () => await visible(row)))) throw new Error("no row for it");
  const t = await text(`${row} .idattsays`);
  if (!/^\$GH_TOKEN expires in 3 days \(1[23] Dec( 2026)?\)\. Boxes that use it lose GitHub access then\.$/.test(t)) throw new Error(`it says ${t}`);
  if (await page.locator(`${row} .idattrecipe`).count()) throw new Error("the recipe shows before it is asked for");
  await page.locator(`${row} [data-fix="recipe"]`).click();
  if (!(await until(async () => (await page.locator(`${row} .idattrecipe`).count()) === 1))) throw new Error("How to renew showed nothing");
  if (!(await text(`${row} .idattrecipe`)).startsWith("Regenerate it on github.com")) throw new Error(`the recipe reads ${await text(`${row} .idattrecipe`)}`);
});
await check("one identity is open at a time, and the filter narrows the list", async () => {
  await page.locator('#identities [data-identity="work"]').click();
  if (!(await until(async () => (await page.locator('#identities .idcred').count()) === 2))) throw new Error("work's two tokens were not drawn");
  if (!(await until(() => listed.includes("work")))) throw new Error("GitHub was not asked what work reaches");
  await page.locator('#identities [data-identity="personal"]').click();
  if (!(await until(async () => (await page.locator('#identities [data-open="personal"]').count()) === 1))) throw new Error("personal did not open");
  if (await page.locator('#identities [data-open]').count() !== 1) throw new Error("two identities are open");
  if (await page.locator('#identities [data-open="personal"] [data-ids="replace"]').count()) throw new Error("the App is offered Replace token");
  await page.locator("#idsfilter").fill("wk");
  if (!(await until(async () => (await page.locator("#identities .idrow").count()) === 1))) throw new Error("the filter did not narrow the list");
  if (!(await names("#identities .idrow"))[0].includes("work")) throw new Error("the filter kept the wrong identity");
  // Cleared as Playwright's `fill("")` does it, a selection and then a Delete, with a redraw in
  // between, as a GitHub answer arriving at that moment makes one. Keeping only the caret collapsed
  // the selection, the Delete took the "w", and every later check that needed another identity
  // failed on a list filtered to "k".
  await page.evaluate(() => { const f = document.getElementById("idsfilter"); f.focus(); f.select(); drawIds(); });
  await page.keyboard.press("Delete");
  if (!(await until(async () => (await page.locator("#identities .idrow").count()) === 3))) throw new Error(`a redraw lost what was selected, and the filter is left at ${JSON.stringify(await page.locator("#idsfilter").inputValue())}`);
  await page.locator('#identities [data-identity="work"]').click();
  await until(async () => (await page.locator('#identities .idcred').count()) === 2);
});
// SKEIN-1988. What would make this fail: the filter reading identity names alone (a repo's name or
// a token's finds nothing), or the repos table not narrowed with it.
await check("the filter finds identities and repos by a repo's name or a token's", async () => {
  const repoRows = () => page.locator("#idsuses [data-use]").evaluateAll(els => els.map(e => e.dataset.use));
  if (JSON.stringify(await repoRows()) !== JSON.stringify(["alpha", "beta"])) throw new Error(`the table lists ${JSON.stringify(await repoRows())}`);
  await page.locator("#idsfilter").fill("beta");
  if (!(await until(async () => JSON.stringify(await repoRows()) === JSON.stringify(["beta"])))) throw new Error(`filtered by a repo, the table lists ${JSON.stringify(await repoRows())}`);
  const ids = await page.locator("#identities .idrow").evaluateAll(els => els.map(e => e.dataset.identity));
  if (JSON.stringify(ids) !== JSON.stringify(["work"])) throw new Error(`filtered by a repo, the identities are ${JSON.stringify(ids)}`);
  await page.locator("#idsfilter").fill("infra");
  if (!(await until(async () => JSON.stringify(await page.locator("#identities .idrow").evaluateAll(els => els.map(e => e.dataset.identity))) === JSON.stringify(["work"])))) throw new Error("a token's name did not find its identity");
  await page.locator("#idsfilter").fill("");
  if (!(await until(async () => (await page.locator("#identities .idrow").count()) === 3))) throw new Error("clearing the filter did not bring the rest back");
});

// The owner's decision of 2026-12-21. What would make this fail: picking a token unticking the one
// in use (a tick sent for work-pat), the choice not recorded, or the menu not showing it.
await check("picking another token for a repo records it and leaves the first one allowed", async () => {
  posts.length = 0;
  tokenWrites.length = 0;
  const opts = await page.locator('#idsuses select[data-picktok="beta"] option').evaluateAll(els => els.map(e => e.value));
  if (JSON.stringify(opts) !== JSON.stringify(["work-pat", "infra-pat", "__add"])) throw new Error(`beta's token menu offers ${JSON.stringify(opts)}`);
  await page.locator('#idsuses select[data-picktok="beta"]').selectOption("infra-pat");
  if (!(await until(() => tokenWrites.length === 1))) throw new Error("the choice was not sent");
  if (JSON.stringify(tokenWrites[0]) !== JSON.stringify({ id: "beta", body: { token: "infra-pat" } })) throw new Error(`it sent ${JSON.stringify(tokenWrites[0])}`);
  if (!(await until(async () => (await said("top")) === "beta now uses token infra. Token work-pat stays allowed for beta, unused. Its boxes are being given it."))) throw new Error(`it says ${await said("top")}`);
  if (!(await until(async () => (await page.locator('#idsuses select[data-picktok="beta"]').inputValue()) === "infra-pat"))) throw new Error("the menu does not show the choice");
  if (posts.length) throw new Error(`a tick was sent: ${JSON.stringify(posts)}`);
  if (!held.identities[1].credentials.find(c => c.id === "work-pat").repos.includes("acme/beta")) throw new Error("work-pat is no longer allowed for beta");
  await page.locator('#idsuses select[data-picktok="beta"]').selectOption("work-pat");
  if (!(await until(async () => (await page.locator('#idsuses select[data-picktok="beta"]').inputValue()) === "work-pat"))) throw new Error("the choice did not go back");
});

console.log("\nwhen a token expires");
await check("a token's own line counts the days to its expiry and warns inside the week", async () => {
  const HOUR = 3600e3, DAY = 24 * HOUR;
  const asked = new Date().toISOString();
  // An hour past the whole day, so the count cannot tip over while the check runs.
  held.more = {
    "infra-pat": { expires: githubTime(Date.now() + 3 * DAY + HOUR), expiry_asked: asked },
    "work-pat": { expires: githubTime(Date.now() + 40 * DAY + HOUR), expiry_asked: asked },
  };
  await readAgain();
  const state = id => text(`[data-cred="${id}"] .idstate`);
  const says = id => text(`[data-cred="${id}"] .idsays`);
  if (!(await until(async () => (await state("infra-pat")) === "Expires in 3 days"))) throw new Error(`infra-pat reads ${await state("infra-pat")}`);
  if (!(await says("infra-pat")).includes("After that the boxes of acme/beta cannot push with it. Replace token stores a new one and keeps its ticks.")) throw new Error(`it says ${await says("infra-pat")}`);
  if (await state("work-pat") !== "Working") throw new Error(`a token 40 days from its date reads ${await state("work-pat")}`);
  if (!/It expires on \d{1,2} [A-Z][a-z]+ \d{4}, in 40 days\.$/.test(await says("work-pat"))) throw new Error(`work-pat says ${await says("work-pat")}`);
  const row = (await text('#identities [data-identity="work"] .idstate')).trim();
  if (row !== "Expires in 3 days") throw new Error(`the identity's own line reads ${row}`);

  // Past its date: said as expired, with what it costs.
  held.more = { "infra-pat": { expires: githubTime(Date.now() - 2 * DAY - HOUR), expiry_asked: asked } };
  await readAgain();
  if (!(await until(async () => (await state("infra-pat")) === "Expired"))) throw new Error(`a token past its date reads ${await state("infra-pat")}`);
  if (!(await says("infra-pat")).includes(", 2 days ago, so GitHub refuses it and the boxes of acme/beta cannot push with it.")) throw new Error(`it says ${await says("infra-pat")}`);
  // The token alpha and beta push with, inside the week, its date with a year when that is another
  // than this one: one row of Needs attention for both
  // repos, and each repo's Status says it, from the same reading.
  held.more = { "work-pat": { expires: githubTime(Date.now() + 3 * DAY + HOUR), expiry_asked: asked } };
  await readAgain();
  const soon = '#idsattn [data-attn="cred:work-pat"]';
  if (!(await until(async () => await visible(soon)))) throw new Error("no Needs attention row for the token");
  const soonRow = await text(soon);
  if (!soonRow.startsWith("alpha, beta · 3 boxes") || !/Token work-pat expires in 3 days \(\d{1,2} [A-Z][a-z]{2}( \d{4})?\)\. Boxes using it lose GitHub access then\./.test(soonRow) || !soonRow.includes("Replace token")) throw new Error(`the row reads ${soonRow}`);
  if (!(await text('#idsuses [data-use="beta"] .idtstat')).startsWith("Expires in 3 days")) throw new Error(`beta's status reads ${await text('#idsuses [data-use="beta"] .idtstat')}`);
  held.more = {};
  await readAgain();
  if (!(await until(async () => (await state("infra-pat")) === "Working"))) throw new Error("the line did not go back to Working");
  if (!(await until(async () => (await text('#idsuses [data-use="beta"] .idtstat')).trim() === "✓"))) throw new Error(`beta's status reads ${await text('#idsuses [data-use="beta"] .idtstat')}`);
});

console.log("\na token's repos");
const ticks = '[data-ticks="work-pat"]';
await check("a token's repos are searched and shown a page at a time", async () => {
  if (!(await until(async () => (await page.locator(`${ticks} [data-tick]`).count()) === 24))) throw new Error(`the first page has ${await page.locator(`${ticks} [data-tick]`).count()} repos`);
  if (await text(`${ticks} .idpg`) !== "Page 1 of 2 · 32 repos") throw new Error(`the pager says ${await text(`${ticks} .idpg`)}`);
  const first = await page.locator(`${ticks} [data-tick]`).evaluateAll(els => els.slice(0, 3).map(e => [e.dataset.tick, e.checked]));
  if (JSON.stringify(first) !== JSON.stringify([["acme/alpha", true], ["acme/beta", true], ["acme/handbook", false]])) throw new Error(`it starts ${JSON.stringify(first)}`);
  if (!(await page.locator(`${ticks} [data-tick="acme/handbook"]`).isDisabled())) throw new Error("a repo the token can only read can be ticked");
  await page.locator(`${ticks} [data-ids="page"][data-to="1"]`).click();
  if (!(await until(async () => (await page.locator(`${ticks} [data-tick]`).count()) === 8))) throw new Error("the second page is not the last eight");
  await page.locator("#idsq-work-pat").fill("web");
  if (!(await until(async () => (await page.locator(`${ticks} [data-tick]`).count()) === 1))) throw new Error("the search did not narrow the repos");
  if (await page.evaluate(() => document.activeElement && document.activeElement.id) !== "idsq-work-pat") throw new Error("typing lost the search field's focus");
});
await check("a tick sends the id, the label and the repos, and no token", async () => {
  posts.length = 0;
  await page.locator(`${ticks} [data-tick="acme/web"]`).check();
  if (!(await until(() => posts.length === 1))) throw new Error("the tick was not sent");
  if (JSON.stringify(posts[0]) !== JSON.stringify({ id: "work-pat", label: "work-pat", repos: ["acme/alpha", "acme/beta", "acme/web"] })) throw new Error(`it sent ${JSON.stringify(posts[0])}`);
  if (!(await until(async () => (await said("work-pat")).startsWith("Ticked acme/web.")))) throw new Error(`it says ${await said("work-pat")}`);
  await page.locator("#idsq-work-pat").fill("");
  if (!(await until(async () => (await page.locator(`${ticks} [data-tick]:checked`).count()) === 3))) throw new Error("the new tick was not read back");
});
await check("the last tick is refused in words and nothing is sent", async () => {
  posts.length = 0;
  const only = page.locator('[data-ticks="infra-pat"] [data-tick="acme/beta"]');
  await only.uncheck().catch(() => {});
  if (!(await until(async () => (await said("infra-pat")).includes("Remove the token instead")))) throw new Error(`it says ${await said("infra-pat")}`);
  if (posts.length) throw new Error(`it sent ${JSON.stringify(posts[0])}`);
  if (!(await only.isChecked())) throw new Error("the tick is drawn as gone");
});

console.log("\nreplace, remove, add");
await check("Replace sends the token alone, says the ticks are kept, and leaves no token on the page", async () => {
  posts.length = 0;
  await page.locator('[data-cred="work-pat"] [data-ids="replace"]').click();
  await page.locator("#idstoken").fill(TYPED);
  if (await page.locator("#idstoken").getAttribute("type") !== "password") throw new Error("the token field shows what is typed");
  await page.locator('[data-ids="replace-go"]').click();
  if (!(await until(() => posts.length === 1))) throw new Error("the token was not sent");
  if (JSON.stringify(posts[0]) !== JSON.stringify({ id: "work-pat", token: TYPED })) throw new Error("it sent more than the id and the token");
  if (!(await until(async () => (await said("work-pat")) === "Replaced. Its ticks are as they were."))) throw new Error(`it says ${await said("work-pat")}`);
  if (await visible("#idstoken")) throw new Error("the token field is still open");
  if (await tokenOnPage()) throw new Error("what was typed is in the page");
  if (await page.locator(`${ticks} [data-tick]:checked`).count() !== 3) throw new Error("the ticks changed");
});
await check("a token an organisation has not authorised says which organisation", async () => {
  posts.length = 0;
  refuse = `This token was not saved: ${SSO}. Paste a fine-grained token with Contents read and write on acme/alpha.`;
  await page.locator('[data-cred="work-pat"] [data-ids="replace"]').click();
  await page.locator("#idstoken").fill(TYPED);
  await page.locator("#idstoken").press("Enter");
  if (!(await until(async () => (await said("work-pat")).startsWith("Authorise this token for acme: ")))) throw new Error(`it says ${await said("work-pat")}`);
  if (!(await said("work-pat")).includes("SAML enforcement")) throw new Error("GitHub's own words are gone");
  if (await page.locator("#idstoken").inputValue() !== TYPED) throw new Error("a refused token has to be typed again");
  if (await tokenOnPage()) throw new Error("what was typed is in the page");
  await page.locator('[data-cred="work-pat"] [data-ids="cancel"]').click();
});
const SSO_URL = "https://github.com/orgs/acme/sso?authorization_request=skein-test-sso-1669";
await check("the address GitHub gives for authorising a token is a link the owner opens, and the page never asks for it", async () => {
  posts.length = 0;
  refuse = `This token was not saved: ${SSO}. Paste a fine-grained token with Contents read and write on acme/alpha.`;
  refuseSso = SSO_URL;
  await page.locator('[data-cred="work-pat"] [data-ids="replace"]').click();
  await page.locator("#idstoken").fill(TYPED);
  await page.locator('[data-ids="replace-go"]').click();
  const link = page.locator('#identities [data-said="work-pat"] a[data-sso]');
  if (!(await until(async () => (await link.count()) === 1))) throw new Error(`no link: it says ${await said("work-pat")}`);
  if (!(await said("work-pat")).startsWith("Authorise this token for acme: GitHub gave the link below for it.")) throw new Error(`it says ${await said("work-pat")}`);
  const drawn = await link.evaluate(a => ({ href: a.getAttribute("href"), target: a.target, rel: a.rel, text: a.textContent }));
  if (drawn.href !== SSO_URL) throw new Error(`the link goes to ${drawn.href}`);
  if (drawn.target !== "_blank" || !/\bnoopener\b/.test(drawn.rel) || !/\bnoreferrer\b/.test(drawn.rel)) throw new Error(`it opens as ${JSON.stringify(drawn)}`);
  if (drawn.text !== "Authorise it for acme on GitHub") throw new Error(`the link reads ${drawn.text}`);
  if (await tokenOnPage()) throw new Error("what was typed is in the page");
  await page.locator('[data-cred="work-pat"] [data-ids="cancel"]').click();

  // One kept from a check skein made on its own: on the token's line, with what to do after.
  held.more = { "infra-pat": { turned_down: SSO.replace("acme/alpha", "acme/beta"), sso_url: SSO_URL, sso_asked: new Date().toISOString() } };
  await readAgain();
  const kept = page.locator('[data-cred="infra-pat"] .idsso a[data-sso]');
  if (!(await until(async () => (await kept.count()) === 1))) throw new Error("the token's own line has no link");
  if (await kept.getAttribute("href") !== SSO_URL) throw new Error(`its link goes to ${await kept.getAttribute("href")}`);
  if (await text('[data-cred="infra-pat"] .idstate') !== "Authorise it for acme") throw new Error(`its state reads ${await text('[data-cred="infra-pat"] .idstate')}`);
  if (!(await until(async () => (await text('[data-cred="infra-pat"] .idsso')).includes("Once it is authorised, this line clears on its own: skein asks GitHub again every twenty minutes")))) throw new Error(`beside it: ${await text('[data-cred="infra-pat"] .idsso')}`);
  await page.waitForTimeout(300);
  if (toGithub.length) throw new Error(`the page asked GitHub itself: ${toGithub.join(", ")}`);
});
await check("an address that is not on github.com is never a link", async () => {
  const elsewhere = "https://github.com.example.net/orgs/acme/sso?authorization_request=x";
  held.more = { "infra-pat": { turned_down: SSO.replace("acme/alpha", "acme/beta"), sso_url: elsewhere, sso_asked: new Date().toISOString() } };
  await readAgain();
  if (!(await until(async () => (await text('[data-cred="infra-pat"] .idsays')).includes("choose Configure SSO beside it")))) throw new Error(`it says ${await text('[data-cred="infra-pat"] .idsays')}`);
  refuse = `This token was not saved: ${SSO}. Paste a fine-grained token with Contents read and write on acme/alpha.`;
  refuseSso = elsewhere;
  await page.locator('[data-cred="work-pat"] [data-ids="replace"]').click();
  await page.locator("#idstoken").fill(TYPED);
  await page.locator('[data-ids="replace-go"]').click();
  if (!(await until(async () => (await said("work-pat")).includes("choose Configure SSO beside it")))) throw new Error(`it says ${await said("work-pat")}`);
  if (await page.locator("#identities a[data-sso]").count()) throw new Error(`a link was drawn to ${await page.locator("#identities a[data-sso]").first().getAttribute("href")}`);
  if ((await page.content()).includes("example.net")) throw new Error("the address is in the page");
  await page.locator('[data-cred="work-pat"] [data-ids="cancel"]').click();
  held.more = {};
  await readAgain();
});
// GitHub's 404 for a repo a fine-grained token may not see, as the server words it. GitHub documents
// no answer of its own for a token waiting on an organisation's approval, only that such a token
// reads public repos alone, so this is what it gets for an organisation's private one.
const HIDDEN = "GitHub rejected it for acme/alpha (404: Not Found)";
await check("a fine-grained token GitHub hides an organisation's repo from says it may be waiting for that organisation's admin", async () => {
  posts.length = 0;
  refuse = `This token was not saved: ${HIDDEN}. Paste a fine-grained token with Contents read and write on acme/alpha.`;
  await page.locator('[data-cred="work-pat"] [data-ids="replace"]').click();
  await page.locator("#idstoken").fill(TYPED);
  await page.locator('[data-ids="replace-go"]').click();
  if (!(await until(async () => (await said("work-pat")).startsWith("Waiting for an acme admin, or not given acme/alpha. GitHub does not show this token acme/alpha.")))) throw new Error(`it says ${await said("work-pat")}`);
  if (!(await said("work-pat")).includes("(404: Not Found)")) throw new Error("GitHub's own words are gone");
  if (await page.locator("#identities a[data-sso]").count()) throw new Error("a link was drawn for a refusal that gave none");
  await page.locator('[data-cred="work-pat"] [data-ids="cancel"]').click();

  // One kept from the tick's check: the token's own line says it, and that skein asks again.
  held.more = { "infra-pat": { turned_down: HIDDEN.replace("acme/alpha", "acme/beta") } };
  await readAgain();
  if (!(await until(async () => (await text('[data-cred="infra-pat"] .idstate')) === "Waiting for an acme admin, or not given acme/beta"))) throw new Error(`its state reads ${await text('[data-cred="infra-pat"] .idstate')}`);
  const says = await text('[data-cred="infra-pat"] .idsays');
  if (!says.includes("GitHub emails you when they decide") || !says.includes("skein asks GitHub about it again on its own")) throw new Error(`it says ${says}`);

  // The identity's own account is never waiting on an organisation: GitHub's words alone.
  held.more = { "infra-pat": { turned_down: "GitHub rejected it for wk/notes (404: Not Found)" } };
  await readAgain();
  if (!(await until(async () => (await text('[data-cred="infra-pat"] .idstate')) === "Refused by GitHub"))) throw new Error(`its own repo reads ${await text('[data-cred="infra-pat"] .idstate')}`);
  held.more = {};
  await readAgain();
});
// SKEIN-2163. The answer names a box that could not be told, laid over the server's own. What would
// make it fail: that box left out of what is said when the removal also leaves a repo with no token.
await check("Remove first lists the boxes that lose push access, and removes only when confirmed", async () => {
  await page.locator('[data-cred="work-pat"] [data-ids="remove"]').click();
  if (!(await until(async () => await visible('[data-form="remove"]')))) throw new Error("Remove showed nothing first");
  if (deletes.length) throw new Error("it was removed before anything was shown");
  if (await text("#idsrmsays") !== "2 boxes would have nothing to push with:") throw new Error(`it says ${await text("#idsrmsays")}`);
  const lose = await page.locator('[data-form="remove"] [data-lose]').evaluateAll(els => els.map(e => e.dataset.lose));
  if (JSON.stringify(lose) !== JSON.stringify(["alpha-main", "alpha-two"])) throw new Error(`it lists ${JSON.stringify(lose)}`);
  if (!(await text('[data-form="remove"]')).includes("acme/beta stays ticked on another token.")) throw new Error("it does not say beta keeps a token");
  if (await text('[data-ids="remove-go"]') !== "Remove it, and 2 boxes stop pushing") throw new Error(`the button reads ${await text('[data-ids="remove-go"]')}`);
  await page.locator('[data-form="remove"] [data-ids="cancel"]').click();
  if (await visible('[data-form="remove"]') || deletes.length) throw new Error("Keep it did not keep it");
  await page.locator('[data-cred="work-pat"] [data-ids="remove"]').click();
  // Armed by the token's name typed exactly, and by nothing else (SKEIN-1944).
  const armed = async () => !(await page.locator('[data-ids="remove-go"]').isDisabled());
  if (await armed()) throw new Error("Remove can be pressed before the token's name is typed");
  if (!(await text('[data-form="remove"] .rptype')).includes("Type work-pat to confirm")) throw new Error(`it asks ${await text('[data-form="remove"] .rptype')}`);
  await page.locator("#idsrmtyped").fill("work-pa");
  if (await armed()) throw new Error("Remove is armed by a name that is not the token's");
  await page.locator('[data-ids="remove-go"]').click({ force: true });
  if (deletes.length) throw new Error("a press with the wrong name was sent");
  await page.locator("#idsrmtyped").fill("work-pat");
  if (!(await armed())) throw new Error("Remove stays disabled with the token's name typed");
  await page.locator('[data-ids="remove-go"]').click();
  if (!(await until(() => deletes.length === 1))) throw new Error("the removal was not sent");
  if (deletes[0].id !== "work-pat" || deletes[0].method !== "DELETE") throw new Error(`it sent ${JSON.stringify(deletes[0])}`);
  if (deletes[0].sent !== JSON.stringify({ name: "work-pat" })) throw new Error(`it sent the body ${deletes[0].sent}`);
  if (deletes[0].status !== 200 || !Array.isArray(JSON.parse(deletes[0].body).problems)) throw new Error(`the server answered ${deletes[0].status} ${deletes[0].body}`);
  if (!(await until(async () => (await said("top")) === `Token removed. alpha now has no token. Each is under Needs attention. Some boxes could not be told:\n${UNTOLD}`))) throw new Error(`it says ${await said("top")}`);
  if (!(await until(async () => (await page.locator("#identities .idcred").count()) === 1))) throw new Error("the removed token is still listed");
  // The details are a Needs attention row, whose button allows alpha on work's other token.
  const bare = '#idsattn [data-attn="repo:alpha"]';
  if (!(await until(async () => await visible(bare)))) throw new Error("alpha is not under Needs attention");
  if ((await text(`${bare} .idattsays`)) !== "No token of work is allowed for it, so its boxes cannot push.") throw new Error(`it says ${await text(`${bare} .idattsays`)}`);
  if ((await text(`${bare} [data-fix="allow"]`)) !== "Allow on infra") throw new Error(`its button reads ${await text(`${bare} [data-fix]`)}`);
});
await check("a token is added under a name with the repos ticked for it", async () => {
  posts.length = 0;
  await page.locator('#identities [data-ids="add"]').click();
  await page.locator('[data-ids="add-go"]').click();
  if (!(await until(async () => (await said("add")).includes("Give the token a name")))) throw new Error(`with nothing typed it says ${await said("add")}`);
  await page.locator("#idslabel").fill("Work PAT 2");
  await page.locator("#idstoken").fill(TYPED);
  await page.locator('[data-ids="add-go"]').click();
  if (!(await until(async () => (await said("add")).includes("Tick at least one")))) throw new Error(`with no repo ticked it says ${await said("add")}`);
  if (await page.locator("#idslabel").inputValue() !== "Work PAT 2" || await page.locator("#idstoken").inputValue() !== TYPED) throw new Error("what was typed was lost when the page said so");
  if (posts.length) throw new Error("it was sent with no repo ticked");
  const offered = await page.locator('[data-form="add"] [data-addrepo]').evaluateAll(els => els.map(e => e.dataset.addrepo));
  if (offered[0] !== "acme/alpha" || offered[1] !== "acme/beta" || !offered.includes("acme/web") || offered.includes("acme/handbook") || offered.length !== 31) throw new Error(`it offers ${JSON.stringify(offered)}`);
  await page.locator('[data-form="add"] [data-addrepo="acme/alpha"]').check();
  await page.locator('[data-ids="add-go"]').click();
  if (!(await until(() => posts.length === 1))) throw new Error("the token was not sent");
  if (JSON.stringify(posts[0]) !== JSON.stringify({ id: "work-pat-2", label: "Work PAT 2", repos: ["acme/alpha"], identity: "work", token: TYPED })) throw new Error("the add did not send the id, the name, the repos, the identity that is open and the token");
  if (!(await until(async () => (await said("add")).startsWith("Added as work-pat-2.")))) throw new Error(`it says ${await said("add")}`);
  if (!(await until(async () => (await page.locator('#identities [data-cred="work-pat-2"]').count()) >= 1))) throw new Error("the new token is not listed");
  if (await tokenOnPage()) throw new Error("what was typed is in the page");
});
await check("an identity no repo uses is given a token for a repo that is typed", async () => {
  posts.length = 0;
  await page.locator('#identities [data-identity="lab"]').click();
  await page.locator('#identities [data-ids="add"]').click();
  if (!(await until(async () => await visible('[data-form="add"] #idsmore')))) throw new Error("it offers no form");
  if (!(await text('[data-form="add"]')).includes("no repo uses lab yet, so type the first")) throw new Error(`it says ${await text('[data-form="add"]')}`);
  await page.locator("#idslabel").fill("Lab");
  await page.locator("#idstoken").fill(TYPED);
  await page.locator("#idsmore").fill("lab/one nonsense");
  await page.locator('[data-ids="add-go"]').click();
  if (!(await until(async () => (await said("add")).startsWith("nonsense is not a repo on GitHub.")))) throw new Error(`with a word that is no repo it says ${await said("add")}`);
  if (posts.length) throw new Error("it was sent with a word that is no repo");
  await page.locator("#idsmore").fill("lab/one, lab/two");
  await page.locator("#idsmore").press("Enter");
  if (!(await until(() => posts.length === 1))) throw new Error("the token was not sent");
  if (JSON.stringify(posts[0]) !== JSON.stringify({ id: "lab", label: "Lab", repos: ["lab/one", "lab/two"], identity: "lab", token: TYPED })) throw new Error("the add did not send the typed repos under the identity that is open");
  if (!(await until(async () => (await page.locator('#identities [data-open="lab"] .idcred[data-cred="lab"]').count()) === 1))) throw new Error("the new token is not listed under lab");
  if (await tokenOnPage()) throw new Error("what was typed is in the page");
});
// SKEIN-2153. What would make this fail: the choice not sent, so the token is stored to push with;
// what was typed lost as the form changes its words; the page saying boxes are being given it.
await check("a token is added for reading only, and the page says no box gets it by that", async () => {
  posts.length = 0;
  await page.locator('#identities [data-ids="add"]').click();
  await page.locator("#idslabel").fill("Lib");
  await page.locator("#idstoken").fill(TYPED);
  await page.locator('[data-form="add"] [data-addreading]').check();
  if (!(await until(async () => (await text('[data-form="add"]')).includes("a token that can push is not stored")))) throw new Error(`it says ${await text('[data-form="add"]')}`);
  await page.locator("#idsmore").fill("acme/lib");
  await page.locator('[data-ids="add-go"]').click();
  if (!(await until(() => posts.length === 1))) throw new Error("the token was not sent");
  if (JSON.stringify(posts[0]) !== JSON.stringify({ id: "lib", label: "Lib", repos: ["acme/lib"], identity: "lab", reads_only: true, token: TYPED })) throw new Error("the add did not send the choice with the token");
  if (!(await until(async () => (await said("add")) === "Added as lib, for reading only. A box gets it once you let it read acme/lib."))) throw new Error(`it says ${await said("add")}`);
});

console.log("\nbeside the list");
await check("Check all now says which repo cannot be pushed to", async () => {
  await page.locator("#idscheck").click();
  if (!(await until(async () => (await said("top")) === "1 repo of 2 failed the push check. It is under Needs attention."))) throw new Error(`it says ${await said("top")}`);
  if (probes !== 1) throw new Error(`the probe was asked ${probes} times`);
  if (!(await text('#idsuses [data-use="beta"] .idtstat')).startsWith("Push check failed")) throw new Error(`beta's status reads ${await text('#idsuses [data-use="beta"] .idtstat')}`);
  const row = await text('#idsattn [data-attn="cred:infra-pat"]');
  if (!row.startsWith("beta") || !row.includes("infra cannot write acme/beta")) throw new Error(`the row reads ${row}`);
});
const picked = async (sel, repo) => page.locator(`#idsuses select[data-${sel}="${repo}"]`).evaluate(e => e.options[e.selectedIndex].text);
await check("each repo says which identity it uses and with what", async () => {
  if (await picked("pickid", "alpha") !== "work" || !(await picked("picktok", "alpha")).startsWith("Work PAT 2 · 1 repo")) throw new Error(`alpha reads ${await picked("pickid", "alpha")} / ${await picked("picktok", "alpha")}`);
  if (!(await picked("picktok", "beta")).startsWith("infra · 1 repo")) throw new Error(`beta reads ${await picked("picktok", "beta")}`);
  if ((await text('#idsuses [data-use="alpha"] .idtstat')).trim() !== "✓") throw new Error(`alpha's status reads ${await text('#idsuses [data-use="alpha"] .idtstat')}`);
});
// SKEIN-1702. What would make this fail: `pairs` not drawn, a pair's Withdraw sending another
// pair or another method, the route removing both pairs or none, or the box's own grant taken with
// it (the page would then be told to drop it, and the server test says the route keeps it).
await check("each standing grant for a pair of repos is listed, and Withdraw ends that one alone", async () => {
  const rows = () => names("#idspairs [data-pair]");
  if (!(await until(async () => (await rows()).length === 2))) throw new Error(`pairs: ${JSON.stringify(await rows())}`);
  const alpha = await text('#idspairs [data-pair="acme/alpha acme/docs"]');
  if (!alpha.includes("Every box of acme/alpha may push to acme/docs") || !alpha.includes("Since ")) throw new Error(`the pair reads ${alpha}`);
  const sent = [];
  const watch = req => { if (req.url().includes("/api/fleet/git-pairs/")) sent.push({ method: req.method(), path: new URL(req.url()).pathname, body: JSON.parse(req.postData() || "null") }); };
  page.on("request", watch);
  await page.locator('#idspairs [data-pair="acme/alpha acme/docs"] [data-ids="withdraw"]').click();
  if (!(await until(() => pairsOnDisk().length === 1))) throw new Error(`on disk: ${JSON.stringify(pairsOnDisk())}`);
  page.off("request", watch);
  const want = { method: "POST", path: "/api/fleet/git-pairs/withdraw", body: { from: "acme/alpha", repo: "acme/docs" } };
  if (JSON.stringify(sent) !== JSON.stringify([want])) throw new Error(`it sent ${JSON.stringify(sent)}`);
  if (pairsOnDisk()[0].from !== "acme/beta") throw new Error(`the wrong pair went: ${JSON.stringify(pairsOnDisk())}`);
  if (!(await until(async () => { const r = await rows(); return r.length === 1 && r[0].includes("acme/beta"); }))) throw new Error(`pairs: ${JSON.stringify(await rows())}`);
  if (!(await said("top")).startsWith("A box of acme/alpha that asks to push to acme/docs is put to you again.")) throw new Error(`it says ${await said("top")}`);
  if (!(await text("#idsgrants")).includes("alpha-main may push to acme/docs")) throw new Error("the box's own grant left the list");
});
await check("ending a box's access names the box and the repo", async () => {
  const g = await text('#idsgrants [data-grant="alpha-main"]');
  if (!g.includes("alpha-main may push to acme/docs") || !/4[78] min left/.test(g)) throw new Error(`the grant reads ${g}`);
  await page.locator('#idsgrants [data-ids="end"]').click();
  if (!(await until(() => grantEnds.length === 1))) throw new Error("nothing was sent");
  if (grantEnds[0] !== "DELETE /api/fleet/git-grants/alpha-main/acme%2Fdocs") throw new Error(`it sent ${grantEnds[0]}`);
  if (!(await until(async () => (await said("top")) === "alpha-main can no longer push to acme/docs."))) throw new Error(`it says ${await said("top")}`);
  if (!(await until(async () => (await text("#idsgrants")).includes("No box has access to another repo from you.")))) throw new Error("the ended grant is still listed");
});
// SKEIN-2153. What would make this fail: a grant for reading only listed, or ended, in the words of
// one to push.
await check("access for reading only is listed and ended as that", async () => {
  held.grants = [{ box: "alpha-main", repo: "acme/lib", granted: "2026-12-10T12:00:00Z", expires: "", reads_only: true, access: "granted" }];
  await page.evaluate(() => loadIds());
  if (!(await until(async () => (await text("#idsgrants")).includes("alpha-main may read, and not push to, acme/lib")))) throw new Error(`it reads ${await text("#idsgrants")}`);
  await page.locator('#idsgrants [data-ids="end"]').click();
  if (!(await until(async () => (await said("top")) === "alpha-main can no longer read acme/lib."))) throw new Error(`it says ${await said("top")}`);
});
console.log("\nmaking and changing identities");
await check("an identity is made from the page, and a name already taken is refused in the server's words", async () => {
  writes.length = 0;
  await page.locator("#idsnew").click();
  await page.locator('[data-ids="new-go"]').click();
  if (!(await until(async () => (await said(":new")).includes("Give the identity a name")))) throw new Error(`with nothing typed it says ${await said(":new")}`);
  await page.locator("#idsname").fill("Client A");
  await page.locator("#idscname").fill("Pat");
  await page.locator("#idscemail").fill("pat");
  await page.locator('[data-ids="new-go"]').click();
  if (!(await until(async () => (await said(":new")) === "pat is not an email address."))) throw new Error(`with no address it says ${await said(":new")}`);
  if (await page.locator("#idsname").inputValue() !== "Client A") throw new Error("what was typed was lost when the page said so");
  if (writes.length) throw new Error(`it was sent anyway: ${JSON.stringify(writes[0])}`);
  await page.locator("#idscemail").fill("pat@a.example");
  await page.locator('[data-ids="new-go"]').click();
  if (!(await until(() => writes.length === 1))) throw new Error("nothing was sent");
  const w = writes[0];
  if (w.method !== "POST" || w.path !== "/api/fleet/identities") throw new Error(`it sent ${w.method} ${w.path}`);
  if (JSON.stringify(w.body) !== JSON.stringify({ name: "Client A", commit_name: "Pat", commit_email: "pat@a.example" })) throw new Error(`it sent ${JSON.stringify(w.body)}`);
  if (w.status !== 200 || JSON.parse(w.text).id !== "client-a") throw new Error(`the server answered ${w.status} ${w.text}`);
  if (!(await until(async () => (await page.locator("#identities .idrow").count()) === 4))) throw new Error("the new identity is not listed");
  if (!(await until(async () => (await page.locator('#identities [data-open="client-a"]').count()) === 1))) throw new Error("the new identity did not open");
  if (!(await said("top")).startsWith("Client A is added.")) throw new Error(`it says ${await said("top")}`);
  if (!(await text('#identities [data-identity="client-a"]')).includes("Pat <pat@a.example>")) throw new Error("its committer is not on its line");
  await page.locator("#idsnew").click();
  await page.locator("#idsname").fill("client a");
  await page.locator("#idsname").press("Enter");
  if (!(await until(async () => (await said(":new")).includes("already have an identity called client a")))) throw new Error(`a second of the same name says ${await said(":new")}`);
  if (writes[1].status !== 400) throw new Error(`the server answered ${writes[1].status}`);
  if (await page.locator("#idsname").inputValue() !== "client a") throw new Error("a refused name has to be typed again");
  if (await page.locator("#identities .idrow").count() !== 4) throw new Error("a refused identity is listed");
  await page.locator('[data-form="new"] [data-ids="cancel"]').click();
});
await check("Edit renames an identity and sends only what changed, and its tokens and repos stay", async () => {
  writes.length = 0;
  await page.locator('#identities [data-identity="work"]').click();
  await until(async () => (await page.locator('#identities [data-open="work"]').count()) === 1);
  const creds = await page.locator('#identities [data-open="work"] .idcred').evaluateAll(els => els.map(e => e.dataset.cred));
  await page.locator('#identities [data-open="work"] [data-ids="edit"]').click();
  if (await page.locator("#idsname").inputValue() !== "work" || await page.locator("#idscname").inputValue() !== "W K" || await page.locator("#idscemail").inputValue() !== "wk@example.com") throw new Error("the form does not start as what the identity has");
  await page.locator('[data-ids="edit-go"]').click();
  if (!(await until(async () => (await said(":edit")) === "Nothing is changed."))) throw new Error(`with nothing changed it says ${await said(":edit")}`);
  if (writes.length) throw new Error("an edit that changes nothing was sent");
  await page.locator("#idsname").fill("Day job");
  await page.locator('[data-ids="edit-go"]').click();
  if (!(await until(() => writes.length === 1))) throw new Error("nothing was sent");
  const w = writes[0];
  if (w.method !== "POST" || w.path !== "/api/fleet/identities/work") throw new Error(`it sent ${w.method} ${w.path}`);
  if (JSON.stringify(w.body) !== JSON.stringify({ name: "Day job" })) throw new Error(`it sent ${JSON.stringify(w.body)}`);
  if (w.status !== 200 || JSON.parse(w.text).id !== "work") throw new Error(`the server answered ${w.status} ${w.text}`);
  if (!(await until(async () => (await said(":edit")).startsWith("Saved. Its repos and tokens are as they were")))) throw new Error(`it says ${await said(":edit")}`);
  if (!(await until(async () => (await text('#identities [data-identity="work"] .idname')) === "Day job"))) throw new Error("the new name is not on its line");
  if (!(await text('#identities [data-identity="work"]')).includes("W K <wk@example.com>")) throw new Error("the committer it was not sent changed");
  const after = await page.locator('#identities [data-open="work"] .idcred').evaluateAll(els => els.map(e => e.dataset.cred));
  if (JSON.stringify(after) !== JSON.stringify(creds) || !creds.length) throw new Error(`its tokens were ${JSON.stringify(creds)} and are ${JSON.stringify(after)}`);
  if (await picked("pickid", "alpha") !== "Day job") throw new Error(`alpha reads ${await picked("pickid", "alpha")}`);
});
await check("the GitHub App is put under another identity only after saying which one it leaves", async () => {
  writes.length = 0;
  await page.locator('#identities [data-open="work"] [data-ids="app"]').click();
  if (!(await until(async () => await visible("#idsappsays")))) throw new Error("nothing was said first");
  const says = await text("#idsappsays");
  if (!says.startsWith("Day job's repos will push through GitHub App 123") || !says.includes("It leaves personal, whose repos then push with their tokens alone.")) throw new Error(`it says ${says}`);
  await page.waitForTimeout(300);
  if (writes.length) throw new Error("the App was moved before anything was pressed");
  await page.locator('[data-ids="app-go"]').click();
  if (!(await until(() => writes.length === 1))) throw new Error("nothing was sent");
  const w = writes[0];
  if (w.method !== "POST" || w.path !== "/api/fleet/identities/work/app" || w.body !== null) throw new Error(`it sent ${w.method} ${w.path} ${JSON.stringify(w.body)}`);
  if (w.status !== 200) throw new Error(`the server answered ${w.status} ${w.text}`);
  if (!(await until(async () => (await said(":app")).startsWith("The GitHub App is under this identity now.")))) throw new Error(`it says ${await said(":app")}`);
  if (!(await until(async () => (await page.locator('#identities [data-open="work"] .idcred[data-cred="app"]').count()) === 1))) throw new Error("the App is not listed under it");
  if (await page.locator('#identities [data-open="work"] [data-ids="app"]').count()) throw new Error("the identity that holds the App is still offered it");
  if ((await text('#identities [data-identity="personal"]')).includes("GitHub App")) throw new Error("personal still lists the App");
});
await check("the Identity menu moves a repo to another identity through the real route, and says so once", async () => {
  writes.length = 0;
  const offered = await page.locator('#idsuses select[data-pickid="alpha"] option').evaluateAll(els => els.map(e => `${e.value}=${e.textContent}`));
  if (JSON.stringify(offered) !== JSON.stringify(["personal=personal — not allowed for alpha", "work=Day job", "lab=lab — not allowed for alpha", "client-a=Client A — not allowed for alpha", "__none=No identity"])) throw new Error(`it offers ${JSON.stringify(offered)}`);
  // An identity with nothing allowed for the repo asks first, and sends nothing until answered.
  await page.locator('#idsuses select[data-pickid="alpha"]').selectOption("client-a");
  const offer = '#idsuses [data-offer="alpha"]';
  if (!(await until(async () => await visible(offer)))) throw new Error("choosing an identity with no token asked nothing");
  if (!(await text(offer)).startsWith("Client A has no token yet. Add one for alpha, then switch.")) throw new Error(`it asks ${await text(offer)}`);
  await page.waitForTimeout(200);
  if (writes.length) throw new Error("it switched before it was answered");
  await page.locator(`${offer} [data-ids="switch"]`).click();
  if (!(await until(() => writes.length === 1))) throw new Error("nothing was sent");
  const w = writes[0];
  if (w.method !== "POST" || w.path !== "/api/repos/alpha/settings") throw new Error(`it sent ${w.method} ${w.path}`);
  if (JSON.stringify(w.body) !== JSON.stringify({ identity: "client-a" })) throw new Error(`it sent ${JSON.stringify(w.body)}`);
  if (w.status !== 200 || JSON.parse(w.text).identity !== "client-a") throw new Error(`the server answered ${w.status} ${w.text}`);
  if (!(await until(async () => (await said("top")) === "alpha now uses Client A. New boxes get it now; running boxes keep committing as before until they restart."))) throw new Error(`it says ${await said("top")}`);
  if (await page.locator('#idsuses [data-use="alpha"] [data-said]:not(:empty)').count()) throw new Error("something was left on alpha's row");
  if (!(await until(async () => await picked("pickid", "alpha") === "Client A — not allowed for alpha"))) throw new Error(`alpha reads ${await picked("pickid", "alpha")}`);
  if (await picked("pickid", "beta") !== "Day job") throw new Error("beta moved too");
  // The notice fades and is gone.
  if (!(await until(async () => (await said("top")) === "", 12000))) throw new Error(`the notice stayed: ${await said("top")}`);
});
// SKEIN-1988. What would make this fail: the problem row drawn with no button, or its button
// switching to the identity the repo has, or doing nothing.
await check("a repo with no token says so and its button fixes it: Switch to the identity that has one", async () => {
  writes.length = 0;
  const stat = '#idsuses [data-use="alpha"] .idtstat';
  if (!(await until(async () => (await text(stat)).startsWith("No token")))) throw new Error(`alpha's status reads ${await text(stat)}`);
  const attn = '#idsattn [data-attn="repo:alpha"]';
  if ((await text(`${attn} .idattsays`)) !== "Client A has no token for it. Day job has one.") throw new Error(`it says ${await text(`${attn} .idattsays`)}`);
  if ((await text(`${stat} [data-fix]`)) !== "Switch to Day job") throw new Error(`the button reads ${await text(`${stat} [data-fix]`)}`);
  await page.locator(`${stat} [data-fix="switch"]`).click();
  if (!(await until(() => writes.length === 1))) throw new Error("nothing was sent");
  if (writes[0].path !== "/api/repos/alpha/settings" || JSON.stringify(writes[0].body) !== JSON.stringify({ identity: "work" })) throw new Error(`it sent ${writes[0].path} ${JSON.stringify(writes[0].body)}`);
  if (!(await until(async () => (await text(stat)).trim() === "✓"))) throw new Error(`alpha's status reads ${await text(stat)}`);
  if (await page.locator(attn).count()) throw new Error("alpha is still under Needs attention");
});
// SKEIN-1986. What would make this fail: the tick said as taking effect, the offer missing, or its
// button switching another repo or to another identity.
await check("ticking a repo on a token of another identity offers to switch the repo there", async () => {
  writes.length = 0;
  posts.length = 0;
  held.more = { lab: { reaches_more: ["acme/beta"] } };
  await page.locator('#identities [data-identity="lab"]').click();
  await readAgain();
  const tick = '[data-ticks="lab"] [data-tick="acme/beta"]';
  if (!(await until(async () => (await page.locator(tick).count()) === 1))) throw new Error("lab's token does not list acme/beta");
  const note = await page.locator(tick).locator("xpath=..").locator(".idnote").innerText();
  if (note !== "beta uses Day job") throw new Error(`its note reads ${note}`);
  await page.locator(tick).check();
  if (!(await until(() => posts.length === 1))) throw new Error("the tick was not sent");
  if (!(await until(async () => (await said("lab")).startsWith("Ticked acme/beta. beta uses Day job, so this tick does nothing until beta switches to lab.")))) throw new Error(`it says ${await said("lab")}`);
  const offer = '#identities [data-said="lab"] [data-ids="switch"]';
  if ((await text(offer)) !== "Switch beta to lab") throw new Error(`the offer reads ${await text(offer)}`);
  await page.locator(offer).click();
  if (!(await until(() => writes.length === 1))) throw new Error("the switch was not sent");
  if (writes[0].path !== "/api/repos/beta/settings" || JSON.stringify(writes[0].body) !== JSON.stringify({ identity: "lab" })) throw new Error(`it sent ${writes[0].path} ${JSON.stringify(writes[0].body)}`);
  if (!(await until(async () => await picked("pickid", "beta") === "lab"))) throw new Error(`beta reads ${await picked("pickid", "beta")}`);
  if (!(await until(async () => (await said("top")).startsWith("beta now uses lab.")))) throw new Error(`it says ${await said("top")}`);
  held.more = {};
});
// The owner's decision of 2026-12-21: a token's ticks are an allow-list. What would make this fail:
// choosing an identity with nothing allowed switching at once, or Allow and switch sending the tick
// without the switch, or to another token or repo.
await check("choosing an identity not allowed for a repo asks to allow it on that identity's token, then switches", async () => {
  writes.length = 0;
  posts.length = 0;
  await page.locator('#idsuses select[data-pickid="alpha"]').selectOption("lab");
  const offer = '#idsuses [data-offer="alpha"]';
  if (!(await until(async () => await visible(offer)))) throw new Error("it asked nothing");
  if (!(await text(offer)).startsWith("lab has no token allowed for alpha. Allow alpha on lab's token Lab?")) throw new Error(`it asks ${await text(offer)}`);
  if (posts.length || writes.length) throw new Error("something was sent before it was answered");
  await page.locator(`${offer} [data-ids="allow"]`).first().click();
  if (!(await until(() => posts.length === 1 && writes.length === 1))) throw new Error(`sent ${posts.length} ticks and ${writes.length} switches`);
  if (JSON.stringify(posts[0]) !== JSON.stringify({ id: "lab", label: "Lab", repos: ["lab/one", "lab/two", "acme/beta", "acme/alpha"] })) throw new Error(`it ticked ${JSON.stringify(posts[0])}`);
  if (writes[0].path !== "/api/repos/alpha/settings" || JSON.stringify(writes[0].body) !== JSON.stringify({ identity: "lab" })) throw new Error(`it sent ${writes[0].path} ${JSON.stringify(writes[0].body)}`);
  if (!(await until(async () => await picked("pickid", "alpha") === "lab"))) throw new Error(`alpha reads ${await picked("pickid", "alpha")}`);
  if (!(await picked("picktok", "alpha")).startsWith("Lab · 4 repos")) throw new Error(`alpha's token reads ${await picked("picktok", "alpha")}`);
});
console.log("\nthe read-only token");
const readPosts = () => writes.filter(w => w.path === "/api/fleet/git-read-token");
await check("the read-only token is stored from its own field through the real route, and what is typed survives a redraw and is never on the page", async () => {
  writes.length = 0;
  if (!(await until(async () => (await text("#idsreadstate")) === "None stored"))) throw new Error(`it reads ${await text("#idsreadstate")}`);
  if (await page.locator('#idsread [data-ids="readforget"]').count()) throw new Error("Forget is offered with nothing stored");
  await page.locator('#idsread [data-ids="read"]').click();
  if (!(await until(async () => await visible("#idsreadtoken")))) throw new Error("no field for the token");
  // Store with nothing typed: an empty token is how the route forgets, so nothing may be sent.
  await page.locator('#idsread [data-ids="read-go"]').click();
  if (!(await until(async () => (await said(":read")).startsWith("Paste the token.")))) throw new Error(`it says ${await said(":read")}`);
  await page.waitForTimeout(300);
  if (readPosts().length) throw new Error(`an empty field sent ${JSON.stringify(readPosts().map(w => w.body))}`);
  await page.locator("#idsreadtoken").fill(READ_TYPED);
  // A redraw while it is typed: the page is chosen again, which reads the identities and draws.
  await readAgain();
  await page.waitForTimeout(300);
  if (await page.locator("#idsreadtoken").inputValue() !== READ_TYPED) throw new Error("the redraw lost what was typed");
  if ((await page.content()).includes(READ_TYPED)) throw new Error("the typed token is in the page's HTML");
  await page.locator('#idsread [data-ids="read-go"]').click();
  if (!(await until(() => readPosts().length === 1))) throw new Error("nothing was sent");
  const w = readPosts()[0];
  if (JSON.stringify(w.body) !== JSON.stringify({ token: READ_TYPED })) throw new Error("it sent something other than the token alone");
  if (w.status !== 204) throw new Error(`the server answered ${w.status} ${w.text}`);
  if (!fs.existsSync(READ_FILE) || fs.readFileSync(READ_FILE, "utf8").trim() !== READ_TYPED) throw new Error("the real route did not keep the token typed");
  if (!realIdentities().some(i => i.id === "personal" && (i.credentials || []).some(c => c.id === "read" && c.reads_only))) throw new Error("the real identities do not list it");
  if (!(await until(async () => (await said(":read")).startsWith("Stored.")))) throw new Error(`it says ${await said(":read")}`);
  if (!(await until(async () => (await text("#idsreadstate")) === "Stored, not checked"))) throw new Error(`it reads ${await text("#idsreadstate")}`);
  if (!(await text("#idsreadline")).startsWith("personal's boxes read with it")) throw new Error(`the line says ${await text("#idsreadline")}`);
  if (await visible("#idsreadtoken")) throw new Error("the field is still open");
  if ((await page.content()).includes(READ_TYPED)) throw new Error("the token is on the page after it was stored");
});
await check("Forget says whose boxes stop reading, and forgets only when confirmed, through the real route", async () => {
  writes.length = 0;
  await page.locator('#idsread [data-ids="readforget"]').click();
  if (!(await until(async () => await visible("#idsreadsays")))) throw new Error("nothing was said first");
  if (!(await text("#idsreadsays")).includes("stop being readable to personal's boxes")) throw new Error(`it says ${await text("#idsreadsays")}`);
  await page.waitForTimeout(300);
  if (readPosts().length) throw new Error("it forgot before anything was confirmed");
  await page.locator('#idsread [data-ids="cancel"]').click();
  await page.waitForTimeout(200);
  if (readPosts().length || !fs.existsSync(READ_FILE)) throw new Error("Keep it forgot the token");
  await page.locator('#idsread [data-ids="readforget"]').click();
  await page.locator('#idsread [data-ids="readforget-go"]').click();
  if (!(await until(() => readPosts().length === 1))) throw new Error("nothing was sent");
  const w = readPosts()[0];
  if (JSON.stringify(w.body) !== JSON.stringify({ token: "" }) || w.status !== 200) throw new Error(`it sent ${JSON.stringify(w.body)} and was answered ${w.status} ${w.text}`);
  if (fs.existsSync(READ_FILE)) throw new Error("the real route kept the token");
  if (realIdentities().some(i => (i.credentials || []).some(c => c.id === "read"))) throw new Error("the real identities still list it");
  if (!(await until(async () => (await said(":read")) === "Forgotten, and taken back from every box."))) throw new Error(`it says ${await said(":read")}`);
  if (!(await until(async () => (await text("#idsreadstate")) === "None stored"))) throw new Error(`it reads ${await text("#idsreadstate")}`);
});
// Last before the reload, which drops what it adds: the repos it lists would be offered by every
// later check that lists what the identity reaches.
await check("a token GitHub has more repos for asks for the next page of that token alone", async () => {
  if (!(await page.locator('#identities [data-open="work"]').count())) await page.locator('#identities [data-identity="work"]').click();
  const infra = '[data-ticks="infra-pat"]';
  const more = `${infra} [data-more="infra-pat"] [data-ids="more"]`;
  if (!(await until(async () => (await page.locator(more).count()) === 1))) throw new Error("infra-pat's list does not offer more");
  if (await page.locator('[data-ticks]:not([data-ticks="infra-pat"]) [data-more]').count()) throw new Error("a token GitHub said nothing more of offers more");
  if (await page.locator(`${infra} [data-tick="acme/far"]`).count()) throw new Error("acme/far is listed before it was asked for");
  await page.locator(more).click();
  if (!(await until(async () => (await page.locator(`${infra} [data-tick="acme/far"]`).count()) === 1))) throw new Error(`acme/far was not listed: asked ${JSON.stringify(morePages)}`);
  if (JSON.stringify(morePages) !== JSON.stringify(["infra-pat 4"])) throw new Error(`it asked ${JSON.stringify(morePages)}`);
  if (await page.locator(`${infra} [data-tick="acme/both"]`).count() !== 1) throw new Error("a repo the App reached too is not offered on the token");
  if (await page.locator('[data-ticks]:not([data-ticks="infra-pat"]) [data-tick="acme/far"]').count()) throw new Error("the page was put under another token");
  if (!(await until(async () => (await page.locator(more).count()) === 0))) throw new Error("it still offers more after GitHub said there is none");
  if (toGithub.length) throw new Error(`the page asked GitHub itself: ${toGithub.join(", ")}`);
});
await check("a reload comes back to the identities, and a repo's name there opens its page", async () => {
  await page.reload({ waitUntil: "domcontentloaded" });
  if (!(await until(async () => (await page.locator("#identities .idrow").count()) === 4))) throw new Error("the identities are not on screen after a reload");
  if (await visible("#cost")) throw new Error("Cost is on screen");
  await page.locator('#idsuses [data-repo="alpha"]').click();
  if (!(await until(async () => await visible("#repopage")))) throw new Error("the repo's name did not open its page");
});

// Broken by: the page not drawing `grants_unread`, and saying no box has write access.
await check("write access skein cannot read is said where it is listed, never as none given", async () => {
  held.grantsUnread = { says: "skein cannot read the write access you gave to boxes (parsing /x/git-grants.json: EOF)", fix: "make that file readable" };
  await page.evaluate(() => go("settings"));
  await readAgain();
  const words = "Skein cannot read the write access you gave to boxes (parsing /x/git-grants.json: EOF). To mend it, make that file readable.";
  if (!(await until(async () => (await text("#idsgrants")) === words))) throw new Error(`it says ${await text("#idsgrants")}`);
  held.grantsUnread = null;
  await readAgain();
  if (!(await until(async () => (await page.locator("#idsgrantsunread").count()) === 0))) throw new Error("it still says it once the file reads again");
});

// Broken by: the page not drawing `pairs_unread`, or keeping the pairs it listed before.
await check("standing grants skein cannot read are said where they are listed", async () => {
  held.pairsUnread = { says: "skein cannot read the standing access you gave (parsing /x/git-pair-grants.json: EOF)", fix: "make that file readable" };
  await page.evaluate(() => go("settings"));
  await readAgain();
  if (!(await until(async () => (await page.locator("#idspairsunread").count()) === 1))) throw new Error("the page does not say it");
  const words = "Skein cannot read the standing access you gave (parsing /x/git-pair-grants.json: EOF). To mend it, make that file readable.";
  if (await text("#idspairsunread") !== words) throw new Error(`it says ${await text("#idspairsunread")}`);
  if (await page.locator("#idspairs").count()) throw new Error("it still lists pairs");
  if (await page.locator("#idsunread").count()) throw new Error("it calls the identities unreadable too");
  held.pairsUnread = null;
  await readAgain();
  if (!(await until(async () => (await page.locator("#idspairsunread").count()) === 0))) throw new Error("it still says it once the file reads again");
  if (!(await page.locator("#idspairs").count())) throw new Error("the pairs did not come back");
});

// Broken by: either page reading `identities: null` as none (repo.js's `RP.ids`, identities.js's
// list), or not drawing `identities_unread`.
await check("identities skein cannot read are said on both pages, and nothing is called gone or missing", async () => {
  held.unread = { says: "skein cannot read your GitHub identities (parsing /x/identities.json: EOF)", fix: "make that file readable" };
  const words = "Skein cannot read your GitHub identities (parsing /x/identities.json: EOF). To mend it, make that file readable.";
  await page.evaluate(() => go("settings"));
  await readAgain();
  if (!(await until(async () => (await page.locator("#idsunread").count()) === 1))) throw new Error("the identities page does not say it");
  if (await text("#idsunread") !== words) throw new Error(`it says ${await text("#idsunread")}`);
  if (await page.locator("#idsnone").count()) throw new Error("it says there is no identity");
  if (!(await page.locator("#idsnew").isDisabled())) throw new Error("it offers to add one");
  const row = '#idsuses [data-use="alpha"]';
  if ((await text(`${row} .idtstat`)).trim() !== "Not known") throw new Error(`alpha's row says ${await text(row)}`);
  if (/gone/i.test(await text("#identities"))) throw new Error("it calls an identity gone");
  await page.locator(`${row} [data-repo="alpha"]`).click();
  if (!(await until(async () => (await page.locator("#rpgidsays").count()) === 1))) throw new Error("the repo's page does not say it");
  if (await text("#rpgidsays") !== words) throw new Error(`the repo's page says ${await text("#rpgidsays")}`);
  if (!/acts as /.test(await text("#rpsub"))) throw new Error(`its header says ${await text("#rpsub")}`);
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-identities-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

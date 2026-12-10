// Settings → GitHub identities at /next (SKEIN-1602), in a real browser against a real `skein-server`.
//
// Real: the repo records (`repos.json`, two repos recorded under the identity `work`) as
// `GET /api/repos` serves them, and `DELETE /api/fleet/git-credentials/<id>`, whose answer the page
// reads. Faked in the BROWSER: the identities and their credentials (`GET /api/fleet/git-grants`),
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
// - `idnExpiry` reading a deadline inside the week as a pass: "the expiry reading is said in the
//   health report's own words".
// - the filter field's typing thrown away: "one identity is open at a time, and the filter narrows
//   the list".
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
// - `idsAdd` sending the label as the id: "a token is added under a name with the repos ticked for it".
// - `idnAddable` offering every repo: "an identity no repo uses says why a token cannot be added to it".
// - `idnProbe` reading every answer as a pass: "Check all now says which repo cannot be pushed to".
// - `idnUses` naming an identity's first token whatever it is ticked for: "each repo says which
//   identity it uses and with what".
// - `idsEndGrant` ending the grant by box alone: "ending a box's access names the box and the repo".
// - `saveView` forgetting the setting: "a reload comes back to the identities, and a repo's name
//   there opens its page".
//
//   node tests/ui/next-identities.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "c".repeat(64);
const TYPED = "typed-in-a-test-and-not-a-token-1602";
const root = freshFixture(fixtureRoot(), "skein-next-identities-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({}));
fs.writeFileSync(path.join(home, "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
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
    SKEIN_REGISTRY: path.join(root, "sandboxes.json"),
    SKEIN_LS_CMD: "echo []",
    SKEIN_SELF: "",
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
  grants: [{ box: "alpha-main", repo: "acme/docs", granted: "2026-12-10T12:00:00Z", expires: new Date(Date.now() + 48 * 60e3 + 20e3).toISOString(), access: "granted" }],
};
const grantsBody = () => ({
  identities: held.identities,
  credentials: held.identities.flatMap(i => i.credentials).filter(c => c.kind !== "app").map(c => ({
    id: c.id, label: held.labels[c.id] || "", kind: c.kind, repos: c.repos, has_token: true, unchecked: "", turned_down: "", cannot_read: "", reaches_more: [], reaches_all: false, problem: "",
  })),
  grants: held.grants,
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
await page.route("**/api/fleet/git-credentials", route => {
  const body = JSON.parse(route.request().postData() || "null");
  posts.push(body);
  if (refuse) { const why = refuse; refuse = ""; return route.fulfill({ status: 400, contentType: "text/plain", body: why }); }
  const work = held.identities[1];
  const c = work.credentials.find(x => x.id === body.id);
  if (c && body.repos && body.repos.length) c.repos = body.repos;
  else if (!c) { work.credentials.push({ id: body.id, kind: "fine_grained", repos: body.repos }); held.labels[body.id] = body.label; }
  route.fulfill({ status: 204, body: "" });
});
const deletes = [];
await page.route("**/api/fleet/git-credentials/*", async route => {
  const id = decodeURIComponent(new URL(route.request().url()).pathname.split("/").pop());
  const real = await route.fetch();
  deletes.push({ id, method: route.request().method(), status: real.status(), body: await real.text() });
  held.identities[1].credentials = held.identities[1].credentials.filter(c => c.id !== id);
  route.fulfill({ response: real });
});
const listed = [];
await page.route("**/api/github/repos*", route => {
  const id = new URL(route.request().url()).searchParams.get("identity");
  listed.push(id);
  if (id !== "work") return route.fulfill(json({ repos: [], notes: [], cut: false }));
  route.fulfill(json({ repos: [
    ...Array.from({ length: 28 }, (_, i) => ({ slug: `acme/r${String(i).padStart(2, "0")}`, visibility: "private", pushed_at: "", push: true, credential: "work-pat", clone_url: "" })),
    { slug: "acme/web", visibility: "private", pushed_at: "", push: true, credential: "work-pat", clone_url: "" },
    { slug: "acme/handbook", visibility: "private", pushed_at: "", push: false, credential: "work-pat", clone_url: "" },
    { slug: "acme/alpha", visibility: "private", pushed_at: "", push: true, credential: "work-pat", clone_url: "" },
  ], notes: [], cut: false }));
});
let probes = 0;
await page.route("**/api/fleet/git-probe", route => {
  probes++;
  route.fulfill(json([{ repo: "alpha", ok: true, detail: "work-pat" }, { repo: "beta", ok: false, detail: "infra cannot write acme/beta — expired, revoked, or scoped to another repository" }]));
});
let healthAsks = 0;      // only this page reads the health report at /next, so it counts the page's own loads
await page.route("**/api/health", route => { healthAsks++; route.fulfill(json({
  token_expiry: { level: "unsatisfied", detail: "work-pat expires in 3 day(s), on 2026-12-13", recipe: "regenerate it" },
})); });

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

await page.goto(`${base}/next?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

console.log("\nthe list");
await check("identities are asked for only when their page is opened", async () => {
  await page.locator("#nav-settings").click();
  if (!(await visible("#cost"))) throw new Error("Settings did not open on Cost");
  await page.waitForTimeout(400);
  if (healthAsks !== 0) throw new Error(`the identities page read ${healthAsks} times with Cost on screen`);
  await page.locator('.setnav [data-setting="identities"]').click();
  if (!(await until(async () => (await page.locator("#identities .idrow").count()) === 3))) throw new Error("the three identities were not listed");
  if (await visible("#cost")) throw new Error("Cost is still on screen");
  if (!(await until(() => grantsAsks >= 1 && healthAsks === 1, 3000))) throw new Error(`opening it asked for the identities ${grantsAsks} times and the expiry ${healthAsks}`);
  const rows = await names("#identities .idrow");
  if (!rows[0].includes("Me <me@example.org>") || !rows[0].includes("GitHub App") || !rows[0].includes("No repo uses it yet")) throw new Error(`personal reads ${rows[0]}`);
  if (!rows[1].includes("2 tokens") || !rows[1].includes("2 repos use it") || !rows[1].includes("Working")) throw new Error(`work reads ${rows[1]}`);
  if (!rows[2].includes("Nothing stored")) throw new Error(`lab reads ${rows[2]}`);
  if (!(await text("#idssub")).startsWith("3 identities.")) throw new Error(`the heading says ${await text("#idssub")}`);
});
await check("the expiry reading is said in the health report's own words", async () => {
  if (!(await until(async () => await visible("#idsexpiry")))) throw new Error("no expiry line");
  const t = await text("#idsexpiry");
  if (!t.startsWith("Work-pat expires in 3 day(s), on 2026-12-13.")) throw new Error(`it says ${t}`);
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
  await page.locator("#idsfilter").fill("");
  await page.locator('#identities [data-identity="work"]').click();
  await until(async () => (await page.locator('#identities .idcred').count()) === 2);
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
  await page.locator('[data-ids="remove-go"]').click();
  if (!(await until(() => deletes.length === 1))) throw new Error("the removal was not sent");
  if (deletes[0].id !== "work-pat" || deletes[0].method !== "DELETE") throw new Error(`it sent ${JSON.stringify(deletes[0])}`);
  if (deletes[0].status !== 200 || !Array.isArray(JSON.parse(deletes[0].body).problems)) throw new Error(`the server answered ${deletes[0].status} ${deletes[0].body}`);
  if (!(await until(async () => (await said("top")) === "The token work-pat is removed and taken back from every box."))) throw new Error(`it says ${await said("top")}`);
  if (!(await until(async () => (await page.locator("#identities .idcred").count()) === 1))) throw new Error("the removed token is still listed");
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
  if (JSON.stringify(offered) !== JSON.stringify(["acme/alpha", "acme/beta"])) throw new Error(`it offers ${JSON.stringify(offered)}`);
  await page.locator('[data-form="add"] [data-addrepo="acme/alpha"]').check();
  await page.locator('[data-ids="add-go"]').click();
  if (!(await until(() => posts.length === 1))) throw new Error("the token was not sent");
  if (JSON.stringify(posts[0]) !== JSON.stringify({ id: "work-pat-2", label: "Work PAT 2", repos: ["acme/alpha"], token: TYPED })) throw new Error("the add did not send the id, the name, the repos and the token");
  if (!(await until(async () => (await said("add")).startsWith("Added as work-pat-2.")))) throw new Error(`it says ${await said("add")}`);
  if (!(await until(async () => (await page.locator('#identities [data-cred="work-pat-2"]').count()) >= 1))) throw new Error("the new token is not listed");
  if (await tokenOnPage()) throw new Error("what was typed is in the page");
});
await check("an identity no repo uses says why a token cannot be added to it", async () => {
  await page.locator('#identities [data-identity="lab"]').click();
  await page.locator('#identities [data-ids="add"]').click();
  if (!(await until(async () => await visible("#idsaddnone")))) throw new Error("it offers a form");
  if (!(await text("#idsaddnone")).startsWith("No repo uses lab yet")) throw new Error(`it says ${await text("#idsaddnone")}`);
  if (await page.locator('[data-form="add"] input').count()) throw new Error("it still takes a token");
});

console.log("\nbeside the list");
await check("Check all now says which repo cannot be pushed to", async () => {
  await page.locator("#idscheck").click();
  if (!(await until(async () => await visible("#idsprobe")))) throw new Error("nothing was said");
  if (probes !== 1) throw new Error(`the probe was asked ${probes} times`);
  const t = await text("#idsprobe");
  if (!t.includes("1 repo of 2 cannot be pushed to just now:") || !t.includes("beta: infra cannot write acme/beta")) throw new Error(`it says ${t}`);
});
await check("each repo says which identity it uses and with what", async () => {
  const alpha = await text('#idsuses [data-use="alpha"]');
  if (!alpha.includes("work · work-pat-2") || !alpha.includes("With the token ticked for it.")) throw new Error(`alpha reads ${alpha}`);
  const beta = await text('#idsuses [data-use="beta"]');
  if (!beta.includes("work · infra-pat")) throw new Error(`beta reads ${beta}`);
});
await check("ending a box's access names the box and the repo", async () => {
  const g = await text('#idsgrants [data-grant="alpha-main"]');
  if (!g.includes("alpha-main may push to acme/docs") || !/4[78] min left/.test(g)) throw new Error(`the grant reads ${g}`);
  await page.locator('#idsgrants [data-ids="end"]').click();
  if (!(await until(() => grantEnds.length === 1))) throw new Error("nothing was sent");
  if (grantEnds[0] !== "DELETE /api/fleet/git-grants/alpha-main/acme%2Fdocs") throw new Error(`it sent ${grantEnds[0]}`);
  if (!(await until(async () => (await said("top")) === "alpha-main can no longer push to acme/docs."))) throw new Error(`it says ${await said("top")}`);
  if (!(await until(async () => (await text("#idsgrants")).includes("No box has write access to another repo.")))) throw new Error("the ended grant is still listed");
});
await check("a reload comes back to the identities, and a repo's name there opens its page", async () => {
  await page.reload({ waitUntil: "domcontentloaded" });
  if (!(await until(async () => (await page.locator("#identities .idrow").count()) === 3))) throw new Error("the identities are not on screen after a reload");
  if (await visible("#cost")) throw new Error("Cost is on screen");
  await page.locator('#idsuses [data-repo="alpha"]').click();
  if (!(await until(async () => await visible("#repopage")))) throw new Error("the repo's name did not open its page");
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
await browser.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

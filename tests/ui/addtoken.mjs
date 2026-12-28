// Adding a private repository from /next's add dialog with a token skein already holds, and
// storing a token on /next's GitHub identities page, against the real server (SKEIN-1231,
// SKEIN-1599, SKEIN-1239, SKEIN-1338).
//
// The owner's report that bought this: adding a private repo from the cockpit failed every time,
// because the clone went out with no credential. At /next a token is entered once, on an identity,
// and the add dialog lists what that identity's tokens reach and reuses the one that reached the
// repo picked, by id. Here the whole path runs for real — the page, `GET /api/github/repos`, the
// add route, `repos::add_repo_with_token`, real git — against a private repository that refuses
// anyone without the right token, so what is checked is what a person sees. Only the first box's
// create and its act are answered in the browser: what they do is next-repo.mjs's.
//
// **Nothing here reaches GitHub, and no token here is a credential.** The repositories are named
// `https://github.com/acme/…`, because skein offers a token only to a remote it can key to a GitHub
// repository, and a git config given to the server (`GIT_CONFIG_GLOBAL`, `insteadOf`) sends those
// URLs to a dumb-HTTP host on loopback that answers 401 without `LET_IN`. GitHub's API is a stub on
// loopback (`SKEIN_GITHUB_API`). Every token starts `skein-test-`.
//
// And the rule the item is strictest about: **no response, page or log carries a token's bytes.**
// Every `/api/` response the page receives is kept and searched, and so are the page and the
// server's own output.
//
// What the old page's dialog had and /next has not, by the owner's design (A1, "no questions at add
// time"): a token pasted into the add dialog, and its refusal's words; choosing, in the dialog, to
// share another repo's token, with its cost said there; a repo card's own token row, its "use for
// this repo alone" and its share picker. A token belongs to an identity at /next, so those are the
// identities page's ticks and its Replace token, which next-identities.mjs drives.
//
//   node tests/ui/addtoken.mjs
import { chromium } from "playwright";
import { execFileSync } from "node:child_process";
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "t".repeat(64);
// The one token the private host lets in, and the token `me` holds for `acme/first`.
const LET_IN = "skein-test-private-token";
// A token GitHub turns down.
const WRONG = "skein-test-token-for-another-repo";
// A token saved while the stub GitHub answers nothing but 503.
const UNASKED = "skein-test-saved-while-github-was-down";
// A token that pushes and cannot read check runs or Actions (SKEIN-1338).
const NO_CHECKS = "skein-test-token-that-cannot-read-checks";
// A token GitHub lets push to another of acme's repositories too — one made for "All repositories".
const REACHES = "skein-test-token-for-all-of-acme";

function git(cwd, ...args) {
  return execFileSync("git", args, {
    cwd,
    env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@e", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@e" },
    stdio: ["ignore", "pipe", "pipe"],
  }).toString();
}

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "ui-addtoken");
  const home = path.join(root, "home");
  const fleet = path.join(root, "fleet");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(fleet, { recursive: true });
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "example" }));
  fs.writeFileSync(path.join(home, "repos.json"), "[]");
  // The identity `me`, holding one stored token, ticked for `acme/first`: the token the add
  // dialog lists acme's other repositories with, and reuses for the one picked.
  fs.writeFileSync(path.join(home, "identities.json"), JSON.stringify({
    identities: [{ id: "me", name: "Personal", credentials: [
      { id: "acme-first", label: "acme/first", kind: "fine_grained", repos: ["acme/first"] },
    ] }],
  }));
  fs.mkdirSync(path.join(home, "private", "github-pats"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "github-pats", "acme-first"), LET_IN, { mode: 0o600 });
  // One upstream, served as every `acme/<name>.git`.
  const work = path.join(root, "upstream-work");
  fs.mkdirSync(work);
  git(work, "init", "-q", "-b", "main");
  fs.writeFileSync(path.join(work, "README.md"), "private\n");
  git(work, "add", "-A");
  git(work, "commit", "-q", "-m", "one");
  const bare = path.join(root, "upstream.git");
  git(root, "clone", "-q", "--bare", work, bare);
  git(bare, "update-server-info");
  // A `gh` that has no login, first on $PATH: the fourth credential source `harness/server.mjs`
  // names, closed so that a machine where somebody ran `gh auth login` cannot answer for the page.
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  writeExecutable(path.join(bin, "gh"), "#!/bin/sh\nexit 1\n");
  return { root, home, fleet, bare, bin };
}

// A private GitHub repository on loopback. Every request without `LET_IN` is a 401 with a Basic
// challenge, which is what makes git ask its credential helper — skein's own.
function startPrivateHost(fx) {
  const want = "Basic " + Buffer.from(`x-access-token:${LET_IN}`).toString("base64");
  const served = new Set();
  const server = http.createServer((req, res) => {
    if (req.headers.authorization !== want) {
      res.writeHead(401, { "WWW-Authenticate": 'Basic realm="x"' });
      return res.end();
    }
    const m = /^\/(?:acme|beta)\/([a-z0-9-]+)\.git\/(.*)$/.exec(decodeURIComponent(req.url.split("?")[0]));
    const file = m && path.resolve(fx.bare, m[2]);
    if (!m || !file.startsWith(path.resolve(fx.bare) + path.sep)) { res.writeHead(404); return res.end(); }
    fs.readFile(file, (err, body) => {
      if (err) { res.writeHead(404); return res.end(); }
      served.add(m[1]);
      res.writeHead(200, { "content-type": "application/octet-stream", "content-length": body.length });
      res.end(body);
    });
  });
  return new Promise(ok => server.listen(0, "127.0.0.1", () => ok({ server, port: server.address().port, served })));
}

// GitHub's API: `GET /user/repos`, which lists what the token reaches (with `listPush`), and
// `GET /repos/{slug}` and git's push endpoint — which `$SKEIN_GITHUB_API` sends here too — for the
// push check the add and a token's save make. `push` is what the test says it is; a token in `refuse` gets GitHub's 401, and `down` answers every request 503.
// With `noChecks`, the check-runs and Actions reads a saved token is asked about answer 403. With
// `siblings`, acme lists another repository, and git's push endpoint lets `REACHES` push to it and
// turns every other credential away.
function startGitHubApi() {
  const state = { push: false, listPush: true, asked: [], refuse: new Set(), down: false, noChecks: false, siblings: false };
  const reaches = "Basic " + Buffer.from(`x-access-token:${REACHES}`).toString("base64");
  const server = http.createServer((req, res) => {
    state.asked.push(req.url);
    const auth = req.headers.authorization || "";
    if (req.url.includes(".git/info/refs")) {
      const elsewhere = req.url.startsWith("/acme/elsewhere.git/");
      res.writeHead((elsewhere ? state.siblings && auth === reaches : state.push) ? 200 : 403);
      return res.end();
    }
    const [code, answer] = state.down ? [503, { message: "Service Unavailable" }]
      : req.url.startsWith("/user/repos")
        ? [200, ["acme/first", "acme/second", "beta/second"].map(slug => ({ full_name: slug, private: true, visibility: "private",
          pushed_at: "", clone_url: `https://github.com/${slug}.git`, permissions: { push: state.listPush } }))]
      : req.url === "/user" ? [200, { login: "me-on-github" }]
      : state.siblings && req.url.startsWith("/orgs/acme/repos")
        ? [200, [{ full_name: "acme/second" }, { full_name: "acme/elsewhere" }]]
      : [...state.refuse].some(t => auth.includes(t)) ? [401, { message: "Bad credentials" }]
      : state.noChecks && /\/(check-runs|actions\/runs)(\?|$)/.test(req.url)
        ? [403, { message: "Resource not accessible by personal access token" }]
      : [200, { permissions: { push: state.push }, default_branch: "main" }];
    const body = JSON.stringify(answer);
    res.writeHead(code, { "content-type": "application/json", "content-length": Buffer.byteLength(body) });
    res.end(body);
  });
  return new Promise(ok => server.listen(0, "127.0.0.1", () => ok({ server, url: `http://127.0.0.1:${server.address().port}`, state })));
}

const fx = makeFixture();
const host = await startPrivateHost(fx);
const api = await startGitHubApi();
const gitconfig = path.join(fx.root, "gitconfig");
fs.writeFileSync(gitconfig, `[url "http://127.0.0.1:${host.port}/"]\n\tinsteadOf = https://github.com/\n`);

const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: fx.fleet,
    SKEIN_GITHUB_API: api.url,
    GH_TOKEN: "",
    PATH: `${fx.bin}:${process.env.PATH}`,
    GIT_CONFIG_GLOBAL: gitconfig,
    GIT_CONFIG_NOSYSTEM: "1",
    NO_PROXY: "127.0.0.1", no_proxy: "127.0.0.1",
    http_proxy: "", https_proxy: "", HTTP_PROXY: "", HTTPS_PROXY: "", ALL_PROXY: "", all_proxy: "",
  },
});

const base = `http://127.0.0.1:${door.port}`;
const auth = { Authorization: `Bearer ${API_TOKEN}` };
const getJson = async p => (await fetch(`${base}${p}`, { headers: auth })).json();
const repoIds = async () => (await getJson("/api/repos")).map(r => r.id).sort();
// Every stored token, by identity, as the server serves them.
const creds = async () => ((await getJson("/api/fleet/git-grants")).identities || [])
  .flatMap(i => (i.credentials || []).map(c => ({ id: c.id, repos: c.repos })));
const tokenFile = id => fs.readFileSync(path.join(fx.home, "private", "github-pats", id), "utf8").trim();

const { value: check, report } = ledger();
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
page.setDefaultTimeout(6000);
const { errors, sayBlips } = erring(page, { say: (kind, text) => `${kind}: ${text}` });
// Every `/api/` answer the page gets, whole, for the check at the end.
const answers = [];
page.on("response", async r => {
  if (!r.url().includes("/api/")) return;
  try { answers.push(`${r.url()}\n${await r.text()}`); } catch { /* a stream the page abandoned */ }
});
// The first box's create and its act, answered here: a box cannot start in this fixture.
const json = (body, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });
await page.route("**/api/repos/*/box-name", route => {
  const id = new URL(route.request().url()).pathname.split("/")[3];
  route.fulfill(json({ name: "quiet-lynx", box: `${id}-quiet-lynx` }));
});
const boxCreates = [];
await page.route("**/api/boxes/*/create", route => {
  boxCreates.push(decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]));
  route.fulfill(json({ id: "act-1", state: "running", output: "", started_at: "" }, 202));
});
await page.route("**/api/acts/*", route => route.fulfill(json({ id: "act-1", state: "ended", code: 0, output: "ready", started_at: "" })));
const adds = [];
page.on("request", r => { if (r.method() === "POST" && new URL(r.url()).pathname === "/api/repos") adds.push(JSON.parse(r.postData() || "null")); });

const until = async (f, ms = 20000) => {
  for (let t = 0; t < ms; t += 200) { if (await f().catch(() => false)) return true; await page.waitForTimeout(200); }
  return !!(await f().catch(() => false));
};
const text = async sel => ((await page.locator(sel).first().innerText().catch(() => "")) || "").replace(/\s+/g, " ").trim();
const step = key => text(`#addrepo [data-step="${key}"]`);
const failedAt = key => page.locator(`#addrepo .arstep.failed[data-step="${key}"]`).count();
const dialogOpen = async () => (await page.locator("#addrepo .rpcard").count()) > 0;

try {
  await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await until(async () => (await page.locator("#addrepobtn").count()) > 0);

  // --- the add dialog lists what the identity's token reaches -----------------------------------
  await page.locator("#addrepobtn").click();
  // **What would make this fail:** `loadArListing` not asking the server for the identity's
  // listing, or the server not asking GitHub with the token it holds.
  check("the dialog lists the private repos the identity's stored token reaches, as GitHub answered",
    await until(async () => (await page.locator('#addrepo [data-slug="acme/second"]').count()) === 1)
      && api.state.asked.some(u => u.startsWith("/user/repos")), true);
  await page.locator('#addrepo [data-slug="acme/second"]').click();

  // GitHub lists it as pushable, and answers the add's own check that it is not: the token was
  // narrowed on GitHub between the two.
  api.state.push = false;
  await page.locator("#argo").click();
  await until(async () => (await failedAt("clone")) === 1);
  // **What would make this fail:** the add taking the stored token without
  // `gitgate::shareable_token`'s check, or repo-add.js drawing a refusal as its status text.
  check("a token GitHub says cannot push to the picked repo is refused on the step, in the server's words",
    (await step("clone")).includes("the token acme/first uses cannot push to acme/second: it can read acme/second but not push to it. Nothing was saved. Add acme/second to that token's repositories on GitHub, or give one of your identities a fine-grained token that covers acme/second, with Contents read and write, under Settings → GitHub identities, and add it again"),
    true);
  check("and nothing was cloned, registered or ticked",
    { cloned: host.served.has("second"), repos: await repoIds(), first: (await creds()).find(c => c.id === "acme-first").repos },
    { cloned: false, repos: [], first: ["acme/first"] });
  check("what was sent is the identity and the token reused by id, never a token's bytes",
    adds.at(-1), { source: "https://github.com/acme/second.git", identity: "me", credential: "acme-first" });
  check("the check went to GitHub, for the picked repo", api.state.asked.includes("/repos/acme/second"), true);

  // **What would make this fail:** the clone going out without the reused token — it is then
  // refused by the private host, as it was for the owner.
  api.state.push = true;
  check("the button carries on from the step that failed", await text("#argo"), "Carry on");
  await page.locator("#argo").click();
  await until(async () => !(await dialogOpen()));
  check("with push access, carrying on adds it, cloned through the stored token, and makes its first box",
    { open: await dialogOpen(), repos: await repoIds(), cloned: host.served.has("second"), boxes: boxCreates },
    { open: false, repos: ["second"], cloned: true, boxes: ["second-quiet-lynx"] });
  check("the one stored token is ticked for it too, not copied",
    { first: (await creds()).find(c => c.id === "acme-first").repos, files: fs.readdirSync(path.join(fx.home, "private", "github-pats")).sort() },
    { first: ["acme/first", "acme/second"], files: ["acme-first"] });

  // --- another repo with the same name on GitHub (SKEIN-2185) ----------------------------------------
  // **What would make this fail:** the dialog letting the press go to a refusal, `Name in skein` not
  // sent as the add's `id`, or a name that is taken not refused beside its field.
  await page.locator("#addrepobtn").click();
  await until(async () => (await page.locator('#addrepo [data-slug="beta/second"]').count()) === 1);
  await page.locator('#addrepo [data-slug="beta/second"]').click();
  check("a repo whose name is taken here is refused in place, before the press",
    { said: await text("#arcalledprob"), shows: await page.locator("#arcalled").getAttribute("placeholder"), off: await page.locator("#argo").isDisabled() },
    { said: "second is already acme/second in skein. Give this one another name under Name in skein, such as beta-second.", shows: "second", off: true });
  await page.locator("#arcalled").fill("../x");
  check("and so is a name skein does not take", { said: (await text("#arcalledprob")).startsWith("A repo's name is letters"), off: await page.locator("#argo").isDisabled() },
    { said: true, off: true });
  await page.locator("#arcalled").fill("beta-second");
  await page.locator("#argo").click();
  await until(async () => !(await dialogOpen()));
  check("with a name of its own it is added beside the first, and its first box is named after it",
    { repos: await repoIds(), sent: adds.at(-1).id, boxes: boxCreates.at(-1), source: (await getJson("/api/repos")).find(r => r.id === "beta-second")?.source },
    { repos: ["beta-second", "second"], sent: "beta-second", boxes: "beta-second-quiet-lynx", source: "https://github.com/beta/second.git" });

  // --- a pasted URL that no stored token reaches -------------------------------------------------
  // **What would make this fail:** an add of a URL no stored token covers being registered with
  // nothing to clone it, or its failure not said on the step.
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="paste"]').click();
  await page.locator("#arpaste").fill("https://github.com/acme/private.git");
  await page.locator("#argo").click();
  await until(async () => (await failedAt("clone")) === 1);
  // The way out is named where it is, since /next's dialog takes no token (SKEIN-1768): **what
  // would make this fail** is the sentence sending the person to a token field, or anywhere but
  // the identities page.
  const nextStep = "skein has no token that reaches acme/private, which is how GitHub answers for a private "
    + "repository. Give one of your identities a fine-grained token that covers acme/private, with Contents "
    + "read and write, under Settings → GitHub identities, and add it again.";
  check("a pasted private repo no stored token reaches is refused on the step, saying so, and nothing is kept",
    { failed: await failedAt("clone"), said: (await step("clone")).includes(nextStep) || await step("clone"),
      cloned: host.served.has("private"), repos: await repoIds() },
    { failed: 1, said: true, cloned: false, repos: ["beta-second", "second"] });
  await page.keyboard.press("Escape");

  // --- the identities page asks GitHub before it stores a token (SKEIN-1239, SKEIN-1338) ---------
  await page.locator("#nav-settings").click();
  await page.locator('.setnav [data-setting="identities"]').click();
  await until(async () => (await page.locator('#identities [data-identity="me"]').count()) === 1);
  await page.locator('#identities [data-identity="me"]').click();
  const cred = '#identities [data-cred="acme-first"]';
  const credText = () => text(cred);
  const replace = async token => {
    await page.locator(`${cred} [data-ids="replace"]`).click();
    await page.locator("#idstoken").fill(token);
    await page.locator('[data-ids="replace-go"]').click();
  };
  const said = () => text('#identities [data-said="acme-first"]');

  api.state.refuse.add(WRONG);
  await replace(WRONG);
  await until(async () => (await said()).includes("not saved") || (await said()).includes("Not saved"));
  // **What would make this fail:** the credentials route storing without asking GitHub
  // (`api_git_credential` replacing without `replace_token_checked`), or `idsReplace` not drawing
  // the refusal.
  check("a token GitHub turns down is refused on the page, naming each repo and what GitHub said",
    (await said()).startsWith("This token was not saved: GitHub rejected it for acme/first (401: Bad credentials); GitHub rejected it for acme/second (401: Bad credentials); GitHub rejected it for beta/second (401: Bad credentials)."),
    true);
  check("and the token before it is still the one stored", tokenFile("acme-first"), LET_IN);
  api.state.refuse.clear();

  api.state.down = true;
  await replace(UNASKED);
  await until(async () => (await credText()).includes("Not checked yet"));
  // **What would make this fail:** a 503 read as GitHub turning the token down (nothing saved), or
  // `unchecked` not served by `/api/fleet/git-grants` or not drawn by `idnRows`.
  check("a token saved while GitHub is out of reach is stored, and its line says it has not been checked",
    { line: (await credText()).includes("GitHub could not be asked about it when it was saved ("), stored: tokenFile("acme-first") },
    { line: true, stored: UNASKED });
  api.state.down = false;

  api.state.noChecks = true;
  await replace(NO_CHECKS);
  await until(async () => (await credText()).includes("cannot read CI"));
  // **What would make this fail:** the save not asking about check runs and Actions,
  // `cannot_read` not served by `/api/fleet/git-grants`, or not drawn by `idnRows`.
  check("a token that cannot read check results is stored, and its line says its boxes cannot see CI",
    { line: (await credText()).includes("It pushes, and its boxes cannot see whether CI passed"), stored: tokenFile("acme-first") },
    { line: true, stored: NO_CHECKS });
  api.state.noChecks = false;

  api.state.siblings = true;
  await replace(REACHES);
  await until(async () => (await credText()).includes("It can also reach"));
  // **What would make this fail:** the save not asking what else the token reaches
  // (`reach_beyond`), or `reaches_more` not served by `/api/fleet/git-grants` or not drawn.
  check("a token that can push to a repo it is not ticked for is stored, and its line says so",
    { line: (await credText()).includes("It can also reach 1 other repo; not allowed for it here."), stored: tokenFile("acme-first") },
    { line: true, stored: REACHES });
  check("asked through git's push endpoint, not the API's permissions",
    api.state.asked.some(u => u === "/acme/elsewhere.git/info/refs?service=git-receive-pack"), true);
  api.state.siblings = false;

  // --- no token bytes anywhere a person or a log can read them -------------------------------------
  // **What would make this fail:** a route echoing its request, an error carrying git's command line
  // with a token in a URL, or a page drawing a stored token back.
  const leaks = where => [LET_IN, WRONG, UNASKED, NO_CHECKS, REACHES].filter(t => where.includes(t));
  check("no /api/ response carried a token", { answers: answers.length > 10, leaked: leaks(answers.join("\n")) },
    { answers: true, leaked: [] });
  check("nor does the page", leaks(await page.content()), []);
  check("nor the server's log", leaks(log()), []);

  sayBlips();
  check("the dialog and the identities page raised no page errors", errors, []);
} catch (e) {
  check("the suite could run at all", String((e && e.message) || e), "it ran");
}

await closeBrowser(browser);
host.server.close();
api.server.close();
const failed = report();
if (failed.length) console.log(`\nserver log:\n${log()}`);
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 });
process.exit(failed.length || leftRunning.length ? 1 : 0);

// A repo's page and the add-a-repo dialog at /next (SKEIN-1604, SKEIN-1603), in a real browser
// against a real `skein-server`.
//
// Real: the repo records (`repos.json`, two repos, `alpha` on GitHub), the box `alpha-main` placed as
// in next-box.mjs so the server's own box list has it, and `DELETE /api/repos/:id`, whose refusal and
// removal are asserted against the server itself. Faked in the BROWSER: the box list the page draws
// (so it can hold a stopped box and another repo's box, which this fixture cannot run), each box's
// unpushed answer (it lives inside a box), the settings write, the identities, GitHub's listing and
// the create, the add, the box create and its act. The shapes faked are the ones the Rust tests and
// routes pin (`api_unpushed`, `gitgate::Listing`, `gitgate::Created`, `api_add_repo`, `act::Look`).
// The add of a repo that lives only on this machine is NOT faked: its `POST /api/repos` and each
// `POST /api/repo-folders/<ticket>` reach the server, and the master copy it makes is read with git.
// What is under test is what the PAGE asks, in what order, and what it shows. The checks at the end
// that drive such a repo against the real route — its master copy's guards, the same name refused,
// a one-time copy the server records, and two adds in a row — came from addlocal.mjs, which drove
// the current cockpit's dialog (SKEIN-1674, SKEIN-1696).
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - rail.js's name click removed: "the repo's name in the rail opens its page".
// - `repoBoxRows` without its `repo` filter: "the page lists only the repo's own boxes, running
//   first, each with what it has not pushed".
// - `repoStillOld` listing stopped boxes too: "changing the kinds saves them alone and offers a
//   restart for each running box still on the old caches".
// - repo.js's `saveRepoCiBuilds` sending one field without the other: "its CI build folders and their
//   size cap are saved to the server, each keeping the other"; its "saving…" drawn inside the
//   change event: the same (the cap typed after a Tab lands in the folders); its refusal
//   not drawn: "a folder or size the server refuses is said by its field, and stays typed".
// - repo.js's `saveRepoSetting` drawing its "saving…" inside the change event: "Tab out of a changed
//   setting lands on the next control, and Shift+Tab on the one before" (the focus is on the body).
// - `repoRemoveArmed` arming on any text: "Remove is armed only by the repo's name typed".
// - repo.js's `rewriteKeepingFocus` as a plain `el.innerHTML = html`: "the name being typed
//   survives the page redrawing under it".
// - repo.js sending `{}` as the DELETE body: "Remove sends the typed name and the server removes the
//   repo and its box" (the server's 400 is then the page's message).
// - repo.js saying the removal's warnings in `alert(...)` again: "what a removal left behind is
//   said in the page, where it stays until it is closed, and not in a browser dialog".
// - `addRepoRows` forgetting "Already added": "the dialog lists what the identity reaches, marks
//   what skein has, and filters as you type".
// - repo.css without the row's own lines under 720 px: "at 390 px each repo in the list is told by
//   its whole name" (the fixed columns left the name no width).
// - `addRepoBody` sending the App's id: "adding a picked repo sends its identity, and no credential
//   for one the App reached".
// - repo-add.js clearing `AR.made` on a failed clone: "a failed clone says why, and carrying on does
//   not make the repository twice".
// - `addRepoFolderFiles` keeping what is under a .git: "a folder's files go to skein a file at a
//   time, without its .git, and the repo is made from them".
// - `FolderUpload::finish` (src/repos/staging.rs) giving every file 0644: "a script in the folder
//   is executable in the repo's first commit, and the dialog says which files are".
// - `addRepoFolderProblem` answering "" for any folder: "a folder larger than skein takes is
//   refused in the dialog with the limit, and none of it is sent".
// - repo-add.js not putting `AR.task` in the create's body: "a first task typed for the first box
//   is sent with its create, as typed".
// - repo-add.js's `arForgetFolder` sending nothing: both "a folder part-sent and then …" checks;
//   its call in the `change` handler removed: "… another chosen is removed from the server at
//   once"; its call in `closeAddRepo` removed: "… the dialog closed is removed from the server at
//   once".
// - box-settings.js's `saveBoxToMac` not handing the browser the file (the `a.click()` removed):
//   "Download is offered beside the box with work, downloads its bundle, …"; `saveOffered`
//   answering true for nothing to lose: the same check, on the box with nothing to save.
// - repo.js drawing the identity row for every repo: "its page says it lives only on this machine,
//   asks for no identity, and Remove says its master copy stays".
// - repo.js sending `identity_reads_only: false` whatever is picked: "its page gives it a GitHub
//   identity in full, for reading only, or none, and the server records each" (the server's record
//   never reads as reading only).
// - repo-add.js's `arJson` throwing `r.statusText` in place of the refusal's body: "the same name
//   again is refused on the step that failed, …", and every add check from "a failed clone says
//   why" on, since each starts from the dialog the one before it left.
// - repo-add.js drawing Add enabled while `AR.busy`, and separately `AR.notes` leaving out `kept`:
//   "an add over a removed repo's kept master copy is sent once, says so while it runs, …".
// - repo-add.js's closeAddRepo not handing `AR.notes` to notice(): the same check, "after the box
//   started the page says …".
// - repo-arrival.js's `repoGithubIdentityRow` drawing the read-only row whatever the record
//   (`ask` forced to null): "a repo moved here is asked its identity and offered the connection
//   for its gateway, and the server records each" ("no identity pick on its page"); its
//   `[data-tracker-use]` click saving nothing: the same check (the server's record keeps no
//   connection and its gateway).
// The two checks of a machine-only repo before those ("is armed by a name the server takes" and
// "adding it empty sends `local`") were NOT broken in the browser: `addRepoLocalBody` was broken
// under cockpit/test/addrepo.test.mjs only.
// A repo in a move (SKEIN-1774):
// - `repoMove` showing the whole bundle id as the arrival code: "a repo moved here shows the code to
//   carry to the machine it left, …" (and the chained checks after it).
// - repo.js showing the code typed back as the answer: "a repo moving away records the arrival only
//   with the import's code, and answers the code that starts it there".
// - repo.js sending the target's answer to `record-arrival` (as its route picked by a variable, before
//   each route was written whole at its call): "the answer carried back starts the repo moved here".
// - repo.js drawing Remove for a moved repo: "a repo moved away says what the copy here takes on
//   disk, and offers no Remove or Unarchive"; its disk line in bytes, not the server's words: the same.
// - the move dialog's typed-name handler arming on any text: "Bring it back here warns … unless the
//   name is typed …" (armed by "ep").
// - `api_delete_copy` (src/bin/skein-server/repos.rs) passing no boxes: "Delete the copy here lists
//   each path …" (the box's checkout stayed).
// - rail.js drawing "archived" after every archived repo's name: "the rail says where each repo in a
//   move went, and archived only for one archived by hand" (SKEIN-1778).
//
//   node tests/ui/next-repo.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { closeBrowser, erring, hintsCut, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { execFileSync } from "node:child_process";

const API_TOKEN = "c".repeat(64);
const FLEET = "skein-next-repo";
const BOX = "alpha-main";

const root = freshFixture(fixtureRoot(), "skein-next-repo-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
// The identities the server knows, so a machine-only repo can be given one (SKEIN-1605). The page
// is shown the same two by the faked `git-grants` below.
fs.writeFileSync(path.join(home, "identities.json"), JSON.stringify({ identities: [{ id: "work", name: "work" }, { id: "bot", name: "bot" }] }));
// Three repos in a move (SKEIN-1774), as the move's own code writes them (`Repo::moving`,
// `Repo::arrival`): gamma is leaving for mac-studio and not yet confirmed there, delta was moved
// here in the same bundle and waits for gamma's machine to record it, so the two codes the page
// shows can be carried from one page to the other as a person carries them between two machines;
// eps has gone and been confirmed. gamma's copy left here has 2 KB in its repo directory (not
// under `mirror`, which the server remakes when it does not look like one), its rules and a box;
// the server adds a memory history of its own.
const MOVE_BUNDLE = "0123456789abcdef".repeat(4);
const MOVING = { to: { machine: "mac-studio" }, at: "2026-12-11T10:00:00Z", bundle: MOVE_BUNDLE };
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([
  { id: "alpha", source: "https://github.com/acme/alpha.git" },
  { id: "beta", source: "https://github.com/acme/beta.git" },
  // A repo moved here (SKEIN-1751) that two identities here reach, tracked there at a gateway a
  // connection here is for: what `volume::repo::row_for_here` leaves for its page to ask.
  {
    id: "zeta", source: "https://github.com/acme/zeta.git", identity_candidates: ["bot", "work"],
    identity_note: "bot and work can each reach zeta here, so skein did not choose which of them acts for it.",
    tracker_gateway: "https://plane.example",
  },
  { id: "gamma", source: "https://github.com/acme/gamma.git", archived: true, moving: MOVING },
  { id: "delta", source: "https://github.com/acme/delta.git", archived: true, arrival: { bundle: MOVE_BUNDLE, checked_at: "2026-12-11T11:00:00Z" } },
  { id: "eps", source: "https://github.com/acme/eps.git", archived: true, moving: { ...MOVING, arrived: true } },
].map(r => ({
  ...r, work: path.join(root, "work", r.id), store: path.join(root, "store", r.id),
  check: "", plane_project: "", sync_connection: "", review_queue: false,
}))));
fs.writeFileSync(path.join(home, "connections.json"), JSON.stringify([{ id: "ours", label: "Ours", gateway_url: "https://plane.example" }]));
for (const [file, bytes] of [
  [path.join(home, "repos", "gamma", "shared", "notes.md"), 2048],
  [path.join(home, "rules", "gamma.jsonl"), 10],
  [path.join(fleet, "gamma-old", "tree", "f"), 10],
  // What gamma's move, recorded by an earlier skein, left behind and did not say (SKEIN-2159).
  [path.join(fleet, "gamma-old", "tree", "tokens", "colors.json"), 10],
  [path.join(home, "repos", "beta", "mirror", "HEAD"), 10],
]) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, "x".repeat(bytes));
}
const bin = path.join(root, "bin");
fs.mkdirSync(bin);
// The remote a one-time copy is made of (SKEIN-1674), reached through the URL the dialog is given:
// the server's git config sends `https://git.example.test/` to a directory here, so nothing reaches
// a network (moved here from addlocal.mjs, which drove the old page's dialog).
const upstream = path.join(root, "upstream");
{
  const genv = { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1",
    GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@e", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@e" };
  execFileSync("git", ["init", "-q", "--initial-branch", "main", upstream], { env: genv });
  fs.writeFileSync(path.join(upstream, "README"), "hello\n");
  execFileSync("git", ["-C", upstream, "add", "README"], { env: genv });
  execFileSync("git", ["-C", upstream, "commit", "-q", "-m", "first"], { env: genv });
}
const gitconfig = path.join(root, "gitconfig");
fs.writeFileSync(gitconfig, `[url "${root}/"]\n\tinsteadOf = https://git.example.test/\n`);
const listeners = [];
fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
fs.mkdirSync(path.join(fleet, BOX, "home", ".cache", "ci-target"), { recursive: true });
fs.writeFileSync(path.join(fleet, BOX, "home", ".cache", "ci-target", "lib.rlib"), Buffer.alloc(3 << 20, 1));
{
  const srv = net.createServer(c => c.destroy());
  await new Promise(res => srv.listen(path.join(fleet, BOX, "session.sock"), res));
  listeners.push(srv);
}

// A dialog a failed check left open covers the page the next one clicks.
const { check, report } = ledger({ putBack: () => page.evaluate(() => { AR.busy = false; for (const [id, close] of DLG_LIST) if (close && dlgIsOpen(document.getElementById(id))) close(); arEmpty(); }) });
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_ATTACH_CMD: "exec cat",
    SKEIN_SHELL_CMD: "exec cat",
    PATH: `${bin}:${process.env.PATH}`,
    GIT_CONFIG_GLOBAL: gitconfig,
    GIT_CONFIG_NOSYSTEM: "1",
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, permissions: ["clipboard-read", "clipboard-write"] });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const json = (body, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });

// The box list the page draws: the real one's alpha-main, a stopped box of alpha and a box of beta.
let extraBoxes = [
  { name: "alpha-old", repo: "alpha", state: "stale", branch: "fix/retry", disk_mb: 2048 },
  { name: "beta-one", repo: "beta", state: "working", branch: "main" },
];
await page.route("**/api/boxes", async route => {
  if (route.request().method() !== "GET") return route.continue();
  const real = await (await route.fetch()).json();
  const mine = real.map(b => (b.name === BOX ? { ...b, repo: "alpha", state: "working", branch: "feat/enclave", disk_mb: 9216, disk_limit_mb: 13312 } : b));
  route.fulfill(json([...mine, ...extraBoxes]));
});
const UNPUSHED = {
  [BOX]: { known: true, commits: 2, changes: 3, stashes: 0, from: "box" },
  "alpha-old": { known: true, commits: 0, changes: 0, stashes: 0, from: "checkout" },
};
// "Download" (SKEIN-1658): the bundle a box answers, faked here as its unpushed answer is,
// with the headers `api_bundle` sends; that the real route's file clones is
// tests/server/save.rs's. Held until `bundleGo` is set, so the check can see the removal is not
// waiting on a save in flight.
const BUNDLE_BYTES = "# v2 git bundle\n6ebb32f2b0864b8195584ee25442799c7b5145a5 refs/heads/feat/enclave\n\nPACK";
const bundlePosts = [];
let bundleGo = false;
await page.route("**/api/boxes/*/bundle", async route => {
  bundlePosts.push({ box: decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]), method: route.request().method() });
  for (const end = Date.now() + 8000; !bundleGo && Date.now() < end;) await new Promise(r => setTimeout(r, 50));
  route.fulfill({
    status: 200, body: BUNDLE_BYTES,
    headers: {
      "Content-Type": "application/octet-stream",
      "Content-Disposition": `attachment; filename="${BOX}-2026-12-11-0300.bundle"`,
      "X-Skein-File": `${BOX}-2026-12-11-0300.bundle`,
      "X-Skein-Branches": "feat%2Fenclave",
    },
  });
});
const downloads = [];
page.on("download", d => downloads.push(d));
await page.route("**/api/boxes/*/unpushed", route => {
  const name = decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]);
  route.fulfill(json(UNPUSHED[name] || { known: false, why: "no such box" }));
});
let chosenKinds = null;
await page.route("**/api/repos/alpha/kinds", route => route.fulfill(json({ chosen: chosenKinds, detected: ["rust"], unread: null, known: ["rust", "node", "python", "go"] })));
const settingPosts = [];
let holdSetting = null, refuseSetting = "", refuseAfter = 0;    // refused from the post of that number on
await page.route("**/api/repos/alpha/settings", async route => {
  const body = JSON.parse(route.request().postData() || "null");
  const n = settingPosts.push(body);
  if (holdSetting) await holdSetting;
  if (refuseSetting && n > refuseAfter) return route.fulfill({ status: 400, contentType: "text/plain", body: refuseSetting });
  if (body.kinds) chosenKinds = body.kinds;
  // As the record does: `jobs_may_leave` only when it is on.
  route.fulfill(json({ id: "alpha", source: "https://github.com/acme/alpha.git", base_branch: body.base_branch || "", kinds: body.kinds,
    ...(body.jobs_may_leave ? { jobs_may_leave: true } : {}), ...("plane_project" in body ? { plane_project: body.plane_project } : {}),
    ...("sync_connection" in body ? { sync_connection: body.sync_connection } : {}) }));
});
const restarts = [];
await page.route("**/api/boxes/*/restart", route => {
  restarts.push(decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]));
  route.fulfill(json({ ok: true }));
});
const deletes = [];
// The real route removes the repo; its answer is given one more warning, so what the page does
// with a removal that left something behind is seen whatever this fixture's removal leaves.
const LEFT = "The test's own warning: something was left behind.";
await page.route("**/api/repos/alpha", async route => {
  if (route.request().method() !== "DELETE") return route.continue();
  deletes.push(route.request().postData());
  const real = await route.fetch();
  const body = await real.text();
  if (!real.ok()) return route.fulfill({ response: real, body });
  const d = JSON.parse(body);
  route.fulfill({ response: real, body: JSON.stringify({ ...d, warnings: [...(d.warnings || []), LEFT] }) });
});
// A browser dialog the page raised. There must be none: what it has to say is said in the page.
const dialogs = [];
page.on("dialog", d => { dialogs.push(`${d.type()}: ${d.message()}`); d.dismiss().catch(() => {}); });

// The add dialog's side of things.
await page.route("**/api/fleet/git-grants", route => route.fulfill(json({ identities: [
  { id: "work", name: "work", login: "wk", credentials: [{ id: "app", kind: "app", repos: [] }, { id: "work-pat", kind: "fine_grained", repos: ["acme/alpha"] }] },
  { id: "bot", name: "bot", login: "", credentials: [{ id: "app", kind: "app", repos: [] }] },
], credentials: [] })));
const listed = [];
await page.route("**/api/github/repos*", route => {
  const req = route.request();
  if (req.method() === "POST") {
    createPosts.push(JSON.parse(req.postData() || "null"));
    return route.fulfill(json({ slug: "wk/fresh", clone_url: "https://github.com/wk/fresh.git", credential: "work-pat" }));
  }
  listed.push(new URL(req.url()).searchParams.get("identity"));
  route.fulfill(json({ repos: [
    { slug: "acme/web", visibility: "private", pushed_at: new Date(Date.now() - 2 * 3600e3).toISOString(), push: true, credential: "app", clone_url: "https://github.com/acme/web.git" },
    { slug: "acme/infra", visibility: "private", pushed_at: "", push: false, credential: "work-pat", clone_url: "https://github.com/acme/infra.git" },
    { slug: "Acme/Alpha", visibility: "private", pushed_at: "", push: true, credential: "work-pat", clone_url: "https://github.com/acme/alpha.git" },
  ], notes: [], cut: false }));
});
const createPosts = [];
const addPosts = [];
let refuseAdd = 0;
let refuseAddSays = "git clone failed: could not resolve host github.com";
// Where notes says it was copied from, laid over the server's record of it once set: the server's
// own recording of it is `repos::local`'s test and addlocal.mjs's.
let notesCopiedFrom = "";
await page.route("**/api/repos", async route => {
  const req = route.request();
  if (req.method() !== "POST") {
    const real = await (await route.fetch()).json();
    if (notesCopiedFrom && Array.isArray(real)) for (const r of real) if (r.id === "notes") r.copied_from = notesCopiedFrom;
    return route.fulfill(json(real));
  }
  const body = JSON.parse(req.postData() || "null");
  addPosts.push(body);
  // A repo that lives only on this machine is added by the real server: nothing of it is GitHub's.
  if (body && body.local) return route.continue();
  if (refuseAdd > 0) { refuseAdd--; return route.fulfill(json({ error: refuseAddSays }, 400)); }
  const id = String((body && body.source) || "").includes("fresh") ? "fresh" : "web";
  route.fulfill(json({ repo: { id, source: body.source }, slug: "", token_note: "" }));
});
// A folder's files, on their way to the real server: which went, and under which ticket.
// `refuseFolderSend` is the count of sends at which one file is refused, so an upload stops
// part-way after the files before it arrived (the browser's order of a folder's files is its own).
const folderSends = [];
let refuseFolderSend = 0;
await page.route("**/api/repo-folders/*", route => {
  const req = route.request();
  const sent = { ticket: decodeURIComponent(new URL(req.url()).pathname.split("/")[3]), name: decodeURIComponent(req.headers()["x-skein-name"] || ""), method: req.method() };
  folderSends.push(sent);
  if (sent.method === "POST" && folderSends.length === refuseFolderSend) return route.fulfill({ status: 400, contentType: "text/plain", body: "refused here, to stop the upload part-way" });
  route.continue();
});
let suggested = "quiet-lynx";
await page.route("**/api/repos/*/box-name", route => {
  const id = new URL(route.request().url()).pathname.split("/")[3];
  route.fulfill(json({ name: suggested, box: `${id}-${suggested}` }));
});
const boxCreates = [];
// Set to a promise to hold the next box create's answer back, so what the dialog says while its
// add is in hand can be read before the dialog closes.
let holdCreate = null;
await page.route("**/api/boxes/*/create", async route => {
  if (holdCreate) await holdCreate;
  boxCreates.push({ box: decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]), body: JSON.parse(route.request().postData() || "null") });
  route.fulfill(json({ id: `act-${boxCreates.length}`, state: "running", output: "", started_at: "" }, 202));
});
let actAsks = 0;
let failStart = false;
await page.route("**/api/acts/*", route => {
  if (failStart) return route.fulfill(json({ id: "a", state: "ended", code: 1, output: "the clone was refused", started_at: "" }));
  actAsks++;
  route.fulfill(json(actAsks % 2 ? { id: "a", state: "running", output: "cloning", started_at: "" } : { id: "a", state: "ended", code: 0, output: "ready", started_at: "" }));
});

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const text = sel => page.locator(sel).innerText();
const git = args => execFileSync("git", args, { encoding: "utf8" }).trim();
const visible = async sel => (await page.locator(sel).count()) > 0 && page.locator(sel).first().isVisible();

// The routes this suite stubs, through the event stream the page draws them from (lift.mjs).
await streamFromRoutes(page);
await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));

console.log("\nthe repo page");
await check("the repo's name in the rail opens its page", async () => {
  await page.locator('#railbody .rrepo[data-repo="alpha"] .rn').click();
  if (!(await until(() => visible("#place-repo.on #repopage h1")))) throw new Error("no repo page on screen");
  if (await text("#repopage h1") !== "alpha") throw new Error(`the page is ${await text("#repopage h1")}`);
  // The name is drawn from the rail at once; where it lives arrives with the repo's own record.
  if (!(await until(async () => (await text("#repopage .phead")).includes("acme/alpha")))) throw new Error(`the page does not name the GitHub repo: ${await text("#repopage .phead")}`);
});
await check("the page lists only the repo's own boxes, running first, each with what it has not pushed", async () => {
  if (!(await until(async () => (await page.locator('#repopage .rprow[data-row="alpha-main"] .rploss').innerText()).includes("2 commits not pushed")))) {
    throw new Error(`alpha-main's row reads ${JSON.stringify(await text('#repopage .rprow[data-row="alpha-main"]'))}`);
  }
  const rows = await page.locator("#repopage .rpmain .rprow[data-row]").evaluateAll(els => els.map(e => e.dataset.row));
  if (JSON.stringify(rows) !== JSON.stringify(["alpha-main", "alpha-old"])) throw new Error(`the rows are ${rows}`);
  const old = await text('#repopage .rprow[data-row="alpha-old"]');
  if (!old.includes("fix/retry") || !old.includes("Nothing to lose")) throw new Error(`alpha-old reads ${JSON.stringify(old)}`);
  if (!(await text('#repopage .rprow[data-row="alpha-main"]')).includes("9.0 / 13 GB")) throw new Error("the disk is not shown");
});
// SKEIN-2140. What would make it fail: the page going to the new box from wherever the person went
// while it was being made, with the next keys they type going to its terminal.
await check("a new box made after the person has gone elsewhere does not take them there", async () => {
  await page.evaluate(() => openRepo("alpha"));
  await page.locator("#rpnew").waitFor();
  const creates = boxCreates.length;
  let release;
  holdCreate = new Promise(r => { release = r; });
  try {
    await page.locator("#rpnew").click();
    // A redraw while it is made, as each event brings, does not offer it again.
    await page.evaluate(() => renderRepo());
    if (!(await page.locator("#rpnew").isDisabled())) throw new Error("New box can be pressed again while one is being made");
    await page.locator("#nav-fleet").click();
    const read = page.waitForResponse(r => new URL(r.url()).pathname === "/api/boxes" && boxCreates.length === creates + 1);
    release();
    await read;
  } finally { release(); holdCreate = null; boxCreates.length = creates; }
  await page.waitForTimeout(500);
  const at = await page.evaluate(() => NX.place);
  if (at !== "fleet") throw new Error(`the page went to ${at}`);
  await page.evaluate(() => openRepo("alpha"));
  if (!(await until(async () => (await text("#rpnew")) === "New box" && !(await page.locator("#rpnew").isDisabled())))) throw new Error(`New box reads ${await text("#rpnew")}`);
});
// SKEIN-2140. What would make it fail: the rail's rows squeezed to fit instead of scrolled, down to
// the height of their text.
await check("a repo with forty boxes has rail rows as tall as any", async () => {
  const few = extraBoxes;
  extraBoxes = [...few, ...Array.from({ length: 40 }, (_, i) => ({ name: `alpha-node-${i}`, repo: "alpha", state: "working", branch: "main" }))];
  try {
    await page.evaluate(() => { NX.folds.alpha = false; return loadBoxes(); });
    if (!(await until(async () => (await page.locator("#railbody .rbox").count()) > 40))) throw new Error("the rail does not list them");
    const tall = await page.locator("#railbody .rbox").evaluateAll(els => [...new Set(els.map(e => Math.round(e.getBoundingClientRect().height)))]);
    if (JSON.stringify(tall) !== "[26]") throw new Error(`its rows are ${tall} px tall`);
  } finally { extraBoxes = few; await page.evaluate(() => { delete NX.folds.alpha; return loadBoxes(); }); }
});
await check("each setting says when it takes effect", async () => {
  const side = await text("#repopage .rpside");
  for (const want of ["From the next box.", "From each box's next start.", "next token refresh"]) {
    if (!side.includes(want)) throw new Error(`the settings do not say ${JSON.stringify(want)}: ${JSON.stringify(side)}`);
  }
});
await check("changing the base branch saves it alone", async () => {
  await page.locator("#rpbase").fill("develop");
  // Enter alone is the change: the browser fires it, and nothing else is sent (SKEIN-1788).
  await page.locator("#rpbase").press("Enter");
  if (!(await until(() => settingPosts.length >= 1))) throw new Error("nothing was saved");
  if (JSON.stringify(settingPosts[0]) !== JSON.stringify({ base_branch: "develop" })) throw new Error(`it sent ${JSON.stringify(settingPosts[0])}`);
  if (!(await until(async () => (await text('#repopage [data-said="base_branch"]')) === "Saved."))) throw new Error("it does not say it saved");
  if (settingPosts.length !== 1) throw new Error(`one Enter saved ${settingPosts.length} times: ${JSON.stringify(settingPosts)}`);
  if (await page.locator("#rprestart").count()) throw new Error("a base branch change offered restarts, which it never reaches");
});
// SKEIN-2072. Fails on: a page key taken from a focused `<select>`, where a letter picks an option.
await check("a letter typed on a menu that has the focus is the menu's, and opens nothing", async () => {
  await page.locator("#rpsync").focus();
  await page.keyboard.press("n");
  if (await visible("#pal.open")) throw new Error("n on a focused menu opened New box");
  await page.evaluate(() => document.activeElement.blur());
  await page.keyboard.press("n");
  if (!(await until(() => visible("#pal.open")))) throw new Error("n with nothing focused does not open New box, so the check above could not fail");
  await page.keyboard.press("Escape");
  if (!(await until(async () => !(await visible("#pal.open"))))) throw new Error("the palette stayed open");
});
await check("changing the kinds saves them alone and offers a restart for each running box still on the old caches", async () => {
  await page.locator('#repopage [data-kind="node"]').click();
  const kindsPost = () => settingPosts.find(b => b && "kinds" in b);
  if (!(await until(() => kindsPost()))) throw new Error(`nothing was saved with kinds: ${JSON.stringify(settingPosts)}`);
  if (JSON.stringify(kindsPost()) !== JSON.stringify({ kinds: ["rust", "node"] })) throw new Error(`it sent ${JSON.stringify(kindsPost())}`);
  if (!(await until(() => visible("#rprestart")))) throw new Error("no restart line");
  if (!(await page.locator('#repopage [data-kind="node"]').isChecked())) throw new Error("the saved kind is not drawn ticked");
  const offered = await page.locator("#rprestart [data-restart]").evaluateAll(els => els.map(e => e.dataset.restart));
  if (JSON.stringify(offered) !== JSON.stringify([BOX])) throw new Error(`restart is offered for ${offered}`);
  // Asked as the box view asks a whole box's restart (SKEIN-2072). Fails on: the press sending it at
  // once, the question not saying what stops, or Cancel sending it.
  const ask = page.locator(`#repopage [data-restart-ask="${BOX}"]`);
  await page.locator(`#rprestart [data-restart="${BOX}"]`).click();
  if (!(await until(async () => (await ask.count()) === 1))) throw new Error(`nothing was asked, and it sent ${JSON.stringify(restarts)}`);
  const says = await ask.innerText();
  for (const want of [`Restart ${BOX}?`, "its repo's shared caches were changed", "stops everything running in it"]) if (!says.includes(want)) throw new Error(`it asks ${JSON.stringify(says)}`);
  if (!(await page.evaluate(b => document.activeElement?.dataset.restartNo === b, BOX))) throw new Error("Cancel does not have the focus");
  await page.keyboard.press("Enter");
  if (!(await until(async () => (await ask.count()) === 0))) throw new Error("Cancel left the question up");
  if (restarts.length) throw new Error(`Cancel sent ${JSON.stringify(restarts)}`);
  await page.locator(`#rprestart [data-restart="${BOX}"]`).click();
  await page.locator(`#repopage [data-restart-yes="${BOX}"]`).click();
  if (!(await until(() => restarts.includes(BOX)))) throw new Error("the restart was not asked for");
  if (!(await until(async () => (await text('#repopage [data-said="kinds"]')).includes("restarted")))) throw new Error("it does not say the box restarted");
});
// SKEIN-1800. Fails on: the switch missing, a click that sends anything but the switch's new value,
// or the page keeping it on after the answer leaves the field out (the record omits it when off).
await check("Heavy jobs may run on other machines is a switch that saves each way and says when it takes effect", async () => {
  const before = settingPosts.length;
  const sw = page.locator("#rpleave");
  if ((await sw.getAttribute("aria-checked")) !== "false") throw new Error("the switch is not off to start with");
  if (!(await text('#repopage [data-row="jobs_may_leave"]')).includes("The agent chooses per job")) throw new Error("its note does not say who chooses");
  await sw.click();
  if (!(await until(() => settingPosts.length > before))) throw new Error("nothing was saved");
  if (JSON.stringify(settingPosts[before]) !== JSON.stringify({ jobs_may_leave: true })) throw new Error(`it sent ${JSON.stringify(settingPosts[before])}`);
  if (!(await until(async () => (await page.locator("#rpleave").getAttribute("aria-checked")) === "true"))) throw new Error("the switch did not read on");
  await page.locator("#rpleave").click();
  if (!(await until(() => settingPosts.length > before + 1))) throw new Error("turning it off saved nothing");
  if (JSON.stringify(settingPosts[before + 1]) !== JSON.stringify({ jobs_may_leave: false })) throw new Error(`it sent ${JSON.stringify(settingPosts[before + 1])}`);
  if (!(await until(async () => (await page.locator("#rpleave").getAttribute("aria-checked")) === "false"))) throw new Error("the switch stayed on");
});

// Its CI build folders and cap (SKEIN-1478), against the real route: what the server keeps is read
// back from it. `holdCi` keeps a save's answer back while it is set.
let holdCi = null;
await page.route("**/api/repos/alpha/ci-builds", async route => {
  if (route.request().method() === "POST" && holdCi) await holdCi;
  route.continue();
});
const ciKept = () => page.evaluate(async () => (await (await fetch("/api/repos/alpha/ci-builds")).json()).output.declared);
const ciSaid = key => text(`#repopage [data-said="${key}"]`);
await check("its CI build folders and their size cap are saved to the server, each keeping the other", async () => {
  if (!(await until(async () => (await visible("#rpcidirs")) && (await page.locator("#rpcidirs").isEnabled())))) throw new Error("no CI build folders to set on the page");
  if (!(await text("#rpciholds")).startsWith("None set")) throw new Error(await text("#rpciholds"));
  if (!(await text("#rpcicapsays")).includes("Per-box disk share, in Settings")) throw new Error(`the cap does not say where it comes from: ${await text("#rpcicapsays")}`);
  await page.locator("#rpcidirs").fill("~/.cache/ci-target/\n.cache/other");
  await page.locator("#rpcidirs").press("Tab");
  await page.keyboard.type("2m");
  await page.keyboard.press("Enter");
  if (!(await until(async () => JSON.stringify(await ciKept()) === JSON.stringify({ cap: "2m", dirs: [".cache/ci-target", ".cache/other"] })))) throw new Error(`the server keeps ${JSON.stringify(await ciKept())}`);
  if (!(await until(async () => (await text("#rpcicapsays")).startsWith("2M, set here")))) throw new Error(await text("#rpcicapsays"));
  if (!(await until(async () => /over the size below: ~\/\.cache\/ci-target in alpha-main 3M/.test(await text("#rpciholds"))))) throw new Error(await text("#rpciholds"));
  if (await ciSaid("ci_dirs") !== "Saved." || await ciSaid("ci_cap") !== "Saved.") throw new Error("it does not say both saved");
});
await check("a folder or size the server refuses is said by its field, and stays typed", async () => {
  const before = JSON.stringify(await ciKept());
  for (const [sel, key, bad, why] of [["#rpcidirs", "ci_dirs", "/etc", "is not a directory under"], ["#rpcicap", "ci_cap", "lots", "is not a size"]]) {
    const was = await page.locator(sel).inputValue();
    await page.locator(sel).fill(bad);
    await page.locator(sel).blur();
    if (!(await until(async () => (await ciSaid(key)).startsWith("Not saved: ") && (await ciSaid(key)).includes(why)))) throw new Error(`${key} says ${JSON.stringify(await ciSaid(key))}`);
    await page.evaluate(() => renderRepo());
    if (await page.locator(sel).inputValue() !== bad) throw new Error(`${sel} lost what was typed`);
    await page.locator(sel).fill(was);
    await page.locator(sel).blur();
    if (!(await until(async () => (await ciSaid(key)) === "Saved."))) throw new Error(`${key} did not save again: ${await ciSaid(key)}`);
  }
  if (JSON.stringify(await ciKept()) !== before) throw new Error(`the server keeps ${JSON.stringify(await ciKept())}`);
});
// SKEIN-2051. Each typed setting, by the way its save is started: Enter with the field still focused,
// or leaving it and coming back (the only way for the folders, where Enter is a new line).
const heldSave = async key => {
  let go;
  const held = new Promise(r => { go = r; });
  if (key.startsWith("ci_")) holdCi = held; else holdSetting = held;
  return () => { holdCi = holdSetting = null; go(); };
};
const rowSaid = key => text(`#repopage [data-said="${key}"]`);
const TYPED = [["#rpbase", "base_branch", "feat/one", "-more"], ["#rpplane", "plane_project", "project-one", "-more"],
  ["#rpcicap", "ci_cap", "4m", "i"], ["#rpcidirs", "ci_dirs", ".cache/one", "-more"]];
const keptAs = async (key, v) => (key === "ci_cap" ? (await ciKept()).cap === v
  : key === "ci_dirs" ? JSON.stringify((await ciKept()).dirs) === JSON.stringify([v])
    : settingPosts.some(b => b && b[key] === v));
const typedHolds = async (sel, want) => {
  const got = await page.evaluate(s => { const e = document.querySelector(s); return [e.value, document.activeElement === e, e.selectionStart]; }, sel);
  if (JSON.stringify(got) !== JSON.stringify([want, true, want.length])) throw new Error(`${sel} is ${JSON.stringify(got)}, not ${JSON.stringify(want)} with the caret after it`);
};
// SKEIN-2127. What would make this fail: a hint longer than its field, as "the project's URL or uuid"
// was, at a desk or on a phone.
await check("every field on the page is wide enough for its hint", async () => {
  try {
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 900 });
      if (!(await page.locator("#rpplane").isVisible())) throw new Error("the Plane project's field is not on screen");
      const cut = await hintsCut(page);
      if (cut.length) throw new Error(`at ${width}px: ${JSON.stringify(cut)}`);
    }
  } finally { await page.setViewportSize({ width: 1440, height: 900 }); }
});
for (const [sel, key, first, more] of TYPED) {
  await check(`what is typed in ${sel} while its save is out is kept when the answer lands, and saved when it is left`, async () => {
    for (const how of sel === "#rpcidirs" ? ["leave"] : ["Enter", "leave"]) {
      const a = how === "leave" ? first : first.replace(/^4/, "3").replace(/one$/, "two");
      const go = await heldSave(key);
      await page.locator(sel).fill(a);
      if (how === "Enter") await page.locator(sel).press("Enter");
      else await page.locator(sel).blur();
      if (!(await until(async () => (await rowSaid(key)) === "saving…"))) throw new Error(`${key} did not start saving`);
      await page.locator(sel).click();
      await page.keyboard.press("Control+End");
      await page.keyboard.type(more);
      go();
      // The answer is drawn once the field's own markup holds what was sent.
      if (!(await until(() => page.evaluate(([s, v]) => document.querySelector(s).defaultValue === v, [sel, a])))) throw new Error(`the answer for ${key} was not drawn`);
      if (!(await until(async () => (await rowSaid(key)) === "Saved."))) throw new Error(`${key} says ${await rowSaid(key)}`);
      await typedHolds(sel, a + more);
      await page.keyboard.press("Tab");
      if (!(await until(() => keptAs(key, a + more)))) throw new Error(`leaving ${sel} after ${how} did not save what was typed`);
      if (!(await until(() => page.evaluate(([s, v]) => document.querySelector(s).defaultValue === v, [sel, a + more])))) throw new Error(`the second answer for ${key} was not drawn`);
      if ((await page.locator(sel).inputValue()) !== a + more) throw new Error(`${sel} ends as ${await page.locator(sel).inputValue()}`);
    }
  });
}
await check("a refused save says so and keeps what was sent and what was typed after it, though another save's answer lands between", async () => {
  for (const [sel, key, , more] of TYPED.slice(0, 2)) {
    refuseSetting = "not today";
    let go = await heldSave(key);
    await page.locator(sel).fill("refused");
    await page.locator(sel).press("Enter");
    if (!(await until(async () => (await rowSaid(key)) === "saving…"))) throw new Error(`${key} did not start saving`);
    await page.keyboard.press("End");
    await page.keyboard.type(more);
    go();
    if (!(await until(async () => (await rowSaid(key)) === "Not saved: not today"))) throw new Error(`${key} says ${await rowSaid(key)}`);
    await typedHolds(sel, `refused${more}`);
    refuseSetting = "";
    // Two saves out at once: the first goes through and is drawn, the second is refused.
    go = await heldSave(key);
    const n = settingPosts.length;
    await page.locator(sel).fill("taken");
    await page.locator(sel).press("Enter");
    if (!(await until(() => settingPosts.length === n + 1))) throw new Error(`${key} did not start saving again`);
    await page.locator(sel).fill("second");
    await page.locator(sel).blur();
    refuseSetting = "not that one";
    refuseAfter = n + 1;
    go();
    if (!(await until(async () => (await rowSaid(key)) === "Not saved: not that one"))) throw new Error(`${key} says ${await rowSaid(key)}`);
    if ((await page.locator(sel).inputValue()) !== "second") throw new Error(`${sel} lost the refused text: ${await page.locator(sel).inputValue()}`);
    refuseSetting = ""; refuseAfter = 0;
    await page.locator(sel).fill("");
    await page.locator(sel).blur();
    if (!(await until(async () => (await rowSaid(key)) === "Saved."))) throw new Error(`${key} did not save again`);
  }
  await page.locator("#rpcicap").fill("");
  await page.locator("#rpcicap").press("Enter");
  if (!(await until(async () => (await text("#rpcicapsays")).includes("from the fleet's")))) throw new Error("emptying the cap did not go back to the fleet's");
});
await check("a box ticked and a connection chosen while a save is out stay so, and both are saved", async () => {
  const conn = id => ({ id, label: id, gateway_url: "https://plane.example.com", token_set: true, ready: true });
  await page.route("**/api/sync", route => route.fulfill(json({ connections: [conn("one"), conn("two")] })));
  await page.evaluate(() => loadRepoPage("alpha"));
  if (!(await until(async () => (await page.locator("#rpsync option").count()) === 3))) throw new Error("the connections are not offered");
  const ticked = k => page.locator(`#repopage [data-kind="${k}"]`).isChecked();
  const was = { python: await ticked("python"), go: await ticked("go") };
  if (was.python || was.go) throw new Error("python or go is on already, so this proves nothing");
  let go = await heldSave("kinds");
  await page.locator('#repopage [data-kind="python"]').click();
  if (!(await until(async () => (await rowSaid("kinds")) === "saving…"))) throw new Error("the kinds did not start saving");
  if (!(await ticked("python"))) throw new Error("the box just ticked is not ticked while it is saved");
  await page.locator('#repopage [data-kind="go"]').click();
  go();
  if (!(await until(async () => (await rowSaid("kinds")) === "Saved."))) throw new Error(`the kinds say ${await rowSaid("kinds")}`);
  const last = settingPosts.filter(b => b && b.kinds).pop();
  if (!last.kinds.includes("python") || !last.kinds.includes("go")) throw new Error(`the last save sent ${JSON.stringify(last)}`);
  if (!(await ticked("python")) || !(await ticked("go"))) throw new Error("a kind saved is not ticked");

  go = await heldSave("sync_connection");
  await page.locator("#rpsync").selectOption("one");
  if (!(await until(async () => (await rowSaid("sync_connection")) === "saving…"))) throw new Error("the connection did not start saving");
  if ((await page.locator("#rpsync").inputValue()) !== "one") throw new Error("the choice is not shown while it is saved");
  await page.locator("#rpsync").selectOption("two");
  go();
  if (!(await until(async () => (await rowSaid("sync_connection")) === "Saved."))) throw new Error(`the connection says ${await rowSaid("sync_connection")}`);
  const chose = settingPosts.filter(b => b && "sync_connection" in b).map(b => b.sync_connection);
  if (JSON.stringify(chose) !== JSON.stringify(["one", "two"])) throw new Error(`it sent ${JSON.stringify(chose)}`);
  if ((await page.locator("#rpsync").inputValue()) !== "two") throw new Error("the last choice is not shown");
  refuseSetting = "no such connection";
  await page.locator("#rpsync").selectOption("one");
  if (!(await until(async () => (await rowSaid("sync_connection")) === "Not saved: no such connection"))) throw new Error(`the connection says ${await rowSaid("sync_connection")}`);
  if ((await page.locator("#rpsync").inputValue()) !== "two") throw new Error("a refused choice is shown as if it were in force");
  refuseSetting = "";
  await page.unroute("**/api/sync");
  await page.evaluate(() => loadRepoPage("alpha"));
});
// SKEIN-2048. The two typed settings `saveRepoSetting` saves. The controls either side are read from
// the page before the key, and the focus is read again once the save's answer is drawn.
await check("Tab out of a changed setting lands on the next control, and Shift+Tab on the one before", async () => {
  const focused = () => page.evaluate(() => { const a = document.activeElement; return a.id || a.dataset.kind || a.tagName; });
  for (const [id, key] of [["rpbase", "base_branch"], ["rpplane", "plane_project"]]) {
    for (const [press, step] of [["Tab", 1], ["Shift+Tab", -1]]) {
      const beside = await page.evaluate(([id, step]) => {
        const all = [...document.querySelectorAll("#repopage :is(a[href], button, input, select, textarea)")].filter(e => !e.disabled && e.offsetParent);
        const e = all[all.findIndex(x => x.id === id) + step];
        return e.id || e.dataset.kind;
      }, [id, step]);
      if (!beside) throw new Error(`the control ${press} reaches from ${id} has no name to know it by`);
      const before = settingPosts.length, typed = `typed-${before}`;
      await page.locator(`#${id}`).fill(typed);
      await page.locator(`#${id}`).press(press);
      // The answer is drawn once the field's own markup holds what was typed: the row says "Saved."
      // from the save before until then.
      if (!(await until(async () => (await page.locator(`#${id}`).getAttribute("value")) === typed && (await text(`#repopage [data-said="${key}"]`)) === "Saved."))) throw new Error(`${id} was not saved: sent ${JSON.stringify(settingPosts.slice(before))}`);
      if (JSON.stringify(settingPosts.slice(before)) !== JSON.stringify([{ [key]: typed }])) throw new Error(`it sent ${JSON.stringify(settingPosts.slice(before))}`);
      if (await focused() !== beside) throw new Error(`${press} from ${id} left the focus on ${await focused()}, not ${beside}`);
    }
  }
});

console.log("\narchiving it");
const railHas = sel => page.locator(`#railbody ${sel}`).count();
await check("Archive says it keeps everything, the server records it, and the rail leaves the repo and its boxes out", async () => {
  if (!(await text("#rparchivesays")).includes("keeps everything")) throw new Error(`Archive says ${JSON.stringify(await text("#rparchivesays"))}`);
  await page.locator("#rparchive").click();
  // alpha-main is mid-turn, so the page asks before it stops it.
  await page.locator("#rparchivego").click();
  if (!(await until(async () => (await text('#repopage [data-said="archive"]')).startsWith("Archived.")))) throw new Error(`it says ${JSON.stringify(await text('#repopage [data-said="archive"]'))}`);
  const rec = await page.evaluate(async () => (await (await fetch("/api/repos")).json()).find(x => x.id === "alpha"));
  if (!rec || rec.archived !== true) throw new Error(`the server has ${JSON.stringify(rec)}`);
  if (!(await until(async () => !(await railHas('.rrepo[data-repo="alpha"]')) && (await railHas("[data-archived]")) > 0))) throw new Error("the rail still lists alpha, or has no archived line");
  if (await railHas(`[data-box="${BOX}"]`)) throw new Error("the rail still lists an archived repo's box");
  if (await page.locator("#rpnew").count()) throw new Error("New box is offered on an archived repo");
  if (await text("#rparchive") !== "Unarchive") throw new Error(`the button reads ${await text("#rparchive")}`);
});
await check("Unarchive brings the repo back to the rail", async () => {
  await page.locator("#rparchive").click();
  if (!(await until(async () => (await text('#repopage [data-said="archive"]')).startsWith("Unarchived.")))) throw new Error(`it says ${JSON.stringify(await text('#repopage [data-said="archive"]'))}`);
  const rec = await page.evaluate(async () => (await (await fetch("/api/repos")).json()).find(x => x.id === "alpha"));
  if (!rec || rec.archived) throw new Error(`the server has ${JSON.stringify(rec)}`);
  if (!(await until(async () => (await railHas('.rrepo[data-repo="alpha"]')) > 0))) throw new Error("alpha did not come back to the rail");
});
// SKEIN-2163. What would make it fail: one mark for every repo, left set by an answer that lands
// once the page is gone (every Archive then reads "Archiving…" and is dead), the lists not read again
// then, or a refusal written on the page open by then.
await check("an Archive answered after another repo's page is opened is that repo's alone, and a refusal is said in a notice", async () => {
  const page2 = async id => {
    await page.locator(`#railbody .rrepo[data-repo="${id}"] .rn`).click();
    if (!(await until(async () => (await text("#repopage h1")) === id && (await visible("#rparchive"))))) throw new Error(`${id}'s page did not open`);
  };
  let held = null;
  const hold = route => { held = route; };
  await page.route("**/api/repos/*/archive", hold);
  // Read from beta's mirror, which the server would remake: its file is looked for once gamma's go.
  await page.route("**/api/repos/beta/kinds", route => route.fulfill(json({ chosen: null, detected: [], unread: null, known: ["rust"] })));
  const press = async () => {
    held = null;
    await page.locator("#rparchive").click();
    await page.locator("#rparchivego").click();
    if (!(await until(() => held))) throw new Error("nothing was sent");
  };
  const untouched = async () => {
    if ((await text("#rparchive")) !== "Archive" || (await page.locator("#rparchive").isDisabled())) throw new Error(`beta's button reads ${JSON.stringify(await text("#rparchive"))}`);
    if ((await text('#repopage [data-said="archive"]')) !== "") throw new Error(`beta's page says ${JSON.stringify(await text('#repopage [data-said="archive"]'))}`);
  };
  try {
    await page2("alpha");
    await press();
    await page2("beta");
    await untouched();
    await page2("alpha");
    if ((await text("#rparchive")) !== "Archiving…") throw new Error(`back on alpha while it is archived, its button reads ${JSON.stringify(await text("#rparchive"))}`);
    await page2("beta");
    const read = page.waitForRequest(r => r.method() === "GET" && new URL(r.url()).pathname === "/api/repos");
    await held.fulfill(json({ repo: { id: "alpha", archived: false }, stopped: [], warnings: [] }));
    await read;
    await untouched();
    await page2("alpha");
    await untouched();
    await press();
    await page2("beta");
    await held.fulfill(json({ error: "the disk is full" }, 500));
    const notices = () => page.locator("#notices .ntext").allInnerTexts();
    if (!(await until(async () => (await notices()).includes("alpha: Not archived: the disk is full")))) throw new Error(`the notices are ${JSON.stringify(await notices())}`);
    await untouched();
    await page.locator("#notices button[data-notice]").last().click();
    await page2("alpha");
  } finally { await page.unroute("**/api/repos/*/archive", hold); }
});

console.log("\nremoving it");
await check("Remove says what it deletes and what each box would lose before it asks for the name", async () => {
  await page.locator("#rprm").click();
  if (!(await until(() => visible("#rprmbox .rpcard")))) throw new Error("no Remove dialog");
  const says = await text("#rprmsays");
  if (says !== "This deletes the 2 boxes of alpha and their checkouts from this machine. The repo on GitHub is not touched.") throw new Error(`it says ${JSON.stringify(says)}`);
  if (!(await until(async () => (await text("#rprmfoot")).startsWith("1 box above would lose work")))) throw new Error(`the foot reads ${JSON.stringify(await text("#rprmfoot"))}`);
  const main = await text(`#rprmbox [data-lose="${BOX}"]`);
  if (!main.includes("2 commits not pushed · 3 changes not committed")) throw new Error(`alpha-main reads ${JSON.stringify(main)}`);
  if (!(await visible(`#rprmbox [data-push="${BOX}"]`))) throw new Error("no Push branch for the running box with work");
  if (await page.locator('#rprmbox [data-push="alpha-old"]').count()) throw new Error("Push branch offered for a stopped box with nothing to push");
  if (await text("#rprmgo") !== "Remove alpha and its 2 boxes") throw new Error(`the button reads ${await text("#rprmgo")}`);
  if (!(await visible('#rprmbox [data-rm="archive"]'))) throw new Error("Remove does not offer Archive instead");
});
await check("Remove is armed only by the repo's name typed", async () => {
  if (!(await page.locator("#rprmgo").isDisabled())) throw new Error("armed with nothing typed");
  await page.locator("#rptyped").fill("alph");
  if (!(await page.locator("#rprmgo").isDisabled())) throw new Error("armed by a wrong name");
  await page.locator("#rptyped").fill("alpha");
  if (await page.locator("#rprmgo").isDisabled()) throw new Error("not armed by the name");
});
await check("the name being typed survives the page redrawing under it", async () => {
  // Every stream update redraws the dialog whole; the keystrokes after one must still land.
  await page.locator("#rptyped").fill("alph");
  await page.evaluate(() => renderRepoRemove());
  await page.keyboard.type("a");
  if (await page.locator("#rptyped").inputValue() !== "alpha") throw new Error(`the field reads ${JSON.stringify(await page.locator("#rptyped").inputValue())}`);
  if (await page.locator("#rprmgo").isDisabled()) throw new Error("not armed by the name typed across a redraw");
});
await check("Download is offered beside the box with work, downloads its bundle, says how to open it, and Remove does not wait on it", async () => {
  if (!(await visible(`#rprmbox [data-save="${BOX}"]`))) throw new Error("no Download for the box with commits no remote has");
  if (await text(`#rprmbox [data-save="${BOX}"]`) !== "Download") throw new Error(`it is offered as ${JSON.stringify(await text(`#rprmbox [data-save="${BOX}"]`))}`);
  if (await page.locator('#rprmbox [data-save="alpha-old"]').count()) throw new Error("Download offered for a box with nothing to save");
  if (!(await text("#rpsavesays")).includes("git clone")) throw new Error(`the offer reads ${JSON.stringify(await text("#rpsavesays"))}`);
  await page.locator(`#rprmbox [data-save="${BOX}"]`).click();
  if (!(await until(() => bundlePosts.length === 1))) throw new Error("nothing was asked of the server");
  if (bundlePosts[0].box !== BOX || bundlePosts[0].method !== "POST") throw new Error(`it asked ${JSON.stringify(bundlePosts)}`);
  if (!(await until(async () => (await text(`#rprmbox [data-save="${BOX}"]`)) === "Saving…"))) throw new Error("the button does not say it is saving");
  if (await page.locator("#rprmgo").isDisabled()) throw new Error("Remove is held while the save is in flight");
  bundleGo = true;
  if (!(await until(() => downloads.length === 1))) throw new Error("the browser was handed no download");
  const file = `${BOX}-2026-12-11-0300.bundle`;
  if (downloads[0].suggestedFilename() !== file) throw new Error(`the download is named ${downloads[0].suggestedFilename()}`);
  const got = fs.readFileSync(await downloads[0].path(), "utf8");
  if (got !== BUNDLE_BYTES) throw new Error(`the file saved holds ${JSON.stringify(got)}`);
  const want = `Saved ${file} where this browser keeps its downloads. It holds the branch feat/enclave. To open it: git clone ${file}`;
  if (!(await until(async () => (await page.locator(`#rprmbox [data-saved="${BOX}"]`).count()) && (await text(`#rprmbox [data-saved="${BOX}"]`)) === want))) {
    throw new Error(`it says ${JSON.stringify(await text(`#rprmbox [data-lose="${BOX}"]`))}`);
  }
  if (await page.locator("#rprmgo").isDisabled()) throw new Error("Remove is not armed after the save");
});
await check("the server refuses to remove a repo with boxes unless its name is sent, naming the box", async () => {
  const r = await page.evaluate(async () => {
    const resp = await fetch("/api/repos/alpha", { method: "DELETE", headers: { "Content-Type": "application/json" }, body: "{}" });
    return { status: resp.status, text: await resp.text() };
  });
  if (r.status !== 400 || !r.text.includes("alpha-main") || !r.text.includes("Type the repo's name")) throw new Error(`it answered ${r.status} ${JSON.stringify(r.text)}`);
  const still = await page.evaluate(async () => (await (await fetch("/api/repos")).json()).map(x => x.id));
  if (!still.includes("alpha")) throw new Error("the refused request removed it anyway");
});
await check("Remove sends the typed name and the server removes the repo and its box", async () => {
  const before = deletes.length;
  await page.locator("#rprmgo").click();
  if (!(await until(() => deletes.length > before))) throw new Error("nothing was sent");
  if (deletes.at(-1) !== JSON.stringify({ name: "alpha" })) throw new Error(`it sent ${deletes.at(-1)}`);
  if (!(await until(async () => !(await page.locator("#rprmbox").count()), 15000))) throw new Error(`the dialog stayed: ${JSON.stringify(await text("#rprmsaid"))}`);
  const ids = await page.evaluate(async () => (await (await fetch("/api/repos")).json()).map(x => x.id));
  if (ids.includes("alpha")) throw new Error(`alpha is still registered: ${ids}`);
  if (fs.existsSync(path.join(home, "places", `${BOX}.json`))) throw new Error("its box's placement is still there");
  if (!(await until(() => visible("#place-fleet.on")))) throw new Error("the page stayed on a repo that is gone");
});
await check("what a removal left behind is said in the page, where it stays until it is closed, and not in a browser dialog", async () => {
  const note = page.locator("#notices .notice .ntext");
  if (!(await until(async () => (await note.count()) === 1))) throw new Error(`no notice; dialogs raised: ${JSON.stringify(dialogs)}`);
  const says = await note.innerText();
  if (!says.startsWith("alpha is removed, but: ") || !says.endsWith(LEFT)) throw new Error(`it says ${JSON.stringify(says)}`);
  if (dialogs.length) throw new Error(`the page raised ${JSON.stringify(dialogs)}`);
  await page.locator("#notices button[data-notice]").click();
  if (!(await until(async () => !(await page.locator("#notices").count())))) throw new Error("Close did not close it");
});

console.log("\nadding a repo");
await check("the dialog lists what the identity reaches, marks what skein has, and filters as you type", async () => {
  // alpha is gone now; beta stays. The list still names Acme/Alpha, so the mark is from the slug.
  await page.evaluate(() => { NX.repoSlugs = [{ id: "alpha", slug: "acme/alpha" }]; });
  await page.locator("#addrepobtn").click();
  if (!(await until(() => visible('#addrepo [data-slug="acme/web"]')))) throw new Error("no list");
  if (listed[0] !== "work") throw new Error(`the listing asked for ${listed}`);
  const rows = await page.locator("#addrepo [data-slug]").evaluateAll(els => els.map(e => [e.dataset.slug, e.querySelector(".aracc").textContent, e.disabled]));
  const want = [["acme/web", "Can push", false], ["acme/infra", "Read only", false], ["Acme/Alpha", "Already added", true]];
  if (JSON.stringify(rows) !== JSON.stringify(want)) throw new Error(`the rows are ${JSON.stringify(rows)}`);
  await page.locator("#arq").fill("infra");
  const left = await page.locator("#addrepo [data-slug]").evaluateAll(els => els.map(e => e.dataset.slug));
  if (JSON.stringify(left) !== JSON.stringify(["acme/infra"])) throw new Error(`the search left ${left}`);
  await page.locator("#arq").fill("");
});
await check("at 390 px each repo in the list is told by its whole name", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  try {
    const rows = await page.locator("#addrepo [data-slug]").evaluateAll(els => els.map(e => {
      const name = e.querySelector(".arslug"), list = document.getElementById("arlist").getBoundingClientRect();
      const words = document.createRange();
      words.selectNodeContents(name);
      const w = words.getBoundingClientRect(), n = name.getBoundingClientRect();
      const inside = o => w.left >= o.left - 1 && w.right <= o.right + 1 && w.top >= o.top - 1 && w.bottom <= o.bottom + 1;
      return { slug: name.textContent, wide: Math.round(w.width), room: Math.round(n.width), whole: w.width > 0 && inside(n) && inside(e.getBoundingClientRect()) && w.right <= list.right };
    }));
    if (rows.length !== 3 || rows.some(r => !r.whole)) throw new Error(`the names are ${JSON.stringify(rows)}`);
  } finally { await page.setViewportSize({ width: 1440, height: 900 }); }
});
await check("adding a picked repo sends its identity, and no credential for one the App reached, then makes and opens its first box", async () => {
  if (!(await page.locator("#argo").isDisabled())) throw new Error("Add is pressable with nothing picked");
  await page.locator('#addrepo [data-slug="acme/web"]').click();
  if (!(await text("#arsummary")).startsWith("acme/web · as work · can push")) throw new Error(`the summary reads ${await text("#arsummary")}`);
  await page.locator("#argo").click();
  if (!(await until(() => addPosts.length === 1))) throw new Error("nothing was added");
  if (JSON.stringify(addPosts[0]) !== JSON.stringify({ source: "https://github.com/acme/web.git", identity: "work" })) throw new Error(`it sent ${JSON.stringify(addPosts[0])}`);
  if (!(await until(() => boxCreates.length === 1))) throw new Error("no box was made");
  if (boxCreates[0].box !== "web-quiet-lynx" || JSON.stringify(boxCreates[0].body) !== JSON.stringify({ repo: "web" })) throw new Error(`the box made was ${JSON.stringify(boxCreates[0])}`);
  if (!(await until(async () => !(await visible("#addrepo .rpcard")), 10000))) throw new Error("the dialog did not close when the box was up");
  // The dialog closes, then the box list is read again, then the box is opened: waited for, not read at once.
  if (!(await until(() => page.evaluate(() => NX.tabs.includes("web-quiet-lynx") && NX.place === "box")))) throw new Error("the new box was not opened");
});
await check("a failed clone says why, and carrying on does not make the repository twice", async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="create"]').click();
  await page.locator("#arname").fill("fresh");
  await page.locator("#arboxname").fill("first");
  refuseAdd = 1;
  await page.locator("#argo").click();
  if (!(await until(async () => (await page.locator('#addrepo .arstep.failed[data-step="clone"]').count()) === 1))) throw new Error("the clone step did not fail on screen");
  if (!(await text('#addrepo [data-step="clone"]')).includes("could not resolve host")) throw new Error(`the step reads ${await text('#addrepo [data-step="clone"]')}`);
  if (!(await page.locator('#addrepo .arstep.done[data-step="create"]').count())) throw new Error("the make step is not drawn done");
  if (await text("#argo") !== "Carry on") throw new Error(`the button reads ${await text("#argo")}`);
  await page.locator("#argo").click();
  if (!(await until(() => boxCreates.length === 2, 10000))) throw new Error("carrying on made no box");
  if (createPosts.length !== 1) throw new Error(`the repository was made ${createPosts.length} times`);
  if (JSON.stringify(createPosts[0]) !== JSON.stringify({ identity: "work", owner: "", name: "fresh", private: true })) throw new Error(`the make sent ${JSON.stringify(createPosts[0])}`);
  if (JSON.stringify(addPosts.at(-1)) !== JSON.stringify({ source: "https://github.com/wk/fresh.git", identity: "work", credential: "work-pat" })) throw new Error(`the add sent ${JSON.stringify(addPosts.at(-1))}`);
  if (boxCreates[1].box !== "fresh-first") throw new Error(`the box made was ${boxCreates[1].box}`);
});
const nothingFailed = async when => {
  const failed = await page.locator("#addrepo .arstep.failed").allInnerTexts();
  if (failed.length || (await text("#argo")) !== "Add repo and start box") throw new Error(`with ${when} it still says ${JSON.stringify(failed)}, and the button ${await text("#argo")}`);
};
// SKEIN-2123. What would make it fail: the old reason kept beside another URL, or forgotten for a word
// typed about the first box, which is no other repo.
await check("a failed clone's reason goes when another URL is typed, and stays for a new box name", async () => {
  await until(async () => !(await visible("#addrepo .rpcard")), 10000);
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="paste"]').click();
  await page.locator("#arpaste").fill("https://git.example.com/a/one.git");
  // Nothing has looked at a pasted URL, and a remote off GitHub is one skein has nothing to push with.
  if (!/ · read only/.test(await text("#arsummary"))) throw new Error(`the summary reads ${await text("#arsummary")}`);
  refuseAdd = 1;
  // Enter in the field is Add. What would make this fail: the key taken for nothing.
  await page.locator("#arpaste").press("Enter");
  const failed = page.locator('#addrepo .arstep.failed[data-step="clone"]');
  if (!(await until(async () => (await failed.count()) === 1))) throw new Error("the clone step did not fail on screen");
  await page.locator("#arboxname").fill("first");
  if ((await failed.count()) !== 1) throw new Error("a box name typed took the reason away");
  await page.locator("#arpaste").fill("https://git.example.com/a/two.git");
  await nothingFailed("another URL");
  await page.locator('#addrepo [data-ar="close"]').first().click();
});
// SKEIN-2137. What would make it fail: the refusal drawn as one run of text, its command in it.
await check("a refusal that gives a command shows it whole, with a Copy that copies it", async () => {
  await until(async () => !(await visible("#addrepo .rpcard")), 10000);
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="paste"]').click();
  await page.locator("#arpaste").fill("https://git.example.com/b/tools.git");
  const command = "sbx exec skein-fleet skein add 'https://git.example.com/b/tools.git' --id tools-2";
  const usual = refuseAddSays;
  refuseAddSays = `the repo id "tools" is another's.\n  It needs another id:\n    ${command}`;
  refuseAdd = 1;
  await page.locator("#argo").click();
  try {
    if (!(await until(async () => await visible("#addrepo #arcommand")))) throw new Error("no command is drawn");
  } finally { refuseAddSays = usual; }
  const shown = await text("#addrepo #arcommand");
  if (shown !== command) throw new Error(`the command reads ${shown}`);
  const said = await text('#addrepo .arstep.failed[data-step="clone"]');
  if (!said.includes("is another's") || said.split(command).length !== 2) throw new Error(`the step reads ${said}`);
  const copy = page.locator("#addrepo .rpcmd [data-copy]");
  if ((await copy.getAttribute("data-copy")) !== command) throw new Error("Copy holds something else");
  await copy.click();
  if (!(await until(async () => (await copy.innerText()) === "Copied"))) throw new Error("Copy did nothing");
  if ((await page.evaluate(() => navigator.clipboard.readText())) !== command) throw new Error("it says Copied, and the clipboard holds something else");
  // SKEIN-2163: as on a page served over plain http, which has no clipboard. Fails on: "Copied" said.
  await page.evaluate(() => { Object.defineProperty(navigator, "clipboard", { value: undefined, configurable: true }); getSelection().removeAllRanges(); });
  try {
    await page.evaluate(() => { document.querySelector("#addrepo .rpcmd [data-copy]").textContent = "Copy"; });
    await copy.click();
    if ((await page.evaluate(() => String(getSelection()))) !== command) throw new Error("with no clipboard, the command is not selected");
    if ((await copy.innerText()) !== "Copy") throw new Error(`with no clipboard, it says ${await copy.innerText()}`);
  } finally { await page.evaluate(() => { delete navigator.clipboard; }); }
  await page.locator('#addrepo [data-ar="close"]').first().click();
});
// SKEIN-2140. What would make it fail: the dialog emptied as it closes, so Escape pressed by mistake
// loses a first task; or Cancel leaving what was given up on for the next opening.
await check("what was typed is there again after Escape, and gone after Cancel", async () => {
  await until(async () => !(await visible("#addrepo .rpcard")), 10000);
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="paste"]').click();
  await page.locator("#arpaste").fill("https://git.example.com/a/kept.git");
  await page.locator("#artask").fill("Port the login page.");
  await page.keyboard.press("Escape");
  if (!(await until(async () => !(await visible("#addrepo .rpcard"))))) throw new Error("Escape did not close the dialog");
  await page.locator("#addrepobtn").click();
  if (!(await visible("#arpaste"))) throw new Error("it opened on another way to add a repo");
  const now = [await page.locator("#arpaste").inputValue(), await page.locator("#artask").inputValue()];
  if (JSON.stringify(now) !== JSON.stringify(["https://git.example.com/a/kept.git", "Port the login page."])) throw new Error(`it holds ${JSON.stringify(now)}`);
  await page.locator('#addrepo .rpcfoot [data-ar="close"]').click();
  await page.locator("#addrepobtn").click();
  if (await visible("#arpaste")) throw new Error("after Cancel it opened on the way given up on");
  if (await page.locator("#artask").inputValue() !== "") throw new Error("after Cancel it kept the first task");
  await page.locator('#addrepo .rpcfoot [data-ar="close"]').click();
});
// SKEIN-2140. What would make it fail: a name the server refuses for the first box found out only
// once the repo has been added.
await check("a first box's name the server would refuse is said as it is typed, and Add waits", async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="paste"]').click();
  await page.locator("#arpaste").fill("https://git.example.com/a/one.git");
  await page.locator("#arboxname").fill("Bad Name");
  if (!(await until(() => visible("#arboxprob")))) throw new Error("nothing is said of the name");
  if (!(await text("#arboxprob")).startsWith("A box's name is lowercase letters, digits and dashes")) throw new Error(`it says ${await text("#arboxprob")}`);
  if (!(await page.locator("#argo").isDisabled())) throw new Error("Add is pressable");
  await page.locator("#arboxname").fill("good-name");
  if (await visible("#arboxprob") || await page.locator("#argo").isDisabled()) throw new Error("a good name is refused");
  await page.locator('#addrepo .rpcfoot [data-ar="close"]').click();
});
// SKEIN-2163. What would make it fail: the list of what an identity reaches asked for once in the
// page's life, so a failure, or a repo made on GitHub since, stays until a reload.
await check("what an identity reaches is asked again each time the dialog opens", async () => {
  const fail = route => route.fulfill(json({ error: "no route to host" }, 502));
  await page.route("**/api/github/repos*", fail);
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="github"]').click();
  if (!(await until(async () => (await text("#arlist")).includes("GitHub could not be asked: no route to host")))) throw new Error(`the list says ${JSON.stringify(await text("#arlist"))}`);
  await page.locator('#addrepo .rpcfoot [data-ar="close"]').click();
  await page.unroute("**/api/github/repos*", fail);
  await page.locator("#addrepobtn").click();
  if (!(await until(() => visible('#addrepo [data-slug="acme/web"]')))) throw new Error(`opened again, the list says ${JSON.stringify(await text("#arlist"))}`);
  await page.locator('#addrepo .rpcfoot [data-ar="close"]').click();
});
// SKEIN-2163. What would make it fail: a start whose act went with a restart of skein asked after
// again at each Carry on, rather than started again.
await check("carrying on after skein forgot the start starts the box again", async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="paste"]').click();
  await page.locator("#arpaste").fill("https://git.example.com/a/one.git");
  const creates = boxCreates.length;
  const forgot = route => route.fulfill(json({ error: "no such act" }, 404));
  await page.route("**/api/acts/*", forgot);
  await page.locator("#argo").click();
  if (!(await until(async () => (await page.locator('#addrepo .arstep.failed[data-step="agent"]').count()) === 1))) throw new Error("the lost start is not said");
  await page.unroute("**/api/acts/*", forgot);
  await page.locator("#argo").click();
  if (!(await until(() => boxCreates.length === creates + 2))) throw new Error(`carrying on made ${boxCreates.length - creates - 1} more creates`);
  if (JSON.stringify(boxCreates.at(-1).body) !== JSON.stringify({ repo: "web", again: true })) throw new Error(`it sent ${JSON.stringify(boxCreates.at(-1))}`);
  if (!(await until(async () => !(await visible("#addrepo .rpcard")), 10000))) throw new Error("the dialog did not close when the box was up");
});
// SKEIN-2140. What would make it fail: Carry on after a failed start making a second box beside the
// one that failed, or asking for that one as a new box, which the server refuses once the start left
// anything of it; or a first task changed since not sent.
await check("carrying on after a failed start starts that box again, with what was changed since", async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="paste"]').click();
  await page.locator("#arpaste").fill("https://git.example.com/a/one.git");
  await page.locator("#artask").fill("Look around.");
  const creates = boxCreates.length;
  const failedStart = async n => {
    if (!(await until(() => boxCreates.length === creates + n))) throw new Error(`${boxCreates.length - creates} creates, want ${n}`);
    if (!(await until(async () => (await page.locator('#addrepo .arstep.failed[data-step="agent"]').count()) === 1))) throw new Error("the failed start is not said");
  };
  failStart = true;
  try {
    await page.locator("#argo").click();
    await failedStart(1);
    suggested = "loud-otter";
    await page.locator("#argo").click();
    await failedStart(2);
    await page.locator("#artask").fill("Look around twice.");
    await page.locator("#argo").click();
    await failedStart(3);
  } finally { failStart = false; suggested = "quiet-lynx"; }
  const want = [
    { box: "web-quiet-lynx", body: { repo: "web", task: "Look around." } },
    { box: "web-quiet-lynx", body: { repo: "web", again: true } },
    { box: "web-quiet-lynx", body: { repo: "web", task: "Look around twice." } },
  ];
  if (JSON.stringify(boxCreates.slice(creates)) !== JSON.stringify(want)) throw new Error(`it asked for ${JSON.stringify(boxCreates.slice(creates))}`);
  await page.locator('#addrepo .rpcfoot [data-ar="close"]').click();
});
// SKEIN-2072. Both adds are refused, so neither makes a box. What would make it fail: the repository
// made for the first choice sent whatever is chosen after it.
await check("after a repository is made and its clone fails, another repo chosen is the one added", async () => {
  await until(async () => !(await visible("#addrepo .rpcard")), 10000);
  const makes = createPosts.length, adds = addPosts.length;
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="create"]').click();
  await page.locator("#arname").fill("fresh");
  refuseAdd = 2;
  await page.locator("#argo").click();
  if (!(await until(async () => (await page.locator('#addrepo .arstep.failed[data-step="clone"]').count()) === 1))) throw new Error("the clone step did not fail on screen");
  await page.locator('#arseg [data-armode="github"]').click();
  // SKEIN-2097. What would make this fail: the failure forgotten and its step still under way.
  const going = await page.locator("#addrepo .arstep.doing").allInnerTexts();
  if (going.length) throw new Error(`nothing is running, and a step reads as running: ${JSON.stringify(going)}`);
  await page.locator('#addrepo [data-slug="acme/web"]').click();
  if (await page.locator('#addrepo [data-step="create"]').count()) throw new Error("a repo picked from GitHub is said to be made there first");
  await page.locator("#argo").click();
  if (!(await until(() => addPosts.length === adds + 2))) throw new Error("nothing was added");
  if (addPosts.at(-1).source !== "https://github.com/acme/web.git") throw new Error(`with acme/web chosen it added ${JSON.stringify(addPosts.at(-1))}`);
  if (createPosts.length !== makes + 1) throw new Error(`the repository was made ${createPosts.length - makes} times`);
  if (!(await until(async () => (await page.locator('#addrepo .arstep.failed[data-step="clone"]').count()) === 1))) throw new Error("the second refusal is not said");
  // SKEIN-2123. What would make this fail: the reason acme/web was not cloned said of acme/infra.
  await page.locator('#addrepo [data-slug="acme/infra"]').click();
  await nothingFailed("acme/infra chosen");
  await page.locator('#addrepo [data-ar="close"]').first().click();
});
await check("a repo only on this machine is armed by a name the server takes, and a copy by a git URL", async () => {
  await until(async () => !(await visible("#addrepo .rpcard")), 10000);
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  if (!(await text("#arlocal")).includes("Kept on this machine and nowhere else")) throw new Error(`it says ${await text("#arlocal")}`);
  if (!(await page.locator("#argo").isDisabled())) throw new Error("Add is pressable with no name");
  await page.locator("#arlname").fill(".hidden");
  if (!(await text("#arlocalprob")).includes("does not start with")) throw new Error(`a name the server refuses reads ${await text("#arlocalprob")}`);
  if (!(await page.locator("#argo").isDisabled())) throw new Error("Add is pressable with a name the server refuses");
  await page.locator("#arlname").fill("notes");
  if (await page.locator("#argo").isDisabled()) throw new Error("Add is off for an empty repo with a good name");
  await page.locator('#arstart [data-arstart="copy"]').click();
  if (!(await page.locator("#argo").isDisabled())) throw new Error("a copy is armed with nothing to copy");
  await page.locator("#arcopy").fill("/home/agent/code");
  if (!(await text("#arlocalprob")).includes("path on a machine")) throw new Error(`a path reads ${await text("#arlocalprob")}`);
  await page.locator("#arcopy").fill("https://github.com/acme/web.git");
  if (await page.locator("#argo").isDisabled()) throw new Error("a copy of a git URL is not armed");
  await page.locator('#arstart [data-arstart="folder"]').click();
  if (!(await page.locator("#argo").isDisabled())) throw new Error("a folder start is armed with no folder chosen");
  await page.locator('#arstart [data-arstart="empty"]').click();
});
await check("adding it empty sends `local` and no identity, the server makes it, and its first box is made", async () => {
  if (await text("#arsummary") !== "notes · only on this machine · no GitHub token") throw new Error(`the summary reads ${await text("#arsummary")}`);
  const steps = await page.locator("#addrepo .arstep").evaluateAll(els => els.map(e => e.dataset.step));
  if (JSON.stringify(steps) !== JSON.stringify(["clone", "box", "agent"])) throw new Error(`the steps are ${steps}`);
  if (!(await text('#addrepo [data-step="clone"]')).includes("Make it on this machine")) throw new Error(`the first step reads ${await text('#addrepo [data-step="clone"]')}`);
  const posts = addPosts.length, creates = boxCreates.length;
  await page.locator("#argo").click();
  if (!(await until(() => addPosts.length === posts + 1))) throw new Error("nothing was added");
  if (JSON.stringify(addPosts.at(-1)) !== JSON.stringify({ local: { name: "notes", start: "empty" } })) throw new Error(`it sent ${JSON.stringify(addPosts.at(-1))}`);
  if (!(await until(() => boxCreates.length === creates + 1, 15000))) throw new Error(`no box was made: ${await text("#addrepo .arside").catch(() => "")}`);
  if (boxCreates.at(-1).box !== "notes-quiet-lynx" || JSON.stringify(boxCreates.at(-1).body) !== JSON.stringify({ repo: "notes" })) throw new Error(`the box made was ${JSON.stringify(boxCreates.at(-1))}`);
  const rec = await page.evaluate(async () => (await (await fetch("/api/repos")).json()).find(x => x.id === "notes"));
  if (!rec || rec.machine_only !== true || rec.source !== "" || rec.slug !== "") throw new Error(`the server has ${JSON.stringify(rec)}`);
  if (git(["--git-dir", path.join(home, "repos", "notes", "master"), "rev-list", "--count", "main"]) !== "1") throw new Error("its master copy has no first commit");
  if (!(await until(async () => !(await visible("#addrepo .rpcard")), 10000))) throw new Error("the dialog did not close when the box was up");
});
await check("a first task typed for the first box is sent with its create, as typed", async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  await page.locator("#arlname").fill("tasks");
  const typed = 'Fix the "$(whoami)" bug,\nthen say what changed.';
  await page.locator("#artask").fill(`  ${typed}\n`);
  if (await page.locator("#artask").getAttribute("maxlength") !== "2000") throw new Error("the field does not stop at the server's limit");
  const creates = boxCreates.length;
  await page.locator("#argo").click();
  if (!(await until(() => boxCreates.length === creates + 1, 15000))) throw new Error(`no box was made: ${await text("#addrepo .arside").catch(() => "")}`);
  if (JSON.stringify(boxCreates.at(-1).body) !== JSON.stringify({ repo: "tasks", task: typed })) throw new Error(`the create sent ${JSON.stringify(boxCreates.at(-1).body)}`);
  if (!(await until(async () => !(await visible("#addrepo .rpcard")), 10000))) throw new Error("the dialog did not close when the box was up");
  // The next dialog starts with the field empty, so the next box is not given this box's task.
  await page.locator("#addrepobtn").click();
  if (await page.locator("#artask").inputValue() !== "") throw new Error("the next dialog kept the last first task");
  await page.keyboard.press("Escape");
  if (!(await until(async () => !(await visible("#addrepo .rpcard"))))) throw new Error("Escape did not close the dialog");
});
await check("a folder's files go to skein a file at a time, without its .git, and the repo is made from them", async () => {
  const picked = path.join(root, "pick", "site");
  fs.mkdirSync(path.join(picked, "src"), { recursive: true });
  fs.mkdirSync(path.join(picked, ".git"));
  fs.writeFileSync(path.join(picked, "README.md"), "hello\n");
  fs.writeFileSync(path.join(picked, "src", "main.rs"), "fn main() {}\n");
  fs.writeFileSync(path.join(picked, ".git", "config"), "[core]\n");
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  await page.locator("#arlname").fill("site");
  await page.locator('#arstart [data-arstart="folder"]').click();
  await page.locator("#arfolder").setInputFiles(picked);
  if (!(await until(async () => (await text("#arfoldersays")).startsWith("2 files")))) throw new Error(`the folder reads ${JSON.stringify(await text("#arfoldersays"))}`);
  if (!(await text("#arfoldersays")).includes("1 under .git left out")) throw new Error(`the folder reads ${JSON.stringify(await text("#arfoldersays"))}`);
  const steps = await page.locator("#addrepo .arstep").evaluateAll(els => els.map(e => e.dataset.step));
  if (steps[0] !== "upload") throw new Error(`the steps are ${steps}`);
  const posts = addPosts.length, creates = boxCreates.length;
  await page.locator("#argo").click();
  if (!(await until(() => addPosts.length === posts + 1, 15000))) throw new Error(`nothing was added: ${await text("#addrepo .arside").catch(() => "")}`);
  const sent = addPosts.at(-1);
  if (!sent.local || sent.local.name !== "site" || sent.local.start !== "folder" || !sent.local.upload || Object.keys(sent).length !== 1) throw new Error(`it sent ${JSON.stringify(sent)}`);
  if (JSON.stringify(folderSends.map(f => f.name).sort()) !== JSON.stringify(["README.md", "src/main.rs"])) throw new Error(`the files sent were ${JSON.stringify(folderSends)}`);
  if (folderSends.some(f => f.ticket !== sent.local.upload)) throw new Error("the add names a ticket the files did not go up under");
  if (!(await until(() => boxCreates.length === creates + 1, 15000))) throw new Error(`no box was made: ${await text("#addrepo .arside").catch(() => "")}`);
  const files = git(["--git-dir", path.join(home, "repos", "site", "master"), "ls-tree", "-r", "--name-only", "main"]).split("\n").sort();
  if (JSON.stringify(files) !== JSON.stringify(["README.md", "src/main.rs"])) throw new Error(`its first commit holds ${JSON.stringify(files)}`);
  if (fs.existsSync(path.join(home, "repo-folders", sent.local.upload))) throw new Error("the uploaded files were kept after the repo was made");
  if (!(await until(async () => !(await visible("#addrepo .rpcard")), 10000))) throw new Error("the dialog did not close when the box was up");
});
await check("a script in the folder is executable in the repo's first commit, and the dialog says which files are", async () => {
  // Modes on this disk that the browser cannot see: the script is not executable here and the
  // plain file is, so what the first commit holds can only have come from the `#!` line.
  const picked = path.join(root, "pick", "tools");
  fs.mkdirSync(picked, { recursive: true });
  fs.writeFileSync(path.join(picked, "run.sh"), "#!/bin/sh\necho hi\n", { mode: 0o644 });
  fs.writeFileSync(path.join(picked, "plain.txt"), "words\n", { mode: 0o755 });
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  await page.locator("#arlname").fill("tools");
  await page.locator('#arstart [data-arstart="folder"]').click();
  if (!(await until(async () => (await text("#arstartsays")).includes("a file that starts with #! is made executable and no other is")))) throw new Error(`the folder start says ${JSON.stringify(await text("#arstartsays"))}`);
  await page.locator("#arfolder").setInputFiles(picked);
  if (!(await until(async () => (await text("#arfoldersays")).startsWith("2 files")))) throw new Error(`the folder reads ${JSON.stringify(await text("#arfoldersays"))}`);
  const posts = addPosts.length, creates = boxCreates.length;
  await page.locator("#argo").click();
  if (!(await until(() => addPosts.length === posts + 1, 15000))) throw new Error(`nothing was added: ${await text("#addrepo .arside").catch(() => "")}`);
  if (!(await until(() => boxCreates.length === creates + 1, 15000))) throw new Error(`no box was made: ${await text("#addrepo .arside").catch(() => "")}`);
  const modes = git(["--git-dir", path.join(home, "repos", "tools", "master"), "ls-tree", "-r", "--format=%(objectmode) %(path)", "main"]).split("\n").sort();
  if (JSON.stringify(modes) !== JSON.stringify(["100644 plain.txt", "100755 run.sh"])) throw new Error(`its first commit holds ${JSON.stringify(modes)}`);
  if (!(await until(async () => !(await visible("#addrepo .rpcard")), 10000))) throw new Error("the dialog did not close when the box was up");
});
await check("a folder larger than skein takes is refused in the dialog with the limit, and none of it is sent", async () => {
  // One byte over, in a file with no blocks: it costs this disk nothing.
  const picked = path.join(root, "pick", "huge");
  fs.mkdirSync(picked, { recursive: true });
  fs.writeFileSync(path.join(picked, "video.bin"), "");
  fs.truncateSync(path.join(picked, "video.bin"), 2 * 1024 * 1024 * 1024 + 1);
  fs.writeFileSync(path.join(picked, "README.md"), "hello\n");
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  await page.locator("#arlname").fill("huge");
  await page.locator('#arstart [data-arstart="folder"]').click();
  await page.locator("#arfolder").setInputFiles(picked);
  if (!(await until(() => visible("#arfolderbig")))) throw new Error(`nothing says the folder is too large: ${JSON.stringify(await text("#arfoldersays"))}`);
  const says = await text("#arfolderbig");
  if (!says.startsWith("This folder is 2049 MB, and skein takes at most 20000 files and 2048 MB for a new repo")) throw new Error(`it reads ${JSON.stringify(says)}`);
  if (!(await page.locator("#argo").isDisabled())) throw new Error("Add is armed for a folder skein will refuse");
  if (await page.locator("#arlocalprob").count()) throw new Error("the refusal is said twice");
  if (folderSends.some(f => f.name === "video.bin")) throw new Error("part of a refused folder was sent");
  // A folder that fits, chosen instead, arms Add again.
  const small = path.join(root, "pick", "small");
  fs.mkdirSync(small, { recursive: true });
  fs.writeFileSync(path.join(small, "a.txt"), "a\n");
  await page.locator("#arfolder").setInputFiles(small);
  if (!(await until(async () => !(await visible("#arfolderbig")) && !(await page.locator("#argo").isDisabled())))) throw new Error("a folder that fits did not arm Add");
  await page.keyboard.press("Escape");
  if (!(await until(async () => !(await visible("#addrepo .rpcard"))))) throw new Error("Escape did not close the dialog");
});
// A folder part-sent, then given up on: what was sent is gone from the server at once (SKEIN-1690).
const partSent = async name => {
  const picked = path.join(root, "pick", name);
  fs.mkdirSync(picked, { recursive: true });
  for (const f of ["a.txt", "b.txt", "c.txt"]) fs.writeFileSync(path.join(picked, f), `${f}\n`);
  const from = folderSends.length;
  refuseFolderSend = from + 2;
  await page.locator("#arfolder").setInputFiles(picked);
  if (!(await until(async () => (await text("#arfoldersays")).startsWith("3 files")))) throw new Error(`the folder reads ${JSON.stringify(await text("#arfoldersays"))}`);
  await page.locator("#argo").click();
  // Waited for past the refused file, since a failure drawn before this one would read the same.
  const stopped = async () => folderSends.length >= from + 2 && !(await page.locator("#argo").isDisabled())
    && (await page.locator('#addrepo .arstep.failed[data-step="upload"]').count()) === 1;
  if (!(await until(stopped))) throw new Error(`the upload did not stop: ${await text("#addrepo .arside").catch(() => "")}`);
  refuseFolderSend = 0;
  const { ticket, name: first } = folderSends[from];
  if (!fs.existsSync(path.join(home, "repo-folders", ticket, first))) throw new Error("the file sent before the refusal is not on the server, so nothing here tests its removal");
  return { ticket, from };
};
const forgotten = async ({ ticket, from }) => {
  if (!(await until(() => !fs.existsSync(path.join(home, "repo-folders", ticket))))) throw new Error(`the part-sent folder ${ticket} is still on the server`);
  if (!folderSends.slice(from).some(f => f.method === "DELETE" && f.ticket === ticket)) throw new Error(`no DELETE was sent for ${ticket}: ${JSON.stringify(folderSends.slice(from))}`);
};
await check("a folder part-sent and then another chosen is removed from the server at once", async () => {
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  await page.locator("#arlname").fill("halfway");
  await page.locator('#arstart [data-arstart="folder"]').click();
  const sent = await partSent("halfway-one");
  const other = path.join(root, "pick", "halfway-two");
  fs.mkdirSync(other, { recursive: true });
  fs.writeFileSync(path.join(other, "z.txt"), "z\n");
  await page.locator("#arfolder").setInputFiles(other);
  await forgotten(sent);
});
await check("a folder part-sent and then the dialog closed is removed from the server at once", async () => {
  const sent = await partSent("halfway-three");
  await page.locator('#addrepo .rpcfoot [data-ar="close"]').click();
  if (!(await until(async () => !(await visible("#addrepo .rpcard"))))) throw new Error("Cancel did not close the dialog");
  await forgotten(sent);
  if (fs.existsSync(path.join(home, "repos", "halfway"))) throw new Error("a repo was made from a folder given up on");
});
await check("its page says it lives only on this machine, asks for no identity, and Remove says its master copy stays", async () => {
  if (!(await until(async () => (await railHas('.rrepo[data-repo="notes"] .rn')) > 0))) throw new Error("the rail does not list notes");
  await page.locator('#railbody .rrepo[data-repo="notes"] .rn').click();
  if (!(await until(async () => (await visible("#rplocalsays")) && (await text("#rpsub")).includes("only on this machine")))) throw new Error(`the page reads ${JSON.stringify(await text("#rpsub").catch(() => ""))}`);
  if ((await text("#rpsub")).includes("identity")) throw new Error(`it speaks of an identity: ${await text("#rpsub")}`);
  if (await page.locator('#repopage [data-row="identity"]').count()) throw new Error("it has a GitHub identity row");
  if (await page.locator("#repopage .phead a").count()) throw new Error("it offers Open on GitHub");
  // Started empty, it names no copy; a one-time copy names where it came from (SKEIN-1674).
  if (await page.locator('#repopage [data-row="copied_from"]').count()) throw new Error("an empty start names a copy");
  await page.locator("#rprm").click();
  if (!(await until(() => visible("#rprmbox .rpcard")))) throw new Error("no Remove dialog");
  if (!(await text("#rprmsays")).endsWith("Its master copy, with everything its boxes pushed, stays on this machine.")) throw new Error(`Remove says ${JSON.stringify(await text("#rprmsays"))}`);
  await page.keyboard.press("Escape");
  if (await visible("#rprmbox .rpcard")) throw new Error("Escape did not close it");
  notesCopiedFrom = "https://git.example.test/upstream";
  await page.locator('#railbody .rrepo[data-repo="notes"] .rn').click();
  if (!(await until(async () => (await page.locator("#rpcopiedfrom").count()) > 0))) throw new Error("a one-time copy's page does not say where it came from");
  if (await text("#rpcopiedfrom") !== notesCopiedFrom) throw new Error(`it says it was copied from ${await text("#rpcopiedfrom")}`);
  notesCopiedFrom = "";
});

await check("its page gives it a GitHub identity in full, for reading only, or none, and the server records each", async () => {
  const rec = () => page.evaluate(async () => (await (await fetch("/api/repos")).json()).find(x => x.id === "notes"));
  const said = async () => (await page.locator("#rplidsays").count()) ? text("#rplidsays") : "";
  // The check above left notes on screen, so this click reads its record again while the choice
  // below is saved. That read is taken now and answered after the save (a loaded box once did it by
  // accident, SKEIN-1779): the page must not draw the older record over the save's answer.
  let reads = 0, stale = false;
  const holdRead = async route => {
    if (route.request().method() !== "GET" || reads++) return route.fallback();
    const answer = await route.fetch();
    await new Promise(r => setTimeout(r, 1500));
    await route.fulfill({ response: answer });
    stale = true;
  };
  await page.route("**/api/repos", holdRead);
  await page.locator('#railbody .rrepo[data-repo="notes"] .rn').click();
  if (!(await until(() => visible("#rplid")))) throw new Error("no identity choice on its page");
  if (!(await until(async () => (await page.locator("#rplid").count()) && (await page.locator("#rplid").inputValue({ timeout: 1000 }).catch(() => null)) === "" && !(await page.locator("#rplaccess").count())))) throw new Error("it does not start with none");
  if (!(await said()).includes("no GitHub token")) throw new Error(`none says ${JSON.stringify(await said())}`);
  await page.locator("#rplid").selectOption("work");
  if (!(await until(async () => { const r = await rec(); return r.identity === "work" && !r.identity_reads_only; }))) throw new Error(`the server has ${JSON.stringify(await rec())}`);
  if (!(await until(() => stale))) throw new Error("the held read of the record was never answered");
  await page.unroute("**/api/repos", holdRead);
  if (!(await until(async () => (await said()).startsWith("Its boxes act as work, as a GitHub repo's boxes would")))) throw new Error(`in full says ${JSON.stringify(await said())}`);
  if (!(await until(async () => (await visible("#rplaccess")) && (await page.locator("#rplaccess").inputValue({ timeout: 1000 }).catch(() => null)) === "full"))) throw new Error("in full is not shown as in full");
  await page.locator("#rplaccess").selectOption("read");
  if (!(await until(async () => { const r = await rec(); return r.identity === "work" && r.identity_reads_only === true; }))) throw new Error(`the server has ${JSON.stringify(await rec())}`);
  if (!(await until(async () => (await said()).includes("They cannot push to GitHub")))) throw new Error(`reading only says ${JSON.stringify(await said())}`);
  // Drawn again from the server's record, not from what was picked.
  await page.locator('#railbody .rrepo[data-repo="alpha"] .rn').click();
  if (!(await until(async () => !(await page.locator("#rplid").count())))) throw new Error("a GitHub repo's page offers a machine-only repo's identity choice");
  await page.locator('#railbody .rrepo[data-repo="notes"] .rn').click();
  if (!(await until(async () => (await visible("#rplaccess")) && (await page.locator("#rplaccess").inputValue({ timeout: 1000 }).catch(() => null)) === "read" && (await page.locator("#rplid").inputValue({ timeout: 1000 }).catch(() => null)) === "work"))) throw new Error("opened again, it does not show work for reading only");
  await page.locator("#rplid").selectOption("");
  if (!(await until(async () => { const r = await rec(); return !r.identity && !r.identity_reads_only; }))) throw new Error(`the server has ${JSON.stringify(await rec())}`);
  if (!(await until(async () => !(await page.locator("#rplaccess").count()) && (await said()).includes("no GitHub token")))) throw new Error(`none again says ${JSON.stringify(await said())}`);
});
// SKEIN-2051.
await check("an identity chosen while one is being saved stays chosen, how much of it too, and each is saved in turn", async () => {
  const posts = [];
  let gate = null;
  const hold = async route => { posts.push(route.request().postDataJSON()); await gate; await route.continue(); };
  await page.route("**/api/repos/notes/settings", hold);
  const said = () => text('#repopage [data-said="local_identity"]');
  let go;
  const held = () => { gate = new Promise(r => { go = r; }); };
  held();
  await page.locator("#rplid").selectOption("work");
  if (!(await until(async () => posts.length === 1 && (await said()) === "saving…"))) throw new Error("the choice did not start saving");
  if ((await page.locator("#rplid").inputValue()) !== "work") throw new Error("the choice is not shown while it is saved");
  await page.locator("#rplid").selectOption("bot");
  go();
  if (!(await until(async () => posts.length === 2 && (await said()) === "Saved."))) throw new Error(`it says ${await said()} after ${JSON.stringify(posts)}`);
  if ((await page.locator("#rplid").inputValue()) !== "bot") throw new Error("the last choice is not shown");
  held();
  await page.locator("#rplaccess").selectOption("read");
  if (!(await until(async () => posts.length === 3 && (await said()) === "saving…"))) throw new Error("reading only did not start saving");
  if ((await page.locator("#rplaccess").inputValue()) !== "read") throw new Error("reading only is not shown while it is saved");
  go();
  if (!(await until(async () => (await said()) === "Saved."))) throw new Error(`it says ${await said()}`);
  if (JSON.stringify(posts.map(p => [p.identity, p.identity_reads_only])) !== JSON.stringify([["work", false], ["bot", false], ["bot", true]])) throw new Error(`it sent ${JSON.stringify(posts)}`);
  await page.locator("#rplid").selectOption("");
  if (!(await until(async () => posts.length === 4 && (await said()) === "Saved."))) throw new Error("it did not go back to none");
  await page.unroute("**/api/repos/notes/settings", hold);
});

// ---- a repo only on this machine, against the real route (moved from addlocal.mjs) ----
// What the master copy's own config says for `key`, read as a file and never as git in it.
const guard = (master, key) => {
  try {
    return execFileSync("git", ["config", "--file", path.join(master, "config"), key], {
      env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
    }).toString().trim();
  } catch { return ""; }
};
const serverRepo = id => page.evaluate(async i => (await (await fetch("/api/repos")).json()).find(x => x.id === i) || null, id);
const openLocal = async name => {
  await until(async () => !(await visible("#addrepo .rpcard")), 10000);
  await page.locator("#addrepobtn").click();
  await page.locator('#arseg [data-armode="local"]').click();
  await page.locator("#arlname").fill(name);
};
// **What would make this fail:** `repos::add_machine_only_repo` making the master copy without
// `receive.denyNonFastForwards` and `receive.denyDeletes`, which is what keeps a box from
// rewriting the only copy of this repo there is.
await check("a repo only on this machine has a master copy that refuses a forced push and a deletion", async () => {
  const master = path.join(home, "repos", "notes", "master");
  const got = [guard(master, "receive.denyNonFastForwards"), guard(master, "receive.denyDeletes")];
  if (JSON.stringify(got) !== JSON.stringify(["true", "true"])) throw new Error(`its master copy says ${JSON.stringify(got)}`);
});
// **What would make this fail:** repo-add.js's `arJson` dropping the body of a refusal for its
// status text (the step then reads "Bad Request"), or the step not drawn failed.
await check("the same name again is refused on the step that failed, in the route's own words, and no box is made", async () => {
  await openLocal("notes");
  const creates = boxCreates.length;
  await page.locator("#argo").click();
  if (!(await until(async () => (await page.locator('#addrepo .arstep.failed[data-step="clone"]').count()) === 1))) throw new Error(`the clone step did not fail: ${await text("#addrepo .arside").catch(() => "")}`);
  if (!(await text('#addrepo [data-step="clone"]')).includes("is already a repo that lives only on this machine")) throw new Error(`the step reads ${await text('#addrepo [data-step="clone"]')}`);
  if (boxCreates.length !== creates) throw new Error("a box was made for a repo that was not added");
  await page.keyboard.press("Escape");
});
// **What would make this fail:** `addRepoLocalBody` not sending `from` for a copy (the server then
// refuses a copy of nothing), or `repos::local` not recording `copied_from`; and, on its page,
// repo.js not drawing `copied_from`.
await check("a one-time copy is made by the real server, which records where it came from, and its page says so", async () => {
  await openLocal("copy");
  await page.locator('#arstart [data-arstart="copy"]').click();
  await page.locator("#arcopy").fill("https://git.example.test/upstream");
  const creates = boxCreates.length;
  await page.locator("#argo").click();
  if (!(await until(() => boxCreates.length === creates + 1, 60000))) throw new Error(`no box was made: ${await text("#addrepo .arside").catch(() => "")}`);
  const rec = await serverRepo("copy");
  if (!rec || rec.machine_only !== true || rec.copied_from !== "https://git.example.test/upstream") throw new Error(`the server has ${JSON.stringify(rec)}`);
  if (git(["--git-dir", path.join(home, "repos", "copy", "master"), "log", "-1", "--format=%s", "main"]) !== "first") throw new Error("its master copy is not the upstream's history");
  await until(async () => !(await visible("#addrepo .rpcard")), 10000);
  if (!(await until(async () => (await railHas('.rrepo[data-repo="copy"] .rn')) > 0))) throw new Error("the rail does not list copy");
  await page.locator('#railbody .rrepo[data-repo="copy"] .rn').click();
  if (!(await until(async () => (await page.locator("#rpcopiedfrom").count()) > 0))) throw new Error("its page does not say where it came from");
  if (await text("#rpcopiedfrom") !== "https://git.example.test/upstream") throw new Error(`its page says ${await text("#rpcopiedfrom")}`);
});
// SKEIN-2051.
await check("a refused save that lands on another repo's page is a notice there, and not said under that repo's setting", async () => {
  let go;
  const gate = new Promise(r => { go = r; });
  let sent = 0;
  const refuse = async route => { sent++; await gate; await route.fulfill({ status: 400, contentType: "text/plain", body: "no such branch" }); };
  await page.route("**/api/repos/notes/settings", refuse);
  await page.locator('#railbody .rrepo[data-repo="notes"] .rn').click();
  if (!(await until(async () => (await text("#repopage h1")) === "notes" && (await visible("#rpbase"))))) throw new Error("notes's page did not open");
  await page.locator("#rpbase").fill("nowhere");
  await page.locator("#rpbase").blur();
  if (!(await until(() => sent === 1))) throw new Error("nothing was sent");
  await page.locator('#railbody .rrepo[data-repo="copy"] .rn').click();
  if (!(await until(async () => (await text("#repopage h1")) === "copy" && (await visible("#rpbase"))))) throw new Error(`copy's page did not open: ${JSON.stringify(await text("#repopage"))}`);
  go();
  const notices = () => page.locator("#notices .ntext").allInnerTexts();
  if (!(await until(async () => (await notices()).includes("In notes's settings: Not saved: no such branch")))) throw new Error(`the notices are ${JSON.stringify(await notices())}`);
  if ((await text('#repopage [data-said="base_branch"]')) !== "") throw new Error(`copy's own row says ${await text('#repopage [data-said="base_branch"]')}`);
  await page.locator("#notices button[data-notice]").last().click();
  await page.unroute("**/api/repos/notes/settings", refuse);
});
// Two adds in a row (SKEIN-1696), on /next's button: the second over the master copy the first's
// removal kept, so the add ends with a note. **What would make this fail:** the button not drawn
// "Adding…" and disabled while the add is in hand (a second press could then send it again), or
// the add's `kept` left out of `AR.notes`.
await check("an add over a removed repo's kept master copy is sent once, says so while it runs and after the dialog closes, and the next add is sent once too", async () => {
  const removed = await page.evaluate(async () => (await fetch("/api/repos/notes", { method: "DELETE", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: "notes" }) })).status);
  if (removed !== 200) throw new Error(`removing notes answered ${removed}`);
  if (!fs.existsSync(path.join(home, "repos", "notes", "master", "HEAD"))) throw new Error("its master copy was not kept");
  for (const [name, kept] of [["notes", true], ["second", false]]) {
    await openLocal(name);
    const posts = addPosts.length;
    let go;
    holdCreate = new Promise(res => { go = res; });
    await page.locator("#argo").click();
    await page.locator("#argo").click({ force: true, timeout: 1000 }).catch(() => {});
    if (!(await until(() => addPosts.length === posts + 1))) throw new Error(`${name} was not added`);
    const waiting = { open: await visible("#addrepo .rpcard"), button: await text("#argo"), off: await page.locator("#argo").isDisabled() };
    if (JSON.stringify(waiting) !== JSON.stringify({ open: true, button: "Adding…", off: true })) throw new Error(`while ${name}'s add was in hand the dialog read ${JSON.stringify(waiting)}`);
    if (kept && !(await until(async () => (await text("#addrepo .arside")).includes("notes was here before")))) throw new Error(`the kept copy is not said: ${await text("#addrepo .arside")}`);
    go(); holdCreate = null;
    if (!(await until(async () => !(await visible("#addrepo .rpcard")), 10000))) throw new Error(`the dialog did not close after ${name}'s box`);
    // What the add ended with outlives the dialog that closed over it (SKEIN-1771).
    if (kept && !(await text("#notices")).includes("notes was here before")) throw new Error(`after the box started the page says ${JSON.stringify(await text("#notices"))}`);
    if (addPosts.length !== posts + 1) throw new Error(`${name} was sent ${addPosts.length - posts} times`);
    if (!(await serverRepo(name))) throw new Error(`the server has no ${name}`);
  }
});

await check("a repo moved here is asked its identity and offered the connection for its gateway, and the server records each", async () => {
  const rec = () => page.evaluate(async () => (await (await fetch("/api/repos")).json()).find(x => x.id === "zeta"));
  await page.locator('#railbody .rrepo[data-repo="zeta"] .rn').click();
  if (!(await until(() => visible("#rpgid")))) throw new Error("no identity pick on its page");
  if (!(await text("#rpgidsays")).startsWith("bot and work can each reach zeta here")) throw new Error(`it says ${JSON.stringify(await text("#rpgidsays"))}`);
  const picks = await page.locator("#rpgid option").evaluateAll(els => els.map(e => e.value));
  if (JSON.stringify(picks) !== JSON.stringify(["", "work", "bot", "__none"])) throw new Error(`the pick offers ${picks}`);
  if (!(await until(() => visible("#rptrackoffer")))) throw new Error("no tracker offer on its page");
  if (!(await text("#rptrackoffer")).includes("tracked at https://plane.example. Ours here is for the same gateway")) throw new Error(`it offers ${JSON.stringify(await text("#rptrackoffer"))}`);

  // No identity is an answer (SKEIN-2031): the server records it, and the page stops warning and
  // still offers the identities. What would make this fail: the choice sent as an identity's id, or
  // the page still warning once none is chosen.
  if (!(await page.locator("#rpgidsays.wait").count())) throw new Error("a repo not chosen for is not a warning");
  await page.locator("#rpgid").selectOption("__none");
  if (!(await until(async () => { const r = await rec(); return r.no_identity === true && !r.identity && !r.identity_note; }))) throw new Error(`the server has ${JSON.stringify(await rec())}`);
  if (!(await until(async () => (await page.locator("#rpgidsays.dim").count()) === 1))) throw new Error(`once none is chosen it says ${JSON.stringify(await text("#rpgidsays"))}`);
  if (await page.locator("#rpgid").inputValue() !== "__none") throw new Error("the pick does not read No identity");

  await page.locator("#rpgid").selectOption("work");
  if (!(await until(async () => { const r = await rec(); return r.identity === "work" && !r.no_identity && !r.identity_note && !(r.identity_candidates || []).length; }))) throw new Error(`the server has ${JSON.stringify(await rec())}`);
  if (!(await until(async () => !(await page.locator("#rpgid").count()) && (await text('#repopage [data-row="identity"]')).includes("work")))) throw new Error("the page still asks once work is chosen");

  await page.locator('#repopage [data-tracker-use="ours"]').click();
  if (!(await until(async () => { const r = await rec(); return r.sync_connection === "ours" && !r.tracker_gateway; }))) throw new Error(`the server has ${JSON.stringify(await rec())}`);
  if (!(await until(async () => !(await page.locator("#rptrackoffer").count())))) throw new Error("the page still offers a connection once one is chosen");
});

// SKEIN-2031. What would make this fail: the page going on saying it acts as the identity that is
// gone (`RP.ids` read only for a repo with none), or words of its own rather than the identities
// page's; or no other choice offered there.
await check("a repo whose identity no longer exists says so on its page, in the identities page's words, and offers another", async () => {
  // zeta acts as work, from the check above; the server's list of identities is read without it.
  const without = async route => {
    const res = await route.fetch();
    const grants = await res.json();
    await route.fulfill({ response: res, json: { ...grants, identities: grants.identities.filter(i => i.id !== "work") } });
  };
  await page.route("**/api/fleet/git-grants", without);
  try {
    await page.evaluate(() => openRepo("zeta"));
    if (!(await until(async () => (await page.locator("#rpgidsays.bad").count()) === 1))) throw new Error(`the row says ${await text('#repopage [data-row="identity"]')}`);
    if (await text("#rpgidsays") !== "Its identity work no longer exists, so its boxes get no GitHub token. Pick another, or No identity.") throw new Error(`it says ${await text("#rpgidsays")}`);
    if ((await text("#rpsub")).includes("acts as")) throw new Error(`its header still says ${await text("#rpsub")}`);
    await page.locator("#rpgid").selectOption("bot");
    if (!(await until(async () => (await text("#rpsub")).includes("acts as bot")))) throw new Error(`once bot is chosen its header says ${await text("#rpsub")}`);
  } finally {
    await page.unroute("**/api/fleet/git-grants", without);
  }
});

// A machine-only repo whose master copy moved a branch backwards (SKEIN-1695), against the real
// server and real git: `second`, made by the check above. A box's clone pushes two branches, the
// server fetches them, then the box rewrites one and deletes the other past the master copy's
// guards, as a box that sets out to can. Each was broken, the suite run, and the check named went
// red: `repos::backwards` fetching with `+refs/heads/*` again (the first: the server reports only
// the deleted branch); `repoMovedBackRows` drawing no branch (all three); repo.js's Check again
// drawing without asking the server (the second: "gone's notice stayed"); Accept sending `now: null`
// (the third: the server refuses it and "the notice stayed").
const genv = { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1",
  GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@e", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@e" };
const gitIn = (dir, args) => execFileSync("git", ["-C", dir, ...args], { env: genv, encoding: "utf8" }).trim();
const backMaster = path.join(home, "repos", "second", "master");
const backMirror = path.join(home, "repos", "second", "mirror");
const backWork = path.join(root, "second-box");
const checkMaster = () => page.evaluate(async () => { const r = await fetch("/api/repos/second/check-master", { method: "POST" }); return { status: r.status, body: await r.text() }; });
const PAST_GUARDS = "--receive-pack=git -c receive.denyNonFastForwards=false -c receive.denyDeletes=false receive-pack";
let backOld = "", backNew = "";
await check("a branch the master copy rewrote and one it deleted are each said on the repo's page, with the command that puts the old tip back", async () => {
  execFileSync("git", ["clone", "-q", backMaster, backWork], { env: genv });
  gitIn(backWork, ["push", "-q", "origin", "main:keep", "main:gone"]);
  const first = await checkMaster();
  if (first.status !== 200 || JSON.parse(first.body).moved_back.length) throw new Error(`the first fetch answered ${first.status} ${first.body}`);
  backOld = gitIn(backMirror, ["rev-parse", "refs/heads/keep"]);
  gitIn(backWork, ["checkout", "-q", "-b", "keep", "origin/keep"]);
  gitIn(backWork, ["commit", "-q", "--amend", "--allow-empty", "-m", "rewritten"]);
  gitIn(backWork, ["push", "-q", PAST_GUARDS, "origin", "+keep:keep", ":gone"]);
  backNew = gitIn(backMaster, ["rev-parse", "refs/heads/keep"]);
  const second = await checkMaster();
  if (second.status !== 200 || JSON.parse(second.body).moved_back.length !== 2) throw new Error(`the second fetch answered ${second.status} ${second.body}`);
  if (gitIn(backMirror, ["rev-parse", "refs/heads/keep"]) !== backOld) throw new Error("the mirror followed the rewrite");
  await page.locator('#railbody .rrepo[data-repo="second"] .rn').click();
  if (!(await until(() => visible("#rpback")))) throw new Error(`no notice on its page: ${await text("#repopage").catch(() => "")}`);
  const keep = await text('#rpback [data-back="keep"]');
  const gone = await text('#rpback [data-back="gone"]');
  if (!keep.startsWith("keep was rewritten in the master copy") || !keep.includes(`does not contain ${backOld.slice(0, 7)}`)) throw new Error(`keep's notice reads ${JSON.stringify(keep)}`);
  if (!gone.startsWith("gone was deleted from the master copy") || !gone.includes(`still has it at ${backOld.slice(0, 7)}`)) throw new Error(`gone's notice reads ${JSON.stringify(gone)}`);
  if (!(await text("#rpbackcmd-gone")).endsWith(`'+${backOld}:refs/heads/gone'`)) throw new Error(`the command reads ${await text("#rpbackcmd-gone")}`);
});
await check("the command shown puts the old tip back, and Check again sees it and clears that branch's notice", async () => {
  execFileSync("sh", ["-c", await text("#rpbackcmd-gone")], { env: genv, stdio: "pipe" });
  if (gitIn(backMaster, ["rev-parse", "refs/heads/gone"]) !== backOld) throw new Error("the command did not put gone back");
  await page.locator("#rpbackcheck").click();
  if (!(await until(async () => (await page.locator('#rpback [data-back="gone"]').count()) === 0))) throw new Error("gone's notice stayed");
  if (!(await text("#rpbacksaid")).startsWith("Checked: the master copy has the old tip back")) throw new Error(`it says ${JSON.stringify(await text("#rpbacksaid"))}`);
  if (!(await visible('#rpback [data-back="keep"]'))) throw new Error("keep's notice went too");
});
await check("accepting the new history moves the mirror to it and clears the notice", async () => {
  await page.locator('#rpback [data-accept="keep"]').click();
  if (!(await until(async () => (await page.locator("#rpback [data-back]").count()) === 0))) throw new Error(`the notice stayed: ${await text("#rpback").catch(() => "")}`);
  if (!(await text("#rpbacksaid")).includes("Nothing in the master copy has moved backwards now.")) throw new Error(`it says ${JSON.stringify(await text("#rpbacksaid"))}`);
  if (gitIn(backMirror, ["rev-parse", "refs/heads/keep"]) !== backNew) throw new Error("the mirror did not move to the new history");
  const rec = await serverRepo("second");
  if (!rec || (rec.moved_back || []).length) throw new Error(`the server still has ${JSON.stringify(rec && rec.moved_back)}`);
});

console.log("\na repo in a move");
// What reached the move's write routes, by route: a dialog closed must send nothing.
const movePosts = [];
await page.route(/\/api\/repos\/[^/]+\/(bring-back|delete-copy|record-arrival|finish-arrival)$/, route => {
  const url = new URL(route.request().url()).pathname.split("/");
  movePosts.push({ repo: url[3], route: url[4], method: route.request().method(), body: route.request().postData() });
  route.continue();
});
// Their kinds, faked as alpha's are: the real route opens the repo's mirror, which for these
// GitHub URLs is a clone over the network, and the page waits on it before it redraws the record.
await page.route(/\/api\/repos\/(gamma|delta|eps)\/kinds$/, route => route.fulfill(json({ chosen: null, detected: [], unread: null, known: ["rust", "node", "python", "go"] })));
// Each `GET /api/repos` the page made, by when it was asked and when it answered, so a redraw that
// is late says whether the record it waits on came back.
const repoReads = [];
page.on("request", r => { if (r.method() === "GET" && new URL(r.url()).pathname === "/api/repos") repoReads.push({ at: Date.now(), req: r, done: 0 }); });
page.on("requestfinished", r => { const x = repoReads.find(e => e.req === r); if (x) x.done = Date.now(); });
const readsSince = t => JSON.stringify(repoReads.filter(e => e.at >= t).map(e => ({ after_ms: e.at - t, took_ms: e.done ? e.done - e.at : null })));
const record = id => page.evaluate(async id => (await (await fetch("/api/repos")).json()).find(x => x.id === id), id);
// Open once the page's own read of the repo has landed (`RP.rec`): the page is drawn
// before it, from the copy of the record this page holds.
const openArchived = async id => {
  if (!(await railHas(`[data-arepo="${id}"]`))) await page.locator("#railbody [data-archived]").click();
  await page.locator(`#railbody [data-arepo="${id}"]`).click();
  const read = () => page.evaluate(i => RP.id === i && !!RP.rec, id);
  if (!(await until(async () => (await visible("#place-repo.on #repopage h1")) && (await text("#repopage h1")) === id && (await record(id)) && (await visible("#rpmvtitle")) && (await read())))) {
    throw new Error(`${id}'s page did not open with its move: ${JSON.stringify(await text("#repopage"))}`);
  }
};
const moveSaid = () => text('#repopage [data-said="move"]');
// Box `box` wired up at a tracker that refuses every connection, on disk as the server reads it, for
// as long as `f` runs.
const wiredUp = async (box, f) => {
  const put = [["connections.json", JSON.stringify([{ id: "old", label: "Old", gateway_url: "http://127.0.0.1:1" }])],
    ["private/tokens/old", "skein-test-plane"], [`boxes/${box}/tracking`, "old"], [`boxes/${box}/tracking-minted`, "old"]]
    .map(([at, body]) => [path.join(home, at), body]);
  const was = put.map(([at]) => [at, fs.existsSync(at) ? fs.readFileSync(at) : null]);
  for (const [at, body] of put) { fs.mkdirSync(path.dirname(at), { recursive: true }); fs.writeFileSync(at, body); }
  fs.mkdirSync(path.join(fleet, box), { recursive: true });
  try { await f(); } finally { for (const [at, body] of was) body === null ? fs.rmSync(at, { force: true }) : fs.writeFileSync(at, body); }
};
// Broken by: repo.js dropping the `warnings` of either answer.
// Broken by: the rail's archived line drawing "archived" for every repo, or reading where a repo
// went from anything but its record's move (SKEIN-1778).
await check("the rail says where each repo in a move went, and archived only for one archived by hand", async () => {
  if (!(await railHas('[data-arepo="gamma"]'))) await page.locator("#railbody [data-archived]").click();
  const note = id => text(`#railbody [data-arepo="${id}"] .bnote`);
  const want = { gamma: "moving to mac-studio", delta: "waiting to start", eps: "moved to mac-studio on 11 Dec" };
  if (!(await until(async () => { for (const [id, says] of Object.entries(want)) if (await note(id).catch(() => "") !== says) return false; return true; }))) {
    throw new Error(`the rail says ${JSON.stringify(await page.locator("#railbody [data-arepo]").allInnerTexts())}`);
  }
});
let carried = "";
await check("a repo moved here shows the code to carry to the machine it left, and is not started by hand or by the wrong answer", async () => {
  await openArchived("delta");
  if (await text("#rpmvtitle") !== "Moved here, waiting to start") throw new Error(`it reads ${JSON.stringify(await text("#rpmvtitle"))}`);
  carried = await text("#rpmvarrival");
  if (carried !== MOVE_BUNDLE.slice(0, 16)) throw new Error(`the code shown is ${JSON.stringify(carried)}`);
  // No `skein` line beside the code: nothing the person reaches has a `skein` to type it into (SKEIN-1939).
  if (/\bskein (repo-arrived|unarchive|bring-back|delete-copy)\b/.test(await text("[data-row=move]"))) throw new Error(`a skein command is shown: ${JSON.stringify(await text("[data-row=move]"))}`);
  if (await page.locator("#rparchive").count()) throw new Error("Unarchive is offered on a repo whose arrival is not recorded");
  if (await page.locator("#rpnew").count()) throw new Error("New box is offered on a repo waiting to start");
  await page.locator("#rpmvcode").fill(carried);
  await page.locator("#rpmvgo").click();
  if (!(await until(async () => (await moveSaid()).startsWith("Not started:")))) throw new Error(`the wrong answer says ${JSON.stringify(await moveSaid())}`);
  if (!(await moveSaid()).includes("is not the answer")) throw new Error(`the refusal is ${JSON.stringify(await moveSaid())}`);
  const rec = await record("delta");
  if (!rec.archived || !rec.arrival) throw new Error(`the server has ${JSON.stringify(rec)}`);
  const by = await page.evaluate(async () => (await fetch("/api/repos/delta/archive", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ archived: false }) })).status);
  if (by !== 400 || !(await record("delta")).archived) throw new Error(`a plain unarchive answered ${by}`);
});
// SKEIN-2163. What would make it fail: the refusal written on the page of the repo open by then.
await check("a move's code refused after another repo's page is opened is said in a notice, not on that page", async () => {
  let held = null;
  const hold = route => { held = route; };
  await page.route("**/api/repos/delta/finish-arrival", hold);
  await openArchived("delta");
  await page.locator("#rpmvcode").fill(carried);
  await page.locator("#rpmvgo").click();
  if (!(await until(() => held))) throw new Error("nothing was sent");
  await openArchived("gamma");
  await held.fulfill(json({ error: "not that code" }, 400));
  const notices = () => page.locator("#notices .ntext").allInnerTexts();
  if (!(await until(async () => (await notices()).includes("delta: Not started: not that code")))) throw new Error(`the notices are ${JSON.stringify(await notices())}`);
  if ((await moveSaid()) !== "") throw new Error(`gamma's page says ${JSON.stringify(await moveSaid())}`);
  await page.locator("#notices button[data-notice]").last().click();
  await page.unroute("**/api/repos/delta/finish-arrival", hold);
});
let answer = "";
await check("a repo moving away records the arrival only with the import's code, and answers the code that starts it there", async () => {
  await openArchived("gamma");
  if (await text("#rpmvtitle") !== "Moving to mac-studio") throw new Error(`it reads ${JSON.stringify(await text("#rpmvtitle"))}`);
  if (!(await text("#rparchivesays")).includes("calls the move off")) throw new Error(`Unarchive says ${JSON.stringify(await text("#rparchivesays"))}`);
  if (await page.locator("#rpmvback").count() || await page.locator("#rpmvdel").count()) throw new Error("a move not confirmed offers Bring it back or Delete the copy");
  await page.locator("#rpmvcode").fill("fedcba9876543210");
  await page.locator("#rpmvgo").click();
  if (!(await until(async () => (await moveSaid()).startsWith("Not recorded:")))) throw new Error(`a wrong code says ${JSON.stringify(await moveSaid())}`);
  if ((await record("gamma")).moving.arrived) throw new Error("a wrong code recorded the arrival");
  await wiredUp("gamma-old", async () => {
    await page.locator("#rpmvcode").fill(carried);
    await page.locator("#rpmvgo").click();
    if (!(await until(async () => (await page.locator("#rpmvanswered").count()) > 0))) throw new Error(`no answer shown: ${JSON.stringify(await moveSaid())}`);
    if (!(await moveSaid()).includes("revoke the agent gamma-old at its tracker by hand")) throw new Error(`the token left alive is not said: ${JSON.stringify(await moveSaid())}`);
  });
  answer = await text("#rpmvanswered");
  if (!/^[0-9a-f]{16}$/.test(answer) || answer === carried) throw new Error(`the answer is ${JSON.stringify(answer)}`);
  if (/\bskein unarchive\b/.test(await text("[data-row=move]"))) throw new Error(`a skein command is shown: ${JSON.stringify(await text("[data-row=move]"))}`);
  if (!(await record("gamma")).moving.arrived) throw new Error("the server did not record the arrival");
  if (!(await until(async () => (await text("#rpmvtitle")) === "Moved to mac-studio on 11 Dec", 20000))) throw new Error(`it now reads ${JSON.stringify(await text("#rpmvtitle"))}`);
});
await check("the answer carried back starts the repo moved here", async () => {
  await openArchived("delta");
  await page.locator("#rpmvcode").fill(answer);
  const pressed = Date.now();
  await page.locator("#rpmvgo").click();
  if (!(await until(async () => { const r = await record("delta"); return !r.archived && !r.arrival; }))) throw new Error(`the server has ${JSON.stringify(await record("delta"))}`);
  if (!(await until(async () => (await moveSaid().catch(() => "")) === "delta runs here now." && !(await page.locator("#rpmvtitle").count()) && (await visible("#rpnew")), 20000))) {
    throw new Error(`the page did not become a running repo's (its reads of the record since the press: ${readsSince(pressed)}): ${JSON.stringify(await text("#repopage"))}`);
  }
});
let listedCopy = null;
await check("a repo moved away says what the copy here takes on disk, and offers no Remove or Unarchive", async () => {
  await openArchived("gamma");
  listedCopy = await page.evaluate(async () => (await fetch("/api/repos/gamma/copy-left-behind")).json());
  const dir = listedCopy.paths.find(p => p.path === path.join(home, "repos", "gamma"));
  if (!dir || dir.size !== "2 KB" || !listedCopy.paths.some(p => p.path === path.join(fleet, "gamma-old"))) throw new Error(`the server lists ${JSON.stringify(listedCopy)}`);
  const want = `The copy here takes ${listedCopy.size} of disk, in ${listedCopy.paths.length} places.`;
  if (!(await until(async () => (await text("#rpmvdisk")) === want))) throw new Error(`it says ${JSON.stringify(await text("#rpmvdisk"))}, not ${JSON.stringify(want)}`);
  if (!(await text("#rpmvleft").catch(() => "")).includes(path.join(fleet, "gamma-old", "tree", "tokens"))) throw new Error(`what the move left is not named: ${JSON.stringify(await text("[data-row=move]"))}`);
  if (await page.locator("#rparchive").count() || await page.locator("#rprm").count()) throw new Error("Unarchive or Remove is offered on the copy a move left");
});
await check("Bring it back here warns both machines may work on it, keeps it as it is unless the name is typed, and shows the command", async () => {
  await openArchived("eps");
  await page.locator("#rpmvback").click();
  if (!(await until(() => visible("#rpmvbox .rpcard")))) throw new Error("no dialog");
  const says = await text("#rpmvboxsays");
  if (!says.startsWith("skein cannot see mac-studio. If eps runs there, both machines will work on it.")) throw new Error(`it says ${JSON.stringify(says)}`);
  if (await page.locator("#rpmvbox .rpcmd").count()) throw new Error(`the dialog offers a command: ${JSON.stringify(await text("#rpmvbox .rpcard"))}`);
  for (const typed of ["", "ep"]) {
    await page.locator("#rpmvtyped").fill(typed);
    if (!(await page.locator("#rpmvboxgo").isDisabled())) throw new Error(`armed by ${JSON.stringify(typed)}`);
  }
  await page.locator('#rpmvbox [data-mv="close"]').last().click();
  if (!(await until(async () => !(await page.locator("#rpmvbox").count())))) throw new Error("Keep it as it is did not close it");
  if (movePosts.some(p => p.repo === "eps")) throw new Error(`closing sent ${JSON.stringify(movePosts)}`);
  const refused = await page.evaluate(async () => { const r = await fetch("/api/repos/eps/bring-back", { method: "POST", headers: { "Content-Type": "application/json" }, body: "{}" }); return { status: r.status, text: await r.text() }; });
  if (refused.status !== 400 || !refused.text.includes("both machines will work on it") || !(await record("eps")).moving) throw new Error(`with no name it answered ${JSON.stringify(refused)}`);
  await page.locator("#rpmvback").click();
  await page.locator("#rpmvtyped").fill("eps");
  const pressed = Date.now();
  await wiredUp("eps-one", async () => {
    await page.locator("#rpmvboxgo").click();
    if (!(await until(async () => { const r = await record("eps"); return !r.archived && !r.moving; }))) throw new Error(`the server has ${JSON.stringify(await record("eps"))}`);
  });
  const sent = movePosts.filter(p => p.repo === "eps" && p.route === "bring-back").at(-1);
  if (!sent || sent.method !== "POST" || sent.body !== JSON.stringify({ name: "eps" })) throw new Error(`it sent ${JSON.stringify(sent)}`);
  if (!(await until(async () => (await moveSaid().catch(() => "")).startsWith("eps is back here. Its boxes start again when started. A work-tracking token given before the move may no longer work: wire eps-one up again") && !(await page.locator("#rpmvbox").count()) && (await visible("#rpnew")), 20000))) throw new Error(`the page reads (its reads of the record since the press: ${readsSince(pressed)}) ${JSON.stringify(await text("#repopage"))}`);
});
await check("Delete the copy here lists each path and its size, goes only by the name, and leaves the repo on the other machine and every other repo alone", async () => {
  await openArchived("gamma");
  await page.locator("#rpmvdel").click();
  if (!(await until(() => visible("#rpmvpaths")))) throw new Error(`no list: ${JSON.stringify(await text("#rpmvbox"))}`);
  const rows = await page.locator("#rpmvpaths [data-path]").evaluateAll(els => els.map(e => e.innerText.replace(/\s+/g, " ")));
  if (JSON.stringify(rows) !== JSON.stringify(listedCopy.paths.map(p => `${p.path} ${p.size}`))) throw new Error(`it lists ${JSON.stringify(rows)}, not the server's ${JSON.stringify(listedCopy.paths)}`);
  if (!rows.includes(`${path.join(home, "repos", "gamma")} 2 KB`)) throw new Error(`it lists ${JSON.stringify(rows)}`);
  if (!(await text("#rpmvonly").catch(() => "")).includes(path.join(fleet, "gamma-old", "tree", "tokens"))) throw new Error(`the only copy of gamma's tokens is not named: ${JSON.stringify(await text("#rpmvbox"))}`);
  if (await text("#rpmvtotal") !== `${listedCopy.size} in all. gamma on mac-studio is not touched.`) throw new Error(`the total reads ${JSON.stringify(await text("#rpmvtotal"))}`);
  if (await page.locator("#rpmvbox .rpcmd").count()) throw new Error(`the dialog offers a command: ${JSON.stringify(await text("#rpmvbox .rpcard"))}`);
  if (!(await page.locator("#rpmvboxgo").isDisabled())) throw new Error("armed with nothing typed");
  await page.locator("#rpmvtyped").fill("gamm");
  if (!(await page.locator("#rpmvboxgo").isDisabled())) throw new Error("armed by a wrong name");
  if (!fs.existsSync(path.join(home, "repos", "gamma"))) throw new Error("something went before the name was typed");
  await page.locator("#rpmvtyped").fill("gamma");
  await page.locator("#rpmvboxgo").click();
  if (!(await until(() => visible("#place-fleet.on"), 15000))) throw new Error(`the page stayed: ${JSON.stringify(await text("#rpmvbox").catch(() => ""))}`);
  for (const gone of listedCopy.paths.map(p => p.path)) {
    if (fs.existsSync(gone)) throw new Error(`${gone} stayed`);
  }
  if (!fs.existsSync(path.join(home, "repos", "beta", "mirror", "HEAD"))) throw new Error("another repo's files went too");
  if (await record("gamma")) throw new Error("gamma is still registered");
  const note = page.locator("#notices .notice .ntext");
  if (!(await until(async () => (await note.count()) > 0 && (await note.last().innerText()).startsWith(`The copy of gamma left here is deleted: ${listedCopy.paths.length} places removed.`)))) throw new Error(`no notice: ${JSON.stringify(await note.allInnerTexts())}`);
  if (dialogs.length) throw new Error(`the page raised ${JSON.stringify(dialogs)}`);
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-repo-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await closeBrowser(browser);
for (const srv of listeners) srv.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

// Adding a repo that lives only on this machine from the old page's add dialog (SKEIN-1674): the
// same `POST /api/repos` with `local` the new cockpit sends, built by the same functions, through
// the real route and `repos::add_machine_only_repo`, with real git. Nothing here reaches a network:
// the one-time copy's `https://git.example.test/` is sent by a git config to a directory here.
//
// Then the dialog's button over two adds in a row (SKEIN-1696), on both paths: an add that ends
// with a note leaves "Done", and Done only closes; the next add sends once, with the dialog open
// until it is answered. The remote path's answers are the page's own route (`page.route`), since
// it is the page's button under test and a remote add would need a remote.
//
//   node tests/ui/addlocal.mjs
import { chromium } from "playwright";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "t".repeat(64);

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "ui-addlocal");
  const home = path.join(root, "home");
  const fleet = path.join(root, "fleet");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(fleet, { recursive: true });
  fs.writeFileSync(path.join(home, "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: "example" }));
  fs.writeFileSync(path.join(home, "repos.json"), "[]");
  fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  writeExecutable(path.join(bin, "gh"), "#!/bin/sh\nexit 1\n");
  // The remote a one-time copy is made of, reached through the URL the dialog is given.
  const upstream = path.join(root, "upstream");
  const genv = { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1",
    GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@e", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@e" };
  execFileSync("git", ["init", "-q", "--initial-branch", "main", upstream], { env: genv });
  fs.writeFileSync(path.join(upstream, "README"), "hello\n");
  execFileSync("git", ["-C", upstream, "add", "README"], { env: genv });
  execFileSync("git", ["-C", upstream, "commit", "-q", "-m", "first"], { env: genv });
  const gitconfig = path.join(root, "gitconfig");
  fs.writeFileSync(gitconfig, `[url "${root}/"]\n\tinsteadOf = https://git.example.test/\n`);
  return { root, home, fleet, bin, gitconfig };
}

// What the master copy's own config says for `key`, read as a file and never as git in it.
const guard = (master, key) => {
  try {
    return execFileSync("git", ["config", "--file", path.join(master, "config"), key], {
      env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
    }).toString().trim();
  } catch { return ""; }
};

const fx = makeFixture();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_REGISTRY: path.join(fx.root, "sandboxes.json"),
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: fx.fleet,
    GH_TOKEN: "",
    PATH: `${fx.bin}:${process.env.PATH}`,
    GIT_CONFIG_GLOBAL: fx.gitconfig,
    GIT_CONFIG_NOSYSTEM: "1",
  },
});

const base = `http://127.0.0.1:${door.port}`;
const auth = { Authorization: `Bearer ${API_TOKEN}` };
const repos = async () => (await (await fetch(`${base}/api/repos`, { headers: auth })).json())
  .map(r => ({ id: r.id, machine_only: !!r.machine_only })).sort((a, b) => a.id.localeCompare(b.id));

const { value: check, report } = ledger();
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 1000 } });
const { errors, sayBlips } = erring(page, { say: (kind, text) => `${kind}: ${text}` });
const until = async (f, ms = 20000) => {
  for (let t = 0; t < ms; t += 200) { if (await f()) return true; await page.waitForTimeout(200); }
  return !!(await f());
};
const msg = async () => ((await page.textContent("#ar-msg").catch(() => "")) || "").trim();
const dialogOpen = () => page.evaluate(() => arModal().classList.contains("open"));
// Every add the page sends, as the route sees it: a POST to `/api/repos` itself.
const adds = [];
page.on("request", r => { if (r.method() === "POST" && new URL(r.url()).pathname === "/api/repos") adds.push(JSON.parse(r.postData() || "null")); });
// Hold the next add's answer back, so whether the dialog stays open while it is on its way can be
// read; `null` lets them through at once.
let holdAdd = null;
await page.route("**/api/repos", async route => {
  const req = route.request();
  if (req.method() !== "POST") return route.continue();
  if (holdAdd) await holdAdd;
  const body = JSON.parse(req.postData() || "null");
  // A remote: answered here, with a note for the first one.
  if (body && body.source) {
    const id = body.source.includes("first") ? "remote-first" : "remote-second";
    return route.fulfill({ status: 200, contentType: "application/json",
      body: JSON.stringify({ repo: { id, source: body.source }, warning: id === "remote-first" ? "origin is ssh, so a box pushes over https" : null, slug: "", token_note: "" }) });
  }
  return route.continue();
});
await page.route("**/api/repos/remote-*/settings", route =>
  route.fulfill({ status: 200, contentType: "application/json", body: "{}" }));
// One add, from an open dialog: press Add with its answer held, read the dialog while it waits,
// then let it through and wait for the dialog to settle. Returns what was read and how many adds
// that press sent.
const addOnce = async () => {
  const before = adds.length;
  let release;
  holdAdd = new Promise(r => { release = r; });
  await page.click("#ar-go");
  await page.waitForTimeout(300);
  const waiting = { open: await dialogOpen(), button: ((await page.textContent("#ar-go")) || "").trim() };
  release(); holdAdd = null;
  await until(async () => !(await dialogOpen()) || ((await page.textContent("#ar-go")) || "").trim() === "Done");
  await page.waitForTimeout(300);
  return { waiting, sent: adds.length - before };
};

try {
  await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page.waitForTimeout(800);

  await page.evaluate(() => openAddRepo());
  await until(() => dialogOpen());
  check("the dialog opens on a remote, with the token field and no name field",
    { where: await page.inputValue("#ar-where"), token: await page.isVisible("#ar-token"), name: await page.isVisible("#ar-lname") },
    { where: "remote", token: true, name: false });

  // **What would make this fail:** `arWhereChanged` not wired to the select, or not hiding the token
  // and the review queue, which a repo with no GitHub side would have refused.
  await page.selectOption("#ar-where", "local");
  check("choosing this machine asks for a name and offers no token and no review queue",
    { name: await page.isVisible("#ar-lname"), token: await page.isVisible("#ar-token"), review: await page.isVisible("#ar-review"),
      label: ((await page.textContent("#ar-src-lbl")) || "").trim() },
    { name: true, token: false, review: false, label: "copy once from (optional)" });

  await page.click("#ar-go");
  await until(async () => !!(await msg()));
  check("Add with no name is refused before anything is sent", { said: !!(await msg()), repos: await repos() },
    { said: true, repos: [] });

  // **What would make this fail:** `submitAddRepo` sending the remote's body for a local choice (the
  // route refuses a source with nothing to clone), or the old page not wired to `local` at all.
  await page.fill("#ar-lname", "notes");
  await page.click("#ar-go");
  await until(async () => !(await dialogOpen()));
  check("the repo is added, living only on this machine",
    { open: await dialogOpen(), said: await msg(), repos: await repos() },
    { open: false, said: "", repos: [{ id: "notes", machine_only: true }] });
  const master = path.join(fx.home, "repos", "notes", "master");
  check("with a master copy that refuses a forced push and a deletion",
    [guard(master, "receive.denyNonFastForwards"), guard(master, "receive.denyDeletes")], ["true", "true"]);

  await page.evaluate(() => openAddRepo());
  await page.selectOption("#ar-where", "local");
  await page.fill("#ar-lname", "notes");
  await page.click("#ar-go");
  await until(async () => (await msg()).startsWith("Couldn't add it"));
  check("the same name again is refused in the route's own words",
    (await msg()).includes("is already a repo that lives only on this machine"), true);

  // **The card of a repo that lives only here** offers no token and no review queue, and a
  // one-time copy's says where it came from. What would make this fail: `renderRepoList` drawing
  // `repoTokenRow` and the review queue for it, or `repoLocalRow` not reading `copied_from`.
  await page.evaluate(() => closeAddRepo());
  await page.evaluate(() => openAddRepo());
  await page.selectOption("#ar-where", "local");
  await page.fill("#ar-lname", "copy");
  await page.fill("#ar-src", "https://git.example.test/upstream");
  await page.click("#ar-go");
  await until(async () => !(await dialogOpen()), 60000);
  check("a one-time copy is added, and the server records where it came from",
    { open: await dialogOpen(), said: await msg(),
      from: ((await (await fetch(`${base}/api/repos`, { headers: auth })).json()).find(r => r.id === "copy") || {}).copied_from },
    { open: false, said: "", from: "https://git.example.test/upstream" });
  await page.evaluate(() => openSettings("repos"));
  await until(async () => (await page.locator('[data-card="copy"]').count()) > 0);
  await page.click('[data-card="copy"] .rhead');
  const card = sel => page.locator(`[data-card="copy"] ${sel}`);
  check("its card says it lives only here and where it was copied from, with no token and no review queue",
    { head: ((await card(".rsrc").textContent()) || "").trim(), local: await card("[data-local]").count(),
      from: ((await card("[data-copiedfrom]").textContent().catch(() => "")) || "").includes("https://git.example.test/upstream"),
      token: await card("[data-repotoken], [data-notoken]").count(), review: await card('[data-key="review_queue"]').count() },
    { head: "only on this machine", local: 1, from: true, token: 0, review: 0 });
  check("the card of the repo started empty names no copy",
    await page.locator('[data-card="notes"] [data-copiedfrom]').count(), 0);
  await page.evaluate(() => closeSettings());

  // **Two adds in a row, here** (SKEIN-1696). An add that ends with a note: notes again, over the
  // master copy its removal kept. What would make this fail: Done given `onclick = closeAddRepo` on
  // top of the click listener, which sends the add again as it closes, and which nothing took off,
  // so the next Add closed the dialog the moment it was pressed.
  const removed = await fetch(`${base}/api/repos/notes`, { method: "DELETE", headers: { ...auth, "Content-Type": "application/json" }, body: JSON.stringify({ name: "notes" }) });
  check("notes is removed, keeping its master copy", { status: removed.status, kept: fs.existsSync(path.join(master, "HEAD")) }, { status: 200, kept: true });
  await page.evaluate(() => openAddRepo());
  await page.selectOption("#ar-where", "local");
  await page.fill("#ar-lname", "notes");
  const kept = await addOnce();
  check("an add that ends with a note sends once and leaves Done, with the note up",
    { sent: kept.sent, open: await dialogOpen(), button: ((await page.textContent("#ar-go")) || "").trim(), said: (await msg()).includes("was here before") },
    { sent: 1, open: true, button: "Done", said: true });
  let before = adds.length;
  await page.click("#ar-go");
  await page.waitForTimeout(800);
  check("Done closes the dialog and sends nothing", { open: await dialogOpen(), sent: adds.length - before }, { open: false, sent: 0 });
  await page.evaluate(() => openAddRepo());
  await page.selectOption("#ar-where", "local");
  await page.fill("#ar-lname", "second");
  const next = await addOnce();
  check("the next add stays open while it is on its way, sends once and is added",
    { waiting: next.waiting, sent: next.sent, open: await dialogOpen(), there: (await repos()).some(r => r.id === "second") },
    { waiting: { open: true, button: "Adding…" }, sent: 1, open: false, there: true });

  // **And for a remote**, through the same button.
  await page.evaluate(() => openAddRepo());
  await page.fill("#ar-src", "https://github.com/acme/first.git");
  const first = await addOnce();
  check("a remote's add that ends with a note sends once and leaves Done",
    { sent: first.sent, button: ((await page.textContent("#ar-go")) || "").trim(), said: (await msg()).includes("origin is ssh") },
    { sent: 1, button: "Done", said: true });
  before = adds.length;
  await page.click("#ar-go");
  await page.waitForTimeout(800);
  check("Done after a remote closes the dialog and sends nothing", { open: await dialogOpen(), sent: adds.length - before }, { open: false, sent: 0 });
  await page.evaluate(() => openAddRepo());
  await page.fill("#ar-src", "https://github.com/acme/second.git");
  const second = await addOnce();
  check("the next remote add stays open while it is on its way and sends once",
    { waiting: second.waiting, sent: second.sent, open: await dialogOpen(), body: adds.at(-1) },
    { waiting: { open: true, button: "Adding…" }, sent: 1, open: false, body: { source: "https://github.com/acme/second.git" } });

  sayBlips();
  check("the dialog raised no page errors", errors, []);
} catch (e) {
  check("the suite could run at all", String((e && e.message) || e), "it ran");
}

await browser.close();
const failed = report();
if (failed.length) console.log(`\nserver log:\n${log()}`);
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 });
process.exit(failed.length || leftRunning.length ? 1 : 0);

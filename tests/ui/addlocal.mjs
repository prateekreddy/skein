// Adding a repo that lives only on this machine from the old page's add dialog (SKEIN-1674): the
// same `POST /api/repos` with `local` the new cockpit sends, built by the same functions, through
// the real route and `repos::add_machine_only_repo`, with real git. Nothing here reaches a network.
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
  return { root, home, fleet, bin };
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
    GIT_CONFIG_GLOBAL: "/dev/null",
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

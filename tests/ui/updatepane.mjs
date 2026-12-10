// Settings -> Update in a real browser (SKEIN-486).
//
// **This suite exists because the node tests all passed and the pane was still wrong.** They cover
// the pure halves — the verdict, the CLI row — and both of the defects below live in the wiring
// between a fetch, a timer and a table cell, which is exactly what a stubbed document cannot see.
// Found by opening the page and reading it, which is the whole argument for a browser tier.
//
//   node tests/ui/updatepane.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { stub } from "./harness/github.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
const API_TOKEN = "t".repeat(64);

// The smallest fixture that serves a settings dialog: a store, a home, and a token. No box, no
// tmux, no transcript — the Update pane asks about skein, not about the fleet's contents.
function makeFixture() {
  const root = freshFixture(fixtureRoot(), "ui-updatepane");
  fs.mkdirSync(path.join(root, "home"), { recursive: true });
  fs.writeFileSync(path.join(root, "home", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(root, "home", "config.json"), JSON.stringify({}));
  fs.writeFileSync(path.join(root, "home", "repos.json"), "[]");
  fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
  return { root };
}

// A GitHub the size of what THIS pane asks: one route. `update::ask_github` reads
// `/repos/{slug}/commits/{reference}` and wants a `sha` back. The other GitHub-touching suites
// stand up the shared queue-shaped stub on the same seam; this pane needs one route, so it answers
// one.
//
// **And it answers the way GitHub did on 2026-09-26 to a rotated token** (SKEIN-1172): a 401 "Bad
// credentials" to any `Authorization` at all, and the commit to a request carrying none. The server
// below is given a stored token, so every reading this suite sees has been refused once and asked
// again without it — and `heard` keeps each request's `Authorization`, or "" for none, to prove it.
const heard = [];
const createGitHub = sha => stub(({ url, req, send }) => {
  if (!/^\/repos\/[^/]+\/[^/]+\/commits\/[^/]+$/.test(url)) return false;
  const auth = req.headers.authorization || "";
  heard.push(auth);
  return auth ? send(401, { message: "Bad credentials", status: "401" }) : send(200, { sha });
});
const STORED_TOKEN = "skein-test-rotated-token";

const { value: check, report } = ledger();

// Fixed rather than read off the real repository (UI-3), so the checks below can assert an exact
// value instead of "GitHub said something" — 40 hex characters, the shape `same_revision`
// (src/update.rs:113) and the pane's abbreviation both expect a sha to have.
const REMOTE_SHA = "deadbeef".repeat(5);

const fx = makeFixture();
const door = await openDoor();
const github = await createGitHub(REMOTE_SHA);
await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_REGISTRY: path.join(fx.root, "sandboxes.json"),
    SKEIN_HOME: path.join(fx.root, "home"),
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    // Without these two the pane's `/api/update` asks the real, unauthenticated api.github.com
    // about the owner's own repository (UI-3) — offline, behind a proxy, or after 60 requests/hour
    // that route answers nothing, and the checks below have nothing to read. Both point at the
    // fixture instead, so the request never leaves the machine.
    SKEIN_GITHUB_API: github.url,
    SKEIN_SOURCE_URL: "https://github.com/acme/skein.git",
    // The stored token, and the stub above refuses it (SKEIN-1172).
    GH_TOKEN: STORED_TOKEN,
  },
});
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
// The page's own errors, with the browser's own complaints about its transport kept apart and
// reported rather than failing this run — the distinction is structural, not a list of spellings;
// see `harness/browser.mjs::erring` (SKEIN-998, SKEIN-1010).
const { errors, sayBlips } = erring(page, { say: (kind, text) => `${kind}: ${text}` });

await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await page.waitForTimeout(1200);
await page.evaluate(() => openSettings("update"));
await page.waitForTimeout(600);

// --- it is a pane somebody can reach, and it is on screen -----------------------------------------
//
// `mustSee` reasoning, from smoke.mjs: present in the DOM is not enough. A pane with a zero box is
// a pane a CSS rule is hiding, which is indistinguishable from a working one to every other check.
{
  const nav = await page.$$eval(".set-navi", els => els.map(e => e.textContent.trim()));
  check("Update is one of the settings panes", nav.some(n => n.startsWith("Update")), true);
  // A locator rather than a handle (SKEIN-716). This pane redraws when the late remote lands — that
  // is the whole subject of this suite — so a handle taken here and measured on the next round trip
  // can be measuring a node the redraw has already replaced, and `boundingBox` on a detached node
  // throws rather than answering. The bound is explicit and short because the FAILING answer has to
  // stay prompt: a pane a CSS rule is hiding must still be reported in about a second, not after
  // Playwright's 30s default.
  const box = await page.locator("#set-update").first().boundingBox({ timeout: 1500 }).catch(() => null);
  check("and it is actually on screen, not merely in the DOM", !!box && box.width > 0 && box.height > 0, true);
}

// --- the remote arrives LATE, and the pane has to notice -------------------------------------------
//
// THE REGRESSION THIS SUITE WAS WRITTEN FOR. `update::available` answers from a remembered reading
// and refreshes behind the caller, so the first read of a cold server always says "not asked yet".
// A pane that rendered that once said `github unknown` for as long as it stayed open — while the
// API had the sha the whole time. Every unit test passed.
//
// **What would make this fail**: deleting the re-read at the end of `loadUpdate`. Then the cell
// stays "unknown" and this check reports the difference between what the page knows and what it
// shows, which is the only place that difference is visible.
//
// Deterministic now (UI-3): the fixture GitHub above always answers `REMOTE_SHA`, so the first
// check is a real assertion — it names the exact sha rather than "GitHub answered at all, or there
// is nothing to assert about", which passed by staying silent whenever the suite had no network.
{
  let cell = "", api = null;
  for (let i = 0; i < 40; i++) {
    await page.waitForTimeout(400);
    api = await page.evaluate(async () => (await (await fetch("/api/update")).json()));
    cell = await page.$eval("#set-update .set-revs tr:nth-child(3) td", e => e.textContent.trim()).catch(() => "");
    if (api?.skein?.remote && cell && cell !== "unknown") break;
  }
  check("GitHub answered with the fixture's sha", api?.skein?.remote, REMOTE_SHA);
  check("and the pane shows it rather than staying on the first empty reading",
    !!api?.skein?.remote && api.skein.remote.startsWith(cell.replace(/…/g, "")) && cell !== "unknown", true);
}

// --- a stored token GitHub refuses: the check asks again without it, and the pane says so -----------
//
// (SKEIN-1172.) The sha above came through the refusal, which the first check here makes sure of:
// the stub heard the token and then a request with no `Authorization`.
//
// **The sentence names where THIS token is replaced** (SKEIN-1179). The fixture's token is
// `$GH_TOKEN`, which Settings cannot replace — so the SKEIN-1172 sentence ("replace it under
// Settings → GitHub & keys") was wrong for exactly this fixture. The server says which source the
// check ran on (`token_source`, `GhToken::key`), and each source gets its own sentence.
//
// **What would make these fail**: `update::ask` returning the 401 instead of asking again — the
// sha check above fails and so does the first here, since nothing arrives bare; `github::config`
// sending `Authorization: Bearer ` for no token, which the stub refuses too; the route no longer
// reporting where the token came from fails the second; the pane going back to one sentence for
// every source fails the third and the source loop; a note drawn whatever `token_refused` says
// fails the last.
{
  const WORDS = {
    env: "GitHub refused the token in $GH_TOKEN, so the check asked without it. Set a new one where skein-server gets its environment (for a fleet: sbx secret set github --sandbox <fleet> on your host), then restart skein.",
    repo: "GitHub refused the token you stored for this repository, so the check asked without it. Paste a new one over it on the repository's card under Settings → Repositories.",
    read: "GitHub refused your read token, so the check asked without it. Paste a new one under Settings → GitHub & keys → Your GitHub identity.",
    gh: "GitHub refused the host's gh login, so the check asked without it. Run gh auth login again on the host, then restart skein.",
  };
  check("the stored token was tried, refused, and the answer came from an ask without it",
    [heard[0], heard.includes("")], [`Bearer ${STORED_TOKEN}`, true]);
  const told = await page.evaluate(async () => (await (await fetch("/api/update")).json()).token_source);
  check("the server says the check ran on $GH_TOKEN", told, "env");
  check("the pane says $GH_TOKEN was refused, and where to replace it",
    await page.$eval("#upd-token", e => e.textContent.trim()).catch(() => ""), WORDS.env);
  for (const [source, words] of Object.entries(WORDS)) {
    const said = await page.evaluate(source => {
      const was = updateState.token_source;
      updateState.token_source = source;
      renderUpdate();
      const text = document.getElementById("upd-token")?.textContent.trim() || "";
      updateState.token_source = was;
      renderUpdate();
      return text;
    }, source);
    check(`a refused token from ${source} is sent where that one is replaced`, said, words);
  }
  const without = await page.evaluate(() => {
    updateState.skein.token_refused = false;
    renderUpdate();
    const shown = !!document.getElementById("upd-token");
    updateState.skein.token_refused = true;
    renderUpdate();
    return shown;
  });
  check("and says nothing of the kind when the token was not refused", without, false);
}

// --- a revision is abbreviated by cutting the SHA, never the string --------------------------------
//
// `git describe --always --dirty` appends a marker, and a blind twelve characters rendered
// `89cf36b-dirty` as `89cf36b-dirt` — which reads as a sha fragment and drops the one fact build.rs
// says matters as much as the revision.
//
// Asserted as a PREFIX of the de-dirtied value rather than against a literal, because what this
// binary's revision is depends on the tree it was built from. `89cf36b-dirt` is not a prefix of
// `89cf36b`, so the bug fails this on a clean checkout and a dirty one alike.
{
  const api = await page.evaluate(async () => (await (await fetch("/api/update")).json()));
  const shown = await page.$eval("#set-update .set-revs tr:nth-child(1) td", e => e.textContent.trim());
  const bare = String(api?.skein?.running || "").replace(/-dirty$/, "");
  check("the running revision is a prefix of the real one, never a truncated marker",
    [!!bare, bare.startsWith(shown), shown.length > 0], [true, true, true]);
}

// --- Claude Code rolls out by itself above its floor, so it has no Roll out; Rust keeps its press --
//
// `/api/fleet/versions` answered here, with a passing Claude Code version that is not current and a
// passing Rust toolchain that is not current, which before SKEIN-1655 would each have had a Roll out.
// What is under test is what the pane offers for an answer: nothing to press on any Claude Code row,
// the floor in the approved words, and the toolchain's press still there.
//
// **What would make these fail**: the pane offering Roll out on Claude Code again (dropping the
// `automatic` check, or reading the old `pinned` field), so the claude rows have a button; the floor
// note dropped or reworded; or the check widened to every component, so the Rust row loses its press.
{
  const floor = "2.1.300";
  const passed = { ok: true, at: 0, checks: [] };
  const entry = (name, more = {}) => ({ name, bytes: 0, boxes: [], tested: passed, current: false,
    previous: false, removable: false, ...more });
  const view = { typescript: null, components: [
    { component: "claude", kind: "agent-cli", current: `claude@${floor}`, previous: null, upstream: "2.1.302",
      floor, automatic: true, waiting_to_restart: [],
      entries: [entry(`claude@${floor}`, { current: true }), entry("claude@2.1.301"), entry("claude@2.1.302")] },
    { component: "rust", kind: "rust-toolchain", current: "1.98.0-x86_64-unknown-linux-gnu", previous: null,
      upstream: null, floor: null, automatic: false, waiting_to_restart: [],
      entries: [entry("1.98.0-x86_64-unknown-linux-gnu", { current: true }), entry("1.99.0-x86_64-unknown-linux-gnu")] },
  ] };
  await page.route("**/api/fleet/versions", r => r.fulfill({ json: view }));
  try {
    await page.evaluate(() => loadVersions());
    await page.waitForTimeout(300);
    const rows = await page.$$eval("#upd-versions .set-row.upd-version", els => els.map(e => ({
      name: e.querySelector("code")?.textContent || "",
      buttons: [...e.querySelectorAll("button")].map(b => b.textContent.trim()),
    })));
    check("no Claude Code row offers a Roll out, whether or not it passed",
      rows.filter(r => r.name.startsWith("claude@")).map(r => r.buttons), [[], [], []]);
    check("and a Rust toolchain that passed still does",
      rows.filter(r => !r.name.startsWith("claude@")).map(r => r.buttons), [["Roll out"], []]);
    check("the floor is said in the approved words",
      await page.$eval("#upd-versions .upd-floor", e => e.textContent.trim()).catch(() => ""),
      `claude ${floor} is the floor: the oldest version boxes may run, and the one CI checks skein's mod against. Each newer version that passes skein's own test of the mod rolls out by itself, and boxes move onto it when idle. Moving the floor is a change to src/claude-code.version, checked in CI first.`);
  } finally {
    await page.unroute("**/api/fleet/versions");
  }
}

// --- a box that has not moved onto a new version says what holds it back (SKEIN-1680) ---------------
//
// `/api/fleet/versions` answered here with four running boxes behind Claude Code, each held by a
// different reading, in the shape `fleet::versions::waiting` sends. What is under test is that the
// pane draws one sentence a box, each the sentence for ITS reading, under the count.
//
// It waits for the rows with `until`, not for a fixed time: `loadVersions` draws after its fetch,
// and a row read before that is the previous answer's.
//
// **What would make these fail**: the pane going back to one "moves when next idle" line for
// every box (no `.behind-why` row arrives, and `until` says so); every row drawn with the first
// box's reading, or the reading not handed to the wording (the sentences are not these four); the
// names of the other processes dropped; the box that will never move by itself said as idle.
{
  const until = async (fn, arg, why) => {
    try { await page.waitForFunction(fn, arg, { timeout: 5000 }); return true; }
    catch { check(why, "it never happened", "it happened"); return false; }
  };
  const passed = { ok: true, at: 0, checks: [] };
  const held = [
    { name: "web-main", why: "turn", what: [] },
    { name: "web-dev", why: "processes", what: ["node (pid 20)", "1 more"] },
    { name: "web-old", why: "no-facts", what: [] },
    { name: "web-rest", why: "idle", what: ["10"] },
  ];
  const view = { typescript: null, components: [
    { component: "claude", kind: "agent-cli", current: "claude@2.1.302", previous: null, upstream: "2.1.302",
      floor: "2.1.300", automatic: true, waiting_to_restart: held,
      entries: [{ name: "claude@2.1.302", bytes: 0, boxes: [], tested: passed, current: true, previous: false, removable: false }] },
  ] };
  await page.route("**/api/fleet/versions", r => r.fulfill({ json: view }));
  try {
    await page.evaluate(() => { loadVersions(); });
    const drawn = await until(n => document.querySelectorAll("#upd-versions .behind-why").length === n, held.length,
      "the pane draws a row for each box that has not moved");
    if (drawn) {
      check("each box that has not moved says what holds it back, in its own sentence",
        await page.$$eval("#upd-versions .behind-why", els => els.map(e => [e.dataset.box, e.textContent.trim()])), [
          ["web-main", "web-main is in the middle of a turn. It moves once the turn is over."],
          ["web-dev", "web-dev has something else running: node (pid 20), 1 more. It moves once that has stopped."],
          ["web-old", "web-old will not move by itself: its session started before skein could tell a finished turn from one with a subagent still at work. Restart it once, and after that it moves when idle."],
          ["web-rest", "web-rest is idle. It moves once it has stayed idle for 10 minutes."],
        ]);
      check("under the count of boxes still to move",
        await page.$eval("#upd-versions .set-note.behind", e => e.firstChild.textContent.trim()).catch(() => ""),
        "4 running boxes have not moved onto it yet.");
      const seen = await page.locator("#upd-versions .behind-why").first().boundingBox({ timeout: 1500 }).catch(() => null);
      check("and the sentences are on screen, not merely in the DOM", !!seen && seen.width > 0 && seen.height > 0, true);
    }
  } finally {
    await page.unroute("**/api/fleet/versions");
  }
}

// --- the TypeScript the mod's check runs: shown, and never rolled out (SKEIN-1396) ------------------
//
// The real server's `/api/fleet/versions` over the fixture fleet: first with no TypeScript in its
// depot, then with the pinned one's directory there. What is under test is that the pane shows the
// pin either way, in the approved words, and offers no control for it.
//
// **What would make these fail**: the pane dropping the TypeScript row (both texts are empty); the
// route no longer sending `typescript`, or `typescript_view` not reading the depot (the second text
// still says "Not fetched yet"); a Roll out or Remove control on the row (its buttons are not []).
{
  const pin = fs.readFileSync(new URL("../../src/typescript.version", import.meta.url), "utf8").trim();
  const entry = `typescript@${pin}`;
  const W = {
    missing: `skein's mod is type-checked with ${entry} before a claude version can be rolled out. Not fetched yet: claude versions are tested once skein has it. Moving it is a change to src/typescript.version, checked in CI first.`,
    there: `skein's mod is type-checked with ${entry} before a claude version can be rolled out. It is in the fleet's store. Moving it is a change to src/typescript.version, checked in CI first.`,
  };
  const row = async () => {
    await page.evaluate(() => loadVersions());
    await page.waitForTimeout(300);
    return page.$$eval("#upd-versions .upd-typescript", els => els.map(e => ({
      text: e.textContent.replace(/\s+/g, " ").trim(),
      buttons: e.querySelectorAll("button").length,
    })));
  };
  check("with no TypeScript in the depot, the pane shows the pin and that it is not fetched",
    await row(), [{ text: `TypeScript · ${W.missing}`, buttons: 0 }]);
  fs.mkdirSync(path.join(fx.root, "fleet", ".skein", "depot", "typescript", entry), { recursive: true });
  check("once it is in the depot, the pane says so, and still offers nothing to press",
    await row(), [{ text: `TypeScript · ${W.there}`, buttons: 0 }]);
  check("and no Roll out anywhere in the versions view names it",
    await page.$$eval("#upd-versions button", (els, entry) => els.filter(b => b.dataset.e === entry).length, entry), 0);
}

// --- and nothing threw ------------------------------------------------------------------------------
sayBlips();
check("the pane raised no page errors", errors, []);

await browser.close();
github.close();
const failed = report();
const leftRunning = stopThenRemove([fx.root]);
process.exit(failed.length || leftRunning.length ? 1 : 0);

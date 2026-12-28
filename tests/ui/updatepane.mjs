// Settings → Update on /next in a real browser (SKEIN-486, carried to /next by SKEIN-1724).
//
// **This suite exists because the node tests all passed and the pane was still wrong.** They cover
// the pure halves — the verdict, the CLI row — and both of the defects below live in the wiring
// between a fetch, a timer and a table cell, which is exactly what a stubbed document cannot see.
// Found by opening the page and reading it, which is the whole argument for a browser tier.
//
// # How each check is made to fail (SKEIN-1724, each planted alone, the page rebuilt, run, restored)
//
// - The re-read at the end of `loadUpdate` deleted: "the pane shows it rather than staying on the
//   first empty reading" (and the token checks, which wait on the same late answer).
// - `UPD_WORDS.tokenRefused` answering the `env` sentence for every source: the source loop.
// - The `token_refused` test dropped from `drawUpdate`: "says nothing of the kind when…".
// - `!c.automatic` dropped from `updVersionView`: "no Claude Code row offers a Roll out".
// - Roll out posting at once instead of opening the row's confirmation: "Roll out asks in the row
//   first, and sends nothing".
// - `waitingReason` not called for each box: "each box that has not moved says what holds it back".
// - The failed fetches not drawn in `updVersionsHtml`, or `next_try` left out of the server's answer:
//   "a toolchain that could not be fetched…".
// - The TypeScript line dropped: "with no TypeScript in the depot…".
//
//   node tests/ui/updatepane.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger, seeing } from "./harness/browser.mjs";
import { stub } from "./harness/github.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
const API_TOKEN = "t".repeat(64);

// The smallest fixture that serves a settings dialog: a store, a home, and a token. No box, no
// tmux, no transcript — the Update pane asks about skein, not about the fleet's contents.
function makeFixture() {
  const root = freshFixture(fixtureRoot(), "ui-updatepane");
  fs.mkdirSync(path.join(root, "home"), { recursive: true });
  fs.mkdirSync(path.join(root, "home", "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(root, "home", "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(root, "home", "config.json"), JSON.stringify({}));
  fs.writeFileSync(path.join(root, "home", "repos.json"), "[]");
  // GitHub was asked for the latest release just now, so the server does not ask in this suite, and
  // what it said is newer than any build that runs it.
  fs.writeFileSync(path.join(root, "home", "released.json"), JSON.stringify({ asked: Math.floor(Date.now() / 1000), tag: "v999.0.0" }));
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
// (src/update.rs) and the pane's abbreviation both expect a sha to have.
const REMOTE_SHA = "deadbeef".repeat(5);

const fx = makeFixture();
const door = await openDoor();
const github = await createGitHub(REMOTE_SHA);
await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: path.join(fx.root, "home"),
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    // Without these two the pane's `/api/update` asks the real, unauthenticated api.github.com
    // about the owner's own repository (UI-3). Both point at the fixture instead, so the request
    // never leaves the machine.
    SKEIN_GITHUB_API: github.url,
    SKEIN_SOURCE_URL: "https://github.com/acme/skein.git",
    // The stored token, and the stub above refuses it (SKEIN-1172).
    GH_TOKEN: STORED_TOKEN,
  },
});
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
const { errors, sayBlips } = erring(page, { say: (kind, text) => `${kind}: ${text}` });
// A browser dialog is what this pane must never raise (its confirmations are in the page).
const dialogs = [];
page.on("dialog", d => { dialogs.push(d.message()); d.dismiss().catch(() => {}); });
const textOf = sel => page.$eval(sel, e => e.textContent.trim()).catch(() => "");
// On screen, waited for and re-measured, or why not. `drawUpdate` replaces the pane's whole
// innerHTML on every reading (the remote, the versions, and the 1.2s re-read until the remote
// settles), and `locator.boundingBox` is two protocol calls — find, then measure — so a redraw
// between them measured a detached node and read as "not on screen" (SKEIN-751's defect; master's CI,
// SKEIN-1838). `mustSee` measures again after a repaint instead of answering with the first miss.
const mustSee = seeing(page);
const onScreen = sel => mustSee(sel, sel).then(() => true, e => e.message);
const until = async (fn, arg, why) => {
  try { await page.waitForFunction(fn, arg, { timeout: 5000 }); return true; }
  catch { check(why, "it never happened", "it happened"); return false; }
};

await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await page.waitForFunction(() => typeof go === "function" && typeof showUpdate === "function");
await page.evaluate(() => go("settings"));
await page.click('.setnav [data-setting="update"]');

// --- it is a pane somebody can reach, and it is on screen -----------------------------------------
{
  const nav = await page.$$eval(".setnav [data-setting] .t", els => els.map(e => e.textContent.trim()));
  check("Update is one of the settings pages", nav.includes("Update"), true);
  check("and it is actually on screen, not merely in the DOM", await onScreen("#update #updverdict"), true);
  check("and the palette reaches it too",
    await page.evaluate(() => palCommands().some(c => c.label === "Update skein" && c.meta === "Settings")), true);
}

// --- a newer release is said, and is gone once it is not newer -----------------------------------------
//
// Fails if the notes are drawn only with the pane open, if the page does not read `/api/update/release`
// again when the stream names it, or if the VM's command loses its Copy.
{
  await page.waitForSelector("#updreleased", { timeout: 5000 }).catch(() => {});
  const notes = () => page.evaluate(() => ["settingsnote", "updatenote"].map(id => document.getElementById(id).textContent));
  check("a newer release is said beside Settings and beside Update", await notes(), ["999.0.0 is out", "999.0.0 is out"]);
  check("and in the pane, on screen", await onScreen("#updreleased"), true);
  check("with the page's own button, where skein is in no VM of its own",
    [await textOf("#updreleasedline"), await page.locator("#updreleasedcmd").count()],
    ["skein 999.0.0 is out. Press Update skein, below, to get it.", 0]);
  let said = { version: "999.0.0", skein: true, machine: "skein-fleet update" };
  await page.route("**/api/update/release", r => r.fulfill({ json: said }));
  await page.evaluate(() => NX_STALE["/api/update/release"]());
  await until(() => !!document.getElementById("updreleasedcmd"), null, "the VM's update is offered");
  check("the VM's update is the host's command, to copy",
    [await textOf("#updreleasedcmd"), await page.getAttribute("#updreleased [data-copy]", "data-copy")], ["skein-fleet update", "skein-fleet update"]);
  for (const [name, width, height] of [["1440", 1440, 900], ["390", 390, 844]]) {
    await page.setViewportSize({ width, height });
    const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    check(`at ${name}px it is on screen and nothing is wider than the page`, [await onScreen("#updreleased"), over], [true, 0]);
  }
  await page.setViewportSize({ width: 1400, height: 900 });
  said = { version: "", skein: false, machine: null };
  await page.evaluate(() => NX_STALE["/api/update/release"]());
  await until(() => !document.getElementById("updreleased"), null, "the line goes");
  check("once nothing is older, nothing is said", [await notes(), await page.locator("#updreleased").count()], [["", ""], 0]);
  await page.unroute("**/api/update/release");
}

// --- the remote arrives LATE, and the pane has to notice -------------------------------------------
//
// `update::available` answers from a remembered reading and refreshes behind the caller, so the
// first read of a cold server says "not asked yet". A pane that drew that once said `github
// unknown` for as long as it stayed open, while the API had the sha the whole time. The pane does
// not poll for it: the server names `/api/update` on the event stream when the reading lands
// (SKEIN-1523), so this fails if that event is not sent or the page does not act on it. The
// `fetch` below is the test's own reading of the API, never the pane's.
{
  let cell = "", api = null;
  for (let i = 0; i < 40; i++) {
    await page.waitForTimeout(400);
    api = await page.evaluate(async () => (await (await fetch("/api/update")).json()));
    cell = await textOf('#update tr[data-rev="remote"] td');
    if (api?.skein?.remote && cell && cell !== "unknown") break;
  }
  check("GitHub answered with the fixture's sha", api?.skein?.remote, REMOTE_SHA);
  check("and the pane shows it rather than staying on the first empty reading",
    !!api?.skein?.remote && cell.length === 12 && api.skein.remote.startsWith(cell), true);
}

// --- on a phone no version or word is cut in two (SKEIN-2127) ---------------------------------------
//
// What would make it fail: a row's three cells side by side at 390px, where the table takes the
// room from inside the version. The address is as long as a real one, since a short one leaves room.
{
  const long = async route => { const r = await route.fetch(), d = await r.json(); return route.fulfill({ response: r, json: { ...d, skein: { ...d.skein, url: "https://github.com/acme-platform-team/skein.git" } } }); };
  await page.route("**/api/update", long);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.evaluate(() => loadUpdate());
  await until(() => document.querySelector('#update tr[data-rev="remote"]').textContent.includes("acme-platform-team"), null, "the longer address is drawn");
  const cells = await page.evaluate(() => [...document.querySelectorAll("#update .updrevs :is(th, td:nth-child(2) > *, td:last-child)")].map(e => {
    const r = document.createRange();
    r.selectNodeContents(e);
    return { said: e.textContent, lines: new Set([...r.getClientRects()].map(b => Math.round(b.bottom))).size, words: e.textContent.trim().split(/\s+/).length };
  }));
  check("on a phone each row says its version whole", cells.length >= 9, true);
  check("and no word of a row is broken", cells.filter(c => c.lines > c.words), []);
  await page.unroute("**/api/update", long);
  await page.setViewportSize({ width: 1400, height: 900 });
  await page.evaluate(() => loadUpdate());
}

// --- a stored token GitHub refuses: the check asks again without it, and the pane says so -----------
//
// (SKEIN-1172, SKEIN-1179.) The sentence names where THIS token is replaced: the fixture's is
// `$GH_TOKEN`, which the cockpit cannot replace.
{
  // The host command is the server's own, by how the fleet runs (SKEIN-2079).
  const setToken = await page.evaluate(async () => (await (await fetch("/api/update")).json()).set_gh_token);
  check("the server says which host command sets $GH_TOKEN", /^sbx secret set github --sandbox \S+$/.test(setToken), true);
  const WORDS = {
    env: `GitHub refused the token in $GH_TOKEN, so the check asked without it. Set a new one where skein-server gets its environment (${setToken} on your host), then restart skein.`,
    repo: "GitHub refused the token you stored for this repository, so the check asked without it. Replace it under Settings → GitHub identities.",
    read: "GitHub refused your read token, so the check asked without it. Replace it under Settings → GitHub identities → Read-only token.",
    gh: "GitHub refused the gh login of the fleet sandbox skein runs in, so the check asked without it. Run gh auth login again in that sandbox's own shell (not in a box, whose home is its own), then restart skein.",
  };
  check("the stored token was tried, refused, and the answer came from an ask without it",
    [heard[0], heard.includes("")], [`Bearer ${STORED_TOKEN}`, true]);
  const told = await page.evaluate(async () => (await (await fetch("/api/update")).json()).token_source);
  check("the server says the check ran on $GH_TOKEN", told, "env");
  check("the pane says $GH_TOKEN was refused, and where to replace it", await textOf("#updtoken"), WORDS.env);
  for (const [source, words] of Object.entries(WORDS)) {
    const said = await page.evaluate(source => {
      const was = UPD.state.token_source;
      UPD.state.token_source = source;
      drawUpdate();
      const text = document.getElementById("updtoken")?.textContent.trim() || "";
      UPD.state.token_source = was;
      drawUpdate();
      return text;
    }, source);
    check(`a refused token from ${source} is sent where that one is replaced`, said, words);
  }
  const without = await page.evaluate(() => {
    UPD.state.skein.token_refused = false;
    drawUpdate();
    const shown = !!document.getElementById("updtoken");
    UPD.state.skein.token_refused = true;
    drawUpdate();
    return shown;
  });
  check("and says nothing of the kind when the token was not refused", without, false);
}

// --- a reading that fails after one that worked is said, over what the last one drew ---------------
{
  const refuse = r => r.fulfill({ status: 500, contentType: "text/plain", body: "the disk is full" });
  await page.route("**/api/update", refuse);
  await page.evaluate(() => loadUpdate(true));
  check("a failed reading says so, with the server's reason", await textOf("#updunread"),
    "Could not read the update state again: the disk is full. What is below is as it was last read.");
  check("and what was read before stays under it", !!(await textOf("#updverdict")), true);
  await page.unroute("**/api/update", refuse);
  await page.evaluate(() => loadUpdate(true));
  check("and it goes once the state is read", await page.locator("#updunread").count(), 0);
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
  const shown = await textOf('#update tr[data-rev="running"] td');
  const bare = String(api?.skein?.running || "").replace(/-dirty$/, "");
  check("the running revision is a prefix of the real one, never a truncated marker",
    [!!bare, bare.startsWith(shown), shown.length > 0], [true, true, true]);
}

// --- Claude Code rolls out by itself above its floor, so it has no Roll out; Rust keeps its press --
//
// And the press asks in the row it is about, never in a browser dialog; only the confirmed press
// sends anything, and it sends that row's component and entry.
{
  const floor = "2.1.300";
  const passed = { ok: true, at: 0, checks: [] };
  const entry = (name, more = {}) => ({ name, bytes: 3 * 1048576, boxes: [], tested: passed, current: false,
    previous: false, removable: false, ...more });
  const view = { typescript: null, components: [
    { component: "claude", kind: "agent-cli", current: `claude@${floor}`, previous: null, upstream: "2.1.302",
      floor, automatic: true, waiting_to_restart: [],
      entries: [entry(`claude@${floor}`, { current: true }), entry("claude@2.1.301"), entry("claude@2.1.302")] },
    { component: "rust", kind: "rust-toolchain", current: "1.98.0-x86_64-unknown-linux-gnu", previous: null,
      upstream: null, floor: null, automatic: false, waiting_to_restart: [],
      entries: [entry("1.97.0-x86_64-unknown-linux-gnu", { removable: true, tested: null }),
        entry("1.98.0-x86_64-unknown-linux-gnu", { current: true }), entry("1.99.0-x86_64-unknown-linux-gnu")] },
  ] };
  const posted = [];
  await page.route("**/api/fleet/versions", r => r.fulfill({ json: view }));
  await page.route("**/api/fleet/versions/rollout", r => { posted.push(["rollout", r.request().postDataJSON()]); r.fulfill({ json: { ok: true } }); });
  await page.route("**/api/fleet/versions/clean", r => { posted.push(["clean", r.request().postDataJSON()]); r.fulfill({ json: { freed: 5 * 1048576 } }); });
  try {
    await page.evaluate(() => loadVersions());
    if (await until(() => document.querySelectorAll("#updversions .updentry").length === 6, undefined, "the version rows are drawn")) {
      const rows = await page.$$eval("#updversions .updentry", els => els.map(e => ({
        name: e.querySelector("code")?.textContent || "",
        buttons: [...e.querySelectorAll("button")].map(b => b.textContent.trim()),
      })));
      check("no Claude Code row offers a Roll out, whether or not it passed",
        rows.filter(r => r.name.startsWith("claude@")).map(r => r.buttons), [[], [], []]);
      check("and a Rust toolchain that passed still does, and the removable one offers Remove",
        rows.filter(r => !r.name.startsWith("claude@")).map(r => [r.name.slice(0, 6), r.buttons]),
        [["1.99.0", ["Roll out"]], ["1.98.0", []], ["1.97.0", ["Roll out", "Remove"]]]);
      check("the floor is said in the approved words", await textOf("#updversions .updfloor"),
        `claude ${floor} is the floor: the oldest version boxes may run, and the one CI checks skein's mod against. Each newer version that passes skein's own test of the mod rolls out by itself, and boxes move onto it when idle. Moving the floor is a change to src/claude-code.version, checked in CI first.`);

      const E = "1.99.0-x86_64-unknown-linux-gnu";
      await page.click(`#updversions .updentry[data-entry="${E}"] [data-upd="rollout"]`);
      check("Roll out asks in the row first, and sends nothing",
        [await textOf(`#updversions .updentry[data-entry="${E}"] .updask > span`), posted.length],
        [`Roll out ${E}? Boxes started from now run it. Running boxes keep their version until they are idle, then restart onto it with their conversation reopened.`, 0]);
      await page.click(`#updversions .updentry[data-entry="${E}"] [data-upd="keep"]`);
      check("Cancel closes the question and sends nothing",
        [await page.locator("#updversions .updask").count(), posted.length], [0, 0]);
      await page.click(`#updversions .updentry[data-entry="${E}"] [data-upd="rollout"]`);
      await page.click(`#updversions .updentry[data-entry="${E}"] [data-upd="rollout-go"]`);
      if (await until(() => document.getElementById("updversaid")?.textContent.startsWith("Rolled out"), undefined, "the rollout is answered")) {
        check("the confirmed Roll out sends that component and entry, and says so in the pane",
          [posted, await textOf("#updversaid")], [[["rollout", { component: "rust", entry: E }]], `Rolled out ${E}.`]);
      }
      const R = "1.97.0-x86_64-unknown-linux-gnu";
      posted.length = 0;
      await page.click(`#updversions .updentry[data-entry="${R}"] [data-upd="remove"]`);
      check("Remove asks in the row first, and sends nothing",
        [await textOf(`#updversions .updentry[data-entry="${R}"] .updask > span`), posted.length],
        [`Remove ${R}? No box uses it, and it is not the current version or the one kept for rollback.`, 0]);
      await page.click(`#updversions .updentry[data-entry="${R}"] [data-upd="remove-go"]`);
      if (await until(() => document.getElementById("updversaid")?.textContent.startsWith("Removed"), undefined, "the removal is answered")) {
        check("the confirmed Remove sends that kind and name, and says what it freed",
          [posted, await textOf("#updversaid")], [[["clean", { kind: "rust-toolchain", names: [R] }]], `Removed ${R} (5M).`]);
      }
      check("and no browser dialog was raised", dialogs, []);
    }
  } finally {
    await page.unroute("**/api/fleet/versions");
    await page.unroute("**/api/fleet/versions/rollout");
    await page.unroute("**/api/fleet/versions/clean");
  }
}

// --- a box that has not moved onto a new version says what holds it back (SKEIN-1680) ---------------
{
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
    await page.evaluate(() => { UPD.said = null; loadVersions(); });
    const drawn = await until(n => document.querySelectorAll("#updversions .updwhy").length === n, held.length,
      "the pane draws a row for each box that has not moved");
    if (drawn) {
      check("each box that has not moved says what holds it back, in its own sentence",
        await page.$$eval("#updversions .updwhy", els => els.map(e => [e.dataset.box, e.textContent.trim()])), [
          ["web-main", "web-main is in the middle of a turn. It moves once the turn is over."],
          ["web-dev", "web-dev has something else running: node (pid 20), 1 more. It moves once that has stopped."],
          ["web-old", "web-old will not move by itself: its session started before skein could tell a finished turn from one with a subagent still at work. Restart it once, and after that it moves when idle."],
          ["web-rest", "web-rest is idle. It moves once it has stayed idle for 10 minutes."],
        ]);
      check("under the count of boxes still to move", await textOf("#updversions .updcount"),
        "4 running boxes have not moved onto it yet.");
      check("and the sentences are on screen, not merely in the DOM", await onScreen("#updversions .updwhy"), true);
    }
  } finally {
    await page.unroute("**/api/fleet/versions");
  }
}

// --- a Rust toolchain that could not be fetched, with its reason (SKEIN-1416) ------------------------
//
// The real server's `/api/fleet/versions` over a record of two failed fetches: one as a failed fetch
// leaves it, tried three times and so due two hours after the last, and one with no tries recorded.
{
  const file = path.join(fx.root, "home", "versions.json");
  const had = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : null;
  const entry = "1.80.0-x86_64-unknown-linux-gnu";
  const old = "1.79.0-x86_64-unknown-linux-gnu";
  const why = "error: could not download file\ncaused by: no such host <static.example>";
  const record = had ? JSON.parse(had) : {};
  fs.writeFileSync(file, JSON.stringify({ ...record, failed: { ...record.failed, [entry]: why, [old]: why },
    tried: { ...record.tried, [entry]: { at: Math.floor(Date.now() / 1000) - 60, times: 3 } } }));
  try {
    await page.evaluate(() => loadVersions());
    if (await until(() => document.querySelector("#updversions .updfailed"), undefined, "the failed fetch is drawn")) {
      check("a toolchain that could not be fetched is named with its reason and its next try, and offers nothing to press",
        await page.$$eval("#updversions .updfailed", els => els.map(e => [e.closest(".updcomp").dataset.component,
          e.querySelector("span").textContent, e.querySelector("pre").textContent, e.querySelectorAll("button").length])),
        [["rust", `Could not add ${old} to the fleet's store. skein tries again by itself soon.`, why, 0],
          ["rust", `Could not add ${entry} to the fleet's store. skein tries again by itself in about 2 hours.`, why, 0]]);
      check("and it is on screen, not merely in the DOM", await onScreen("#updversions .updfailed pre"), true);
    }
  } finally {
    if (had === null) fs.rmSync(file); else fs.writeFileSync(file, had);
  }
}

// --- the TypeScript the mod's check runs: shown, and never rolled out (SKEIN-1396) ------------------
//
// The real server's `/api/fleet/versions` over the fixture fleet: first with no TypeScript in its
// depot, then with the pinned one's directory there.
{
  const pin = fs.readFileSync(new URL("../../src/typescript.version", import.meta.url), "utf8").trim();
  const entry = `typescript@${pin}`;
  const W = {
    missing: `skein's mod is type-checked with ${entry} before a claude version can be rolled out. Not fetched yet: claude versions are tested once skein has it. Moving it is a change to src/typescript.version, checked in CI first.`,
    there: `skein's mod is type-checked with ${entry} before a claude version can be rolled out. It is in the fleet's store. Moving it is a change to src/typescript.version, checked in CI first.`,
  };
  const row = async want => {
    await page.evaluate(() => loadVersions());
    await page.waitForFunction(w => document.querySelector("#updversions .updts")?.textContent.replace(/\s+/g, " ").trim() === w,
      want, { timeout: 5000 }).catch(() => {});
    return page.$$eval("#updversions .updts", els => els.map(e => ({
      text: e.textContent.replace(/\s+/g, " ").trim(),
      buttons: e.querySelectorAll("button").length,
    })));
  };
  check("with no TypeScript in the depot, the pane shows the pin and that it is not fetched",
    await row(`TypeScript · ${W.missing}`), [{ text: `TypeScript · ${W.missing}`, buttons: 0 }]);
  fs.mkdirSync(path.join(fx.root, "fleet", ".skein", "depot", "typescript", entry), { recursive: true });
  check("once it is in the depot, the pane says so, and still offers nothing to press",
    await row(`TypeScript · ${W.there}`), [{ text: `TypeScript · ${W.there}`, buttons: 0 }]);
  check("and no Roll out anywhere in the versions view names it",
    await page.$$eval("#updversions button", (els, entry) => els.filter(b => b.dataset.e === entry).length, entry), 0);
}

// --- a finished update never reloads the page over what is typed on it (SKEIN-2072) ------------------
//
// The log is faked as an update that has just ended well; `window.__stayed` is gone once the page
// reloads. What would make this fail: the reload not asking whether anything was typed, or, on a
// page with nothing typed (a search typed is nothing to keep), no longer happening by itself.
{
  await page.route("**/api/update/log?*", r => r.fulfill({ json: { text: "", at: 0, done: true, ok: true } }));
  const ready = () => page.waitForFunction(() => typeof go === "function" && typeof tailUpdate === "function");
  const stayed = () => page.evaluate(() => window.__stayed === true).catch(() => false);
  const reloaded = async () => {
    for (let i = 0; i < 60; i++) { if (!(await stayed())) return true; await page.waitForTimeout(100); }
    return false;
  };
  try {
    await page.evaluate(() => { window.__stayed = true; go("settings"); });
    await page.click('.setnav [data-setting="fleet"]');
    const field = page.locator('#fleetset [data-fs="fleet_memory"], [data-fs="fleet_memory"]').first();
    await field.click();
    await page.keyboard.type("12");
    const typed = await field.inputValue();
    await page.evaluate(() => tailUpdate());
    const offer = page.locator("#notices button[data-notice-act]");
    const offered = await offer.waitFor({ timeout: 8000 }).then(() => true, () => false);
    check("with something typed, a finished update offers the reload and does not do it",
      [offered, await stayed(), await field.inputValue().catch(() => null)], [true, true, typed]);
    if (offered) {
      check("and says why", (await textOf("#notices .ntext")).startsWith("skein is updated. This page has not reloaded by itself"), true);
      await offer.click();
      check("its Reload reloads the page", await reloaded(), true);
    }
    await ready();
    await page.evaluate(() => { window.__stayed = true; });
    await page.locator("#rfilter").pressSequentially("al");
    await page.evaluate(() => tailUpdate());
    check("with nothing typed but a filter, it reloads by itself", await reloaded(), true);
    await ready();
    // SKEIN-2097. A roll back is another build's page as much as an update is. What would make this
    // fail: the page saying which build runs and staying the other one's.
    const passed = change => async r => { const res = await r.fetch(); await r.fulfill({ response: res, json: change(await res.json()) }); };
    let rolled = false, sealed = null, sealSent = null, rollAnswer = null;
    await page.route("**/api/update", passed(u => ({ ...u, seal: sealed ? null : { to: 7, changes: ["one file each"] },
      skein: { ...u.skein, previous: { name: "r-1", build: "1234567" }, release: null } })));
    // Seal update. What would make this fail: the press not asked about first, not sent, sent for
    // another schema than the one shown, or its answer or its refusal not said.
    let refuseSeal = true;
    await page.route("**/api/update/seal", r => {
      sealSent = r.request().postDataJSON();
      if (refuseSeal) return r.fulfill({ status: 409, json: { error: "the disk is full" } });
      sealed = true;
      return r.fulfill({ json: { sealed: 7 } });
    });
    await page.evaluate(() => { window.__stayed = true; go("settings"); showSetting("update"); });
    await page.click("#updsealbtn");
    check("Seal update asks before it sends anything", [await page.locator("#updsealask").isVisible(), sealSent], [true, null]);
    await page.click("#updsealgo");
    await page.locator("#updsealsaid").waitFor();
    check("a refused seal says why, and what it would seal is still offered",
      [sealSent, await textOf("#updsealsaid"), await page.locator("#updsealbtn").count()], [{ to: 7 }, "Could not seal: the disk is full", 1]);
    refuseSeal = false;
    await page.click("#updsealbtn");
    await page.click("#updsealgo");
    await page.waitForFunction(() => /^Sealed\./.test(document.querySelector("#updsealsaid")?.textContent || "")).catch(() => {});
    await page.locator("#updseal").waitFor({ state: "detached" }).catch(() => {});
    check("a seal says it is done, and there is nothing left to seal",
      [await textOf("#updsealsaid"), await page.locator("#updsealbtn").count()], ["Sealed. The build before can no longer open your data.", 0]);
    // Roll back refused, and one that nothing came of within its minute. What would make these fail:
    // a refusal watched for as if it were a roll, or the wait ending with nothing said.
    await page.route("**/api/update/rollback", r => r.fulfill(rollAnswer));
    const roll = async () => { await page.click("#updroll"); await page.click("#updrollgo"); };
    rollAnswer = { status: 500, json: { error: "the link would not move" } };
    await roll();
    await page.waitForFunction(() => /^Could not roll/.test(document.querySelector("#updrollsaid")?.textContent || "")).catch(() => {});
    check("a refused roll back says why, and stays on this build",
      [await textOf("#updrollsaid"), await stayed()], ["Could not roll: the link would not move", true]);
    rollAnswer = { json: { rolled: "back" } };
    const sent = page.waitForResponse(r => new URL(r.url()).pathname === "/api/update/rollback");
    await roll();
    await sent;
    await page.evaluate(() => { const real = Date.now.bind(Date); window.__now = Date.now; Date.now = () => real() + 61_000; });
    await page.waitForFunction(() => /did not take/.test(document.querySelector("#updrollsaid")?.textContent || ""), null, { timeout: 15_000 }).catch(() => {});
    await page.evaluate(() => { Date.now = window.__now; });
    check("a roll back no other build answers for says it did not take", [/^The restart did not take: after 60 seconds/.test(await textOf("#updrollsaid")), await stayed()], [true, true]);
    await page.unroute("**/api/update/rollback");
    await page.route("**/api/health", passed(h => (rolled ? { ...h, build: "1234567" } : h)));
    await page.route("**/api/update/rollback", r => { rolled = true; return r.fulfill({ json: { rolled: "back" } }); });
    await page.evaluate(() => { window.__stayed = true; go("settings"); showSetting("update"); });
    await page.click("#updroll");
    await page.click("#updrollgo");
    check("a roll back reloads the page onto the build that answers", [await reloaded(), rolled], [true, true]);
    await ready();
    // SKEIN-2163. A tab that pressed nothing: its stream opens again, which wakes what waits for that,
    // and another build answers. What would make this fail: the page not asking which build answers,
    // a reload onto the same build, or a reload over what is typed.
    {
      let build = "1111111";
      const tab = await browser.newPage();
      await tab.route("**/api/health", passed(h => ({ ...h, build })));
      const asked = () => tab.waitForResponse(r => new URL(r.url()).pathname === "/api/health", { timeout: 8000 });
      const first = asked();
      await tab.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
      await first;
      await tab.waitForFunction(() => document.getElementById("live").classList.contains("on"));
      await tab.evaluate(() => { window.__stayed = true; });
      const again = async () => { const a = asked(); await tab.evaluate(() => { for (const wake of nxEveryWait()) wake(); }); await a; };
      const here = () => tab.evaluate(() => window.__stayed === true).catch(() => false);
      await again();
      await tab.waitForTimeout(3000);
      check("a tab whose stream opens again on the same build stays", [await here(), await tab.locator("#notices").count()], [true, 0]);
      await tab.evaluate(() => { go("settings"); showSetting("fleet"); });
      const box = tab.locator('[data-fs="fleet_memory"]').first();
      await box.click();
      await tab.keyboard.type("12");
      build = "2222222";
      await again();
      const button = tab.locator("#notices button[data-notice-act]");
      const told = await button.waitFor({ timeout: 8000 }).then(() => true, () => false);
      check("on another build, with something typed, it offers the reload and does not do it", [told, await here()], [true, true]);
      await tab.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
      await tab.waitForFunction(() => document.getElementById("live").classList.contains("on"));
      await tab.evaluate(() => { window.__stayed = true; });
      await again();
      build = "3333333";
      await again();
      let gone = false;
      for (let i = 0; i < 60 && !gone; i++) { gone = !(await here()); await tab.waitForTimeout(100); }
      check("on another build, with nothing typed, it reloads by itself", gone, true);
      await tab.close();
    }
    // SKEIN-2097. A question dialog's options are buttons, so a pick is no `input` event. What would
    // make this fail: the reload asking only whether anything was typed.
    const ask = { source: "permission", need: "you", repo: "alpha", name: "alpha-main", id: "toolu_1", ref: "pickd", headline: "It asks", state: "waiting", waiting_secs: 5, url: "", asked: new Date().toISOString(),
      permission: { tool: "AskUserQuestion", rules: [], rule_lines: [], agent: "", input: { questions: ["Which format?", "How often?"].map(question => ({ question, header: "", multiSelect: false,
        options: [{ label: "The first", description: "" }, { label: "The second", description: "" }] })) } } };
    await page.route("**/api/queue", r => r.fulfill({ json: { standing: { standing: "needs-you", rows: 1 }, waiting: [ask] } }));
    await page.route("**/api/events*", r => r.abort());
    await page.reload({ waitUntil: "domcontentloaded" });
    await ready();
    // The first boxes read can open the setup walk, so the Inbox is gone to after it.
    await page.waitForFunction(() => NX.boxesAt > 0);
    await page.evaluate(() => { window.__stayed = true; go("inbox"); return loadQueue(); });
    const pick = page.locator("#inboxdetail [data-pick]").first();
    await pick.click();
    await page.evaluate(() => tailUpdate());
    const held = await offer.waitFor({ timeout: 8000 }).then(() => true, () => false);
    check("with an option picked and not sent, a finished update offers the reload and does not do it",
      [held, await stayed(), await pick.getAttribute("aria-pressed").catch(() => null)], [true, true, "true"]);
  } finally {
    for (const at of ["**/api/update/log?*", "**/api/queue", "**/api/events*", "**/api/update", "**/api/health", "**/api/update/rollback", "**/api/update/seal"]) await page.unroute(at);
  }
}

// --- and nothing threw ------------------------------------------------------------------------------
sayBlips();
check("the pane raised no page errors", errors, []);

await browser.close();
github.close();
const failed = report();
const leftRunning = stopThenRemove([fx.root]);
process.exit(failed.length || leftRunning.length ? 1 : 0);

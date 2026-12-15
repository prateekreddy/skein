// Browser smoke test: launch the real `skein-server` against a throwaway workspace and walk the
// cockpit at /next the way a person does — find the box in the rail, open its tabs, step into a
// folder, open a doc, read its conversation.
//
// Why this exists: the Files tab shipped with every directory row *rendered and then hidden* by an
// unrelated CSS rule (`body.docked .dir`), so no folder could be entered and nothing inside one was
// reachable. Nothing caught it — not the unit tests, not `tests/server.rs` (the API was perfect),
// not clippy. Only a browser could see it. So the rule here is: **assert what is VISIBLE**, never
// what merely exists in the DOM. `mustSee` is the whole point of this file; `page.$` is not enough.
//
// **What this has that the `next-*` suites do not: nothing is faked between the page and the
// server.** `next-box.mjs` answers Files and the Transcript in the browser, so it holds what the
// page draws from a given answer. Here the answers are the real server's: Files lists inside a real
// namespace (`boxlikeNamespace`, the crossing `place` uses) and the Transcript reads a real 300 KB
// record. The one thing faked is `/api/fleet/resources`, for the reason given at the gauges below.
//
// Moved from the current cockpit by SKEIN-1732. Left with it, for the swap's step 4: the Diff and
// Session tabs, voice, and the AI enrichment switch, which the owner dropped (docs/designs/
// cockpit-swap.md); the host-clone fallback and its "nothing but .git" note, which /next never
// asks for, since its Files reads the whole box or says why it cannot; and the workspace-escape
// refusal, which a whole-box listing has no workspace to escape. Carried elsewhere, and not
// repeated here: the base branch (`next-repo.mjs`), the plugin switch and the sandbox's measured
// size (`next-fleetset.mjs`), the agent's terminal (`next.mjs`).
//
// # How each check was made to fail
//
// Each was planted in /next's code, the page rebuilt, and the suite run; the check named went red:
//
// - `listDir` drawing a directory as a file row (`e.dir` read as false): "folders are visible, not
//   just present in the DOM", and the checks after it that step into one.
// - `readFile` drawing markdown as raw text: "a markdown file opens and renders".
// - `readFile` not taking over a relative link's click: "a relative link in a doc opens that file,
//   and the list follows it", reading "the link did not land on README". The browser has then
//   followed the link off the page, so every check after it that needs the page goes red too.
// - box-transcript.js leaving `m.tools` undrawn: "tool calls are summarised and their payloads left out".
// - `renderGauges` marking no row hot: "memory close to the ceiling is marked, and a comfortable
//   fleet is not".
//
// Run:  node tests/ui/smoke.mjs          (see tests/ui/README.md for the one-time setup)
// Exits non-zero on the first failure per check, prints a summary, and leaves a screenshot behind.

import { chromium } from "playwright";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { boxlikeNamespace, fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger, seeing, settler, texter } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const BOX = "smoke-box";
// A box the registry knows and `sbx ls` does not report, so: not running.
const STOPPED = "bare-box";

// ---------- fixture: a tiny workspace with the shapes that have actually broken ----------
async function makeFixture() {
  const root = freshFixture(fixtureRoot(), "skein-ui");
  const ws = path.join(root, "workspace");
  fs.mkdirSync(path.join(ws, "docs", "nested"), { recursive: true });
  fs.writeFileSync(path.join(ws, "README.md"), "# smoke\n\nRead [the guide](docs/guide.md).\n");
  fs.writeFileSync(path.join(ws, "notes.txt"), "plain text\nand an uncommitted edit\n");
  fs.writeFileSync(path.join(ws, "docs", "guide.md"), "# Guide\n\nBack to [the readme](../README.md).\n");
  fs.writeFileSync(path.join(ws, "docs", "nested", "deep.md"), "# Deep\n");
  fs.symlinkSync(path.join(ws, "docs"), path.join(ws, "linked"));  // a symlink to a directory
  // The repo's store (SKEIN-1950), which `repos.json` below names. Each box's registry entry is in
  // its own reports under the fleet root (SKEIN-1948), `STOPPED`'s included: the board lists every
  // box that has reports, whichever repo it is in. No `dir`: where a box's checkout is comes from its
  // placement record below (SKEIN-1954).
  fs.mkdirSync(path.join(root, "store"), { recursive: true });
  for (const [name, entry] of [[BOX, { branch: "main" }], [STOPPED, { branch: "master" }]]) {
    const reports = path.join(root, "fleet", ".skein", "reports", name);
    fs.mkdirSync(reports, { recursive: true });
    fs.writeFileSync(path.join(reports, "registry.json"), JSON.stringify({ ...entry, lastSeen: new Date().toISOString() }));
  }
  // Stand-in for sbx: the cockpit asks it for the fleet, and must never reach the real one.
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  const sbx = path.join(bin, "sbx");
  writeExecutable(sbx, `#!/usr/bin/env bash
case "$1" in
  ls)   echo '[{"name":"${BOX}","status":"running","agent":"claude","workspace":"${ws}"}]'; exit 0 ;;
  exec) exec bash -c "\${@: -1}" ;;
esac
exit 0
`);
  // the box's own conversation record — what the Transcript tab reads instead of the screen
  // Under the box's host state dir, because that is where a placed box's record lives: box-session.sh
  // binds `~/.claude/projects` in from the host, so skein reads it there rather than shelling into the
  // box — which is what lets a STOPPED box still show its conversation.
  const proj = path.join(root, "home", "boxes", BOX, "claude-projects", "-fixture");
  fs.mkdirSync(proj, { recursive: true });
  // 300KB of bookkeeping FIRST, so a 256KB window lands mid-file: that exercises the partial-line
  // drop and the "load older" paging, which a small fixture would silently skip
  const filler = Array.from({ length: 4000 }, (_, i) =>
    JSON.stringify({ type: "mode", mode: "default", n: i, pad: "y".repeat(50) })).join("\n") + "\n";
  fs.writeFileSync(path.join(proj, "session.jsonl"), [
    JSON.stringify({ type: "user", timestamp: "2026-07-31T07:00:00Z", message: { role: "user", content: "the oldest message in the record" } }),
    filler.trimEnd(),
    JSON.stringify({ type: "user", timestamp: "2026-07-31T08:10:00Z", message: { role: "user", content: "why did the board go blank" } }),
    JSON.stringify({ type: "assistant", timestamp: "2026-07-31T08:10:04Z", message: { role: "assistant", content: [
      { type: "thinking", thinking: "private reasoning that is not the conversation" },
      { type: "text", text: "Because the **box rebooted** and tmux started fresh." },
      { type: "tool_use", name: "Bash", input: { command: "uptime -s" } }] } }),
    JSON.stringify({ type: "user", timestamp: "2026-07-31T08:10:05Z", message: { role: "user", content: [{ type: "tool_result", content: "X".repeat(5000) }] } }),
  ].join("\n") + "\n");
  fs.mkdirSync(path.join(root, "home"), { recursive: true });
  fs.writeFileSync(path.join(root, "home", "config.json"), JSON.stringify({}));
  // The placement record: what makes a sandbox one of skein's boxes, and a real namespace to be
  // entered through. `/files?scope=box` lists inside the box's own namespace, and an unstamped
  // record is refused at the crossing's own guard. `boxlikeNamespace` is the same bwrap namespace
  // `place`'s own crossing test uses.
  fs.mkdirSync(path.join(root, "home", "places"), { recursive: true });
  const fleetRoot = path.join(root, "fleet");
  const sock = path.join(fleetRoot, BOX, "session.sock");
  fs.mkdirSync(path.join(fleetRoot, BOX), { recursive: true });
  const box = await boxlikeNamespace(root);
  fs.writeFileSync(
    path.join(root, "home", "places", `${BOX}.json`),
    JSON.stringify({
      sandbox: "skein-fleet",
      ns_pid: box.ns_pid,
      ns_start: box.ns_start,
      generation: box.generation,
      home: path.join(root, "boxhome"),
      tree: ws,
      sock,
    }),
  );
  // A real tmux server on that socket. `fleet_liveness` asks tmux whether the box has a session, so
  // without one the box reads as Stopped and its whole tree cannot be read.
  spawnSync("tmux", ["-S", sock, "new-session", "-d", "-s", "skein-agent", "sleep 600"], { stdio: "ignore" });
  fs.mkdirSync(path.join(root, "home", "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(root, "home", "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(root, "home", "repos.json"), JSON.stringify([
    { id: "smoke", source: "/src/smoke", work: ws, store: path.join(root, "store"), agent: "claude",
      check: "", plane_project: "", sync_connection: "" },
  ]));
  return { root, ws, sbx, bin, boxlike: box.child };
}

// The fleet's API token. Written by the fixture rather than read back after startup: the server
// mints one on first use, and a test that raced that would be flaky for a reason having nothing to
// do with what it is testing. The auth path itself is still exercised end to end — the browser gets
// its cookie from `?t=`, exactly as a person does, and every direct fetch carries the bearer.
const API_TOKEN = "t".repeat(64);
const apiToken = () => API_TOKEN;

// ---------- the check harness ----------
const { check, results, report } = ledger();
// Bound to the page below, once it exists — every one of them asks a question of it.
let page, mustSee, text, settle;
// A box's tab, pressed the way a person presses it.
const openTab = async pane => { await page.click(`#boxtabs [data-pane="${pane}"]`); await settle(900); };
const until = async (f, ms = 10000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};

// ---------- run ----------
const fx = await makeFixture();
const door = await openDoor();
const port = door.port;
const { log } = await startServer({
  door,
  token: apiToken(),
  env: {
    SKEIN_LS_CMD: `${fx.sbx} ls --json`,   // verbatim through `sh -c` — the args matter
    SKEIN_HOME: path.join(fx.root, "home"),   // keep probe/kit installs out of the real store
    // The fixture's own fleet root. `fleet_liveness` scans `<root>/<box>/session.sock` and asks
    // tmux, so this is what makes the box read as Running — pointed at the real /boxes it would
    // answer for whatever boxes this machine happens to be running.
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    PATH: `${fx.bin}:${process.env.PATH}`,    // `sbx` resolves to the stub, never the real CLI
  },
});
const browser = await chromium.launch();
page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
mustSee = seeing(page);
text = texter(page);
settle = settler(page, 700);
// A failing check must report in seconds, not sit on Playwright's 30s default: when the page is
// broken, several checks fail at once and the whole run has to stay quick enough to keep running.
page.setDefaultTimeout(4000);
// Refusals this run provokes ON PURPOSE and asserts elsewhere: the stopped box's whole tree, which
// cannot be read, and probing that the retired collision route is gone. Everything else counts as
// noise.
const EXPECTED_404 = new RegExp(`/api/boxes/${STOPPED}/files|/api/collisions`);
// This list stays BESIDE the structural rule in `harness/browser.mjs::erring` rather than being
// replaced by it, because the two answer different questions and only one of them is answerable
// from the message (SKEIN-1010). The structural rule says who is speaking — the page's own JS, or
// the browser about its own transport. It cannot say that THIS run asked for this refusal, which is
// what the list above is for, and a refusal the suite provoked wants to be silent rather than
// printed every green run as though the network had hiccuped.
const { errors: noise, sayBlips } = erring(page, { expected: m => EXPECTED_404.test(m.location()?.url || "") });
page.on("response", r => { if (r.status() >= 500) noise.push(`[${r.status()}] ${r.url()}`); });

await page.goto(`http://127.0.0.1:${port}/?t=${apiToken()}`, { waitUntil: "domcontentloaded" });
await settle();

console.log("\nthe rail");
await check("the box is found in the rail and opens in a tab", async () => {
  // A repo with nothing open folds to one line (next.mjs), so the box is found the way a person
  // finds one: by typing its name.
  await page.fill("#rfilter", BOX);
  const row = await mustSee(`#railbody .rbox[data-box="${BOX}"]`, "the box's row in the rail");
  if (!(await row.innerText()).includes(BOX)) throw new Error("the row does not name the box");
  await row.click();
  await mustSee(`#tabs .tab[data-tab="${BOX}"]`, "the box's tab");
  await page.fill("#rfilter", "");
});

console.log("\nfiles");
// Every step is inside a check, so a page that has gone somewhere else fails the checks that need
// it, by name, rather than ending the run with nothing reported.
await check("the tab opens on the box's checkout and the list fills", async () => {
  await openTab("files");
  await mustSee('#bp-files .fent[data-file$="README.md"]', "README.md in the checkout");
  if (!(await text("#fcrumbs")).includes("workspace")) throw new Error(`the crumbs read "${await text("#fcrumbs")}"`);
});
// THE regression: directories were rendered, then hidden by `body.docked .dir`
await check("folders are visible, not just present in the DOM", async () => {
  await mustSee('#bp-files .fent.fdir[data-dir$="/docs"]', "the docs/ folder");
  const dirs = await page.$$eval("#bp-files .fent.fdir", els => els.filter(e => e.offsetParent).length);
  if (dirs < 2) throw new Error(`expected docs/ and linked/ on screen, saw ${dirs}`);
});
await check("a symlinked directory lists as a directory", () => mustSee('#bp-files .fent.fdir[data-dir$="/linked"]', "linked/"));
await check("a markdown file opens and renders", async () => {
  await page.click('#bp-files .fent[data-file$="/README.md"]');
  await until(async () => (await text("#fview .fmd h1")) === "smoke", 5000);
  if ((await text("#fview .fmd h1")) !== "smoke") throw new Error(`README did not render: "${await text("#fview")}"`);
});
await check("clicking a folder steps into it", async () => {
  await page.click('#bp-files .fent.fdir[data-dir$="/docs"]');
  await until(async () => (await page.locator('#bp-files .fent[data-file$="/docs/guide.md"]').count()) > 0, 5000);
  if (!(await text("#fcrumbs")).includes("docs")) throw new Error("the breadcrumb did not follow");
  await mustSee('#bp-files .fent[data-file$="/docs/guide.md"]', "guide.md inside docs/");
});
await check("an .md inside a folder opens and renders", async () => {
  await page.click('#bp-files .fent[data-file$="/docs/guide.md"]');
  await until(async () => (await text("#fview .fmd h1")) === "Guide", 5000);
  if ((await text("#fview .fmd h1")) !== "Guide") throw new Error("guide.md did not render");
});
await check("a relative link in a doc opens that file, and the list follows it", async () => {
  await page.click('#fview .fmd a[href="../README.md"]');
  // Waits for the page rather than a fixed time: at load 30 the fetch outlasted `settle` (SKEIN-1549).
  await until(async () => (await text("#fview .fmd h1")) === "smoke", 10000);
  if ((await text("#fview .fmd h1")) !== "smoke") throw new Error("the link did not land on README");
  if (/docs\s*$/.test(await text("#fcrumbs"))) throw new Error("the list did not follow the link out of docs/");
});
await check("the breadcrumb goes back up", async () => {
  await page.click('#bp-files .fent.fdir[data-dir$="/docs"]');
  await until(async () => (await page.locator('#bp-files .fent[data-file$="/docs/guide.md"]').count()) > 0, 5000);
  await page.locator("#fcrumbs .fcr").nth(-2).click();
  await until(async () => (await page.locator('#bp-files .fent[data-file$="/README.md"]').count()) > 0, 5000);
  await mustSee('#bp-files .fent[data-file$="/README.md"]', "README, one folder up");
});
await check("the listing is the box's own tree, read by entering it", async () => {
  const d = await page.evaluate(b => fetch(`/api/boxes/${b}/files?scope=box&path=`).then(r => r.json()), BOX);
  // `enter`, not `socket` or `file`: this listing is read inside the box's namespace, and a host
  // clone answering instead would be `file` with a note saying so.
  if (d.reach !== "enter") throw new Error(`a listing is read by entering the box, got "${d.reach}"`);
});
await check("the open file survives leaving the tab and coming back", async () => {
  await page.click('#bp-files .fent[data-file$="/notes.txt"]');
  await until(async () => (await text("#fview .fraw")).includes("plain text"), 5000);
  await openTab("transcript");
  await openTab("files");
  await until(async () => (await text("#fview .fraw")).includes("plain text"), 10000);
  if (!(await text("#fview .fraw")).includes("plain text")) throw new Error("the file did not reopen");
});
await check("a box that is not running says why its files cannot be read, in the server's words", async () => {
  // The whole box is read inside its namespace, so a stopped box has no tree to show; the pane
  // says so rather than drawing an empty list. Fails if `showFiles` draws nothing on a refusal, or
  // its own sentence in place of the server's.
  await page.evaluate(n => openBox(n), STOPPED);
  await openTab("files");
  await until(async () => (await text("#fnote")).length > 0, 8000);
  const note = await text("#fnote");
  if (!/^could not read the box's files: .*running/.test(note)) throw new Error(`the pane says "${note}"`);
  await page.click(`#tabs .tab[data-tab="${STOPPED}"] [data-close]`);
  await page.click(`#tabs .tab[data-tab="${BOX}"]`);
  await settle();
});
await check("the collision radar is gone, not merely hidden", async () => {
  const r = await page.evaluate(() => fetch("/api/collisions").then(r => r.status));
  if (r !== 404) throw new Error(`/api/collisions still answers ${r}`);
});
await check("the GitHub identities page says nothing about an SSH key", async () => {
  // skein speaks only HTTPS to git hosts and nothing in the fleet reads an SSH key or the host's
  // agent (SKEIN-947, SKEIN-1671). Fails if either comes back onto the page that holds the
  // credentials.
  await page.click("#nav-settings");
  await page.click('.setnav [data-setting="identities"]');
  await mustSee("#identities", "the identities page");
  await settle();
  const said = await page.locator("#identities").innerText();
  if (/\bssh\b/i.test(said)) throw new Error(`the identities page mentions SSH: ${said.match(/.{0,60}ssh.{0,60}/i)[0]}`);
});

console.log("\nsettings");
await check("a per-box ceiling is settable, and says what happens without one", async () => {
  // The fleet fields configure a POOL; these two configure what one box may take out of it. Without
  // a cap a runaway build kills other boxes' agents — so Settings → Fleet has to make the per-box
  // cap findable, say what it protects, and show what blank derives to rather than "unlimited".
  await page.click('.setnav [data-setting="fleet"]');
  const cap = await mustSee('#fleetset input[data-fs="box_memory_max"]', "the per-box memory cap");
  await mustSee('#fleetset input[data-fs="box_memory_high"]', "the per-box throttle");
  const hint = await page.locator('#fleetset .bsrow[data-row="box_memory_max"] .bshint').innerText();
  if (!/not another box's/.test(hint)) throw new Error(`the cap should say whose process is killed: ${hint}`);
  const blank = await cap.getAttribute("placeholder");
  if (!/%/.test(blank || "")) throw new Error(`blank should show what it derives to, got "${blank}"`);
});
await check("a held note is drawn beside the plugin switch only while a SKEIN_* variable holds it", async () => {
  // The note used to say "$SKEIN_AI overrides this" whether or not it was set (the owner's rule of
  // 2026-09-27). Fails if the note is drawn while nothing holds the field, or not drawn while
  // something does.
  const held = await page.evaluate(() => fetch("/api/settings").then(r => r.json()).then(s => s.held));
  if (!held || typeof held !== "object") throw new Error(`/api/settings says nothing about what is held: ${JSON.stringify(held)}`);
  await mustSee('#fleetset .bsrow[data-row="box_plugin"]', "the plugin switch's row");
  const note = page.locator('#fleetset [data-held="box_plugin"]');
  const shown = (await note.count()) === 1 && (await note.isVisible());
  if (shown !== !!held.box_plugin) throw new Error(`the note is ${shown ? "shown" : "absent"} but the server says held=${JSON.stringify(held.box_plugin ?? null)}`);
  if (shown && !(await note.innerText()).includes("$" + held.box_plugin)) throw new Error(`the note does not name $${held.box_plugin}`);
});

console.log("\ntranscript");
await check("the conversation renders from the box's own record, not the screen", async () => {
  await page.click(`#tabs .tab[data-tab="${BOX}"]`);
  await settle();
  await openTab("transcript");
  await mustSee("#bp-transcript .txconv", "the transcript pane");
  await until(async () => /box rebooted/.test(await text("#bp-transcript")), 8000);
  const body = await text("#bp-transcript");
  if (!/why did the board go blank/.test(body)) throw new Error("the human's message is missing");
  if (!/box rebooted/.test(body)) throw new Error("the agent's reply is missing");
  await mustSee("#bp-transcript .txmsg.assistant .txtext strong", "markdown rendered in the reply");
});
await check("tool calls are summarised and their payloads left out", async () => {
  const body = await text("#bp-transcript");
  await mustSee("#bp-transcript .txtool", "the tool call's line");
  if (!/Bash\(uptime -s\)/.test(await text("#bp-transcript .txtool"))) throw new Error("the tool call should be named with what it ran");
  if (/XXXXXXXXXX/.test(body)) throw new Error("a tool_result payload leaked into the view");
  if (/private reasoning/.test(body)) throw new Error("thinking is not the conversation and must not render");
});
await check("a record bigger than the window offers to page backwards", async () => {
  if (!/on disk/.test(await text("#txmeta"))) throw new Error("no size/what-was-read line");
  await mustSee("#txolder", "the load-older button");
  if (/the oldest message in the record/.test(await text("#bp-transcript")))
    throw new Error("the first window should not reach the oldest message");
});
await check("loading older reaches the beginning and says so", async () => {
  await page.click("#txolder");
  await until(async () => /the oldest message in the record/.test(await text("#bp-transcript")), 8000);
  const body = await text("#bp-transcript");
  if (!/the oldest message in the record/.test(body)) throw new Error("paging back did not reach the oldest message");
  if (!/why did the board go blank/.test(body)) throw new Error("paging back lost the newest messages");
  if (!/the beginning of this record/.test(await text("#bp-transcript .txend")))
    throw new Error("a fully-read record must say so rather than keep offering more");
});

// ---------- the gate ----------
//
// A box on this fleet reached `host.docker.internal:7878` and got a 200, which made every route
// below an unauthenticated way to undo gitgate — file a write request, approve it, receive a token.
// So the thing worth testing is not that the cockpit still works (everything above covers that) but
// that an unauthenticated caller is *refused*, and that the refusal is total rather than per-route.
console.log("\nthe API gate");
const bare = p => fetch(`http://127.0.0.1:${port}${p}`);
await check("an unauthenticated read is refused", async () => {
  const r = await bare("/api/boxes");
  if (r.status !== 401) throw new Error(`expected 401, got ${r.status}`);
});
await check("and so is an unauthenticated write", async () => {
  // The exact call in the escalation: approve a write request nobody's owner approved, now sent
  // by a ref to the one reply path (SKEIN-1563).
  const r = await fetch(`http://127.0.0.1:${port}/api/queue/a7k3m`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ approve: true, hours: 0 }),
  });
  if (r.status !== 401) throw new Error(`expected 401, got ${r.status}`);
});
await check("making a box skein's developer box needs the token too", async () => {
  const r = await fetch(`http://127.0.0.1:${port}/api/boxes/${BOX}/privileged`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ on: true }),
  });
  if (r.status !== 401) throw new Error(`expected 401, got ${r.status}`);
});
await check("a wrong token is no better than none", async () => {
  const r = await fetch(`http://127.0.0.1:${port}/api/boxes`, { headers: { Authorization: `Bearer ${"x".repeat(64)}` } });
  if (r.status !== 401) throw new Error(`expected 401, got ${r.status}`);
});
// Every new route is guarded by default — the layer covers the router, so the only way to be open
// is to be named in `open_to_all`. This asserts that list is what it says it is.
await check("the page and its vendored assets stay open, so a visitor sees something", async () => {
  for (const p of ["/", "/vendor/xterm.js", "/vendor/marked.js", "/vendor/cockpit.js"]) {
    const r = await bare(p);
    if (!r.ok) throw new Error(`${p} should be served without a token, got ${r.status}`);
  }
});
await check("the token in a URL is exchanged for a cookie and then dropped from it", async () => {
  const r = await fetch(`http://127.0.0.1:${port}/?t=${apiToken()}`, { redirect: "manual" });
  if (r.status !== 303) throw new Error(`expected a redirect, got ${r.status}`);
  if (r.headers.get("location") !== "/") throw new Error(`the token must not survive in the URL: ${r.headers.get("location")}`);
  const cookie = r.headers.get("set-cookie") || "";
  if (!cookie.includes("HttpOnly")) throw new Error("page script must not be able to read it back");
  if (!cookie.includes("SameSite=Strict")) throw new Error("SameSite=Strict is what closes cross-site POSTs");
});
await check("a wrong token in the URL sets no cookie", async () => {
  const r = await fetch(`http://127.0.0.1:${port}/?t=${"z".repeat(64)}`, { redirect: "manual" });
  if (r.headers.get("set-cookie")) throw new Error("a guess must not be handed a session");
});

console.log("\nfleet gauges");
// SKEIN-577. The rail's gauges are the thing a person looks at to decide whether to raise a
// ceiling. Driven through the REAL path: the real `skein-server` serving the real page bytes, the
// page's own `loadMachine` and `gaugeLine`, the real stylesheet. Exactly one thing is fixtured — the
// answer to `/api/fleet/resources`. It has to be: with no fleet sandbox named `fleet_resources`
// returns `None`, and with one it execs a script inside it, so an assertion against whatever this
// machine is running is either environment-dependent or unfailable. Faked in the BROWSER rather than
// in the server: what is under test is what the PAGE does with an answer. The CPU gauge is
// `next-fleet.mjs`'s.
//
// **The figures are asserted, never a sentinel.** A check that only counted `.gauge` rows stays
// green while every bar draws an empty label — the failure this file exists to refuse.
{
  // MiB throughout, which is what `FleetResources` carries.
  const FULL = {
    mem_total: 32768, mem_used: 20480, boxes: 12288, docker: 4096,
    disk_total: 20480, disk_used: 8192,
    images_total: 40960, images_used: 30720,
    cpus: 8, cpu_busy: 3.5, workload_max: 24576, stale: false,
  };
  let served = FULL;
  await page.route("**/api/fleet/resources", route => route.fulfill({
    status: 200, contentType: "application/json", body: JSON.stringify(served),
  }));
  // `loadMachine` awaits its fetches and draws before it returns, so the evaluate resolves on the
  // new render and there is nothing to wait out. It is what a page that fell behind the stream asks;
  // the stream's own `gauges` carries the same answer (`takeGauges`, tests/ui/stream.mjs).
  const draw = async r => { served = r; await page.evaluate(() => loadMachine()); };
  const strip = () => page.$$eval("#gauges .gauge", rows => rows.map(row => ({
    key: row.querySelector(".gk").textContent.trim(),
    figure: row.querySelector(".gv").textContent.trim(),
    hint: row.getAttribute("title") || "",
    heat: row.className.replace("gauge", "").trim(),
    width: row.querySelector(".gfill")?.style.width || "",
  })));

  await check("the gauges are on screen once the sandbox has answered", async () => {
    await draw(FULL);
    await mustSee("#gauges .gauge", "the rail's gauges");
  });
  await check("every gauge states its own figures, not just a bar", async () => {
    const got = Object.fromEntries((await strip()).map(g => [g.key, g]));
    const want = { Mem: ["20.0/32.0 GB", 62.5], Disk: ["8.0/20.0 GB", 40] };
    for (const [key, [figure, width]] of Object.entries(want)) {
      if (got[key]?.figure !== figure) throw new Error(`${key} reads ${JSON.stringify(got[key]?.figure)}, expected ${figure}`);
      // The browser writes the style back normalised ("40%" for "40.0%"), so it is read as a number.
      if (parseFloat(got[key]?.width) !== width) throw new Error(`${key}'s bar is ${JSON.stringify(got[key]?.width)} wide, expected ${width}%`);
    }
  });
  // `df` cannot always see the fleet root, and a gauge drawn at zero reads as an EMPTY disk to
  // anyone glancing at it, which is worse than saying there is no reading.
  await check("a gauge with no denominator says there is no reading, not zero", async () => {
    await draw({ ...FULL, disk_total: 0, disk_used: 0 });
    const disk = (await strip()).find(g => g.key === "Disk");
    if (!disk || disk.figure !== "no reading" || disk.heat !== "none")
      throw new Error(`the disk gauge with no denominator reads ${JSON.stringify(disk)}`);
    const mem = (await strip()).find(g => g.key === "Mem");
    if (mem?.figure !== "20.0/32.0 GB") throw new Error(`the memory gauge lost its figure: ${JSON.stringify(mem)}`);
  });
  // The mark is the whole point of glancing at the rail, so it has to be earned rather than worn.
  // Asserted in both directions in one check, because a class that is always on proves nothing.
  await check("memory close to the ceiling is marked, and a comfortable fleet is not", async () => {
    await draw(FULL);
    const calm = (await strip()).find(g => g.key === "Mem");
    if (calm.heat) throw new Error(`a fleet at 62.5% is marked ${JSON.stringify(calm.heat)}`);
    await draw({ ...FULL, mem_used: 31000, boxes: 28000, docker: 2000 });
    const hot = (await strip()).find(g => g.key === "Mem");
    if (hot.heat !== "hot") throw new Error(`a fleet at 94.6% is marked ${JSON.stringify(hot.heat)}`);
    if (hot.figure !== "30.3/32.0 GB") throw new Error(`the hot gauge reads ${hot.figure}`);
    if (!(await page.locator("#gauges .gauge.hot").first().isVisible())) throw new Error("the hot gauge is not on screen");
  });

  // Left as this suite found it, so nothing after it inherits a rail full of invented figures.
  await page.unroute("**/api/fleet/resources");
  await page.evaluate(() => loadMachine());
}

console.log("\nquiet");
await check("no page errors and no 5xx along the way", () => {
  sayBlips();
  if (noise.length) throw new Error(noise.join(" | "));
});

// ---------- report ----------
const shot = path.join(fx.root, "failure.png");
if (results.some(([ok]) => !ok)) await page.screenshot({ path: shot, fullPage: false });
const failed = report({ log });
if (failed.length) console.log(`screenshot: ${shot}\nfixture kept for inspection: ${fx.root}`);
await browser.close();
// The fixture's tmux server outlives the process that started it, so it has to be killed by name —
// a stray `sleep 600` per run would otherwise pile up on a developer's machine.
spawnSync("tmux", ["-S", path.join(fx.root, "fleet", BOX, "session.sock"), "kill-server"], { stdio: "ignore" });
// The box-like namespace this suite's crossings entered. A `sleep` left behind under bwrap outlives
// the suite and is what a leak sweep finds.
fx.boxlike.kill("SIGKILL");
// SKEIN_KEEP=1 leaves the fixture behind so you can point a server at it and look at the thing
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
if (!failed.length && process.env.SKEIN_KEEP) console.log(`fixture kept (SKEIN_KEEP): ${fx.root}`);
process.exit(failed.length || leftRunning.length ? 1 : 0);

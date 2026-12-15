// Work tracking at /next (SKEIN-1723), in a real browser against a real `skein-server`: Settings →
// Work tracking's connections, a repo's tracker on its page, and Wire up in a box's settings.
//
// Real: the connections (`POST /api/sync/connections`, its token under the fixture's
// `tokens/<id>`, Forget and Remove, sent as the host since the page only shows them, SKEIN-1944)
// and a repo's settings (`repos.json`), each asserted against the
// server itself or the file it writes. Faked in the BROWSER: the box list the page draws (so the
// fixture's box reads as running), the box's settings answer (its `wired` is asked of a running
// box), its tracking write, `POST /api/boxes/<name>/sync` (it mints at a gateway) and
// `restart-agent` (it restarts an agent). The shapes faked are the routes' (`api_box_settings`,
// `api_sync_provision`'s `provisioned`, `api_restart_agent`). What is under test is what the PAGE
// asks, in what order, and what it shows.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - tracking.js's nav entry not made: "Settings lists Work tracking, and it says there are no
//   connections yet".
// - `trkSaveBody` leaving out a typed token: "a connection added with its token is saved by the
//   real route, and the token is not left on the page" (the server has no token).
// - tracking.js's save drawing the card from what was typed (the reset of each saved field
//   removed): "a token pasted into a saved card replaces the stored one, and is not left in its
//   field".
// - `trkSaveBody` sending a blank token: "the URL changed alone keeps the stored token".
// - repo.js's Work tracking change sending the whole record: "a repo's page chooses its
//   connection, saved alone, and says what its boxes would claim from".
// - repo.js not sending `plane_project`: "a Plane project that is not one is refused with the
//   server's reason, and one that is is saved".
// - `trkCard` letting Remove through while a repo chooses it: "Remove says which repo still
//   chooses it, and offers nothing to press".
// - tracking.js's Forget going straight to the route (no question): "Forget asks in its card
//   first, and the real route forgets the token".
// - box-settings.js's Wire up not drawn: "Wire up names the connection, and choosing a connection
//   mints nothing".
// - box-settings.js's tracking change also posting `/sync`: the same check.
// - box-settings.js not offering the restart its answer asks for: "Wire up mints through its own
//   route, says what it said, and offers the agent's restart".
// - the restart posting no runtime: "the agent's restart is asked of its own route, with its
//   runtime".
// - boot.js's `loadBoxes` not calling `boxWireOnBoard` (SKEIN-1827): "Wire up held back for a
//   stopped box is offered once the board reads it running, with no reopening".
//
// Not broken by hand: "with no repo choosing it, Remove asks and gives the request to send from the
// Mac, which removes it". The suite's first run found a real fault instead: one add made two
// connections, saved on Enter's keydown and again on the change Chrome fires for it ("a connection
// added …" failed on the count).
//
//   node tests/ui/next-tracking.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { asHost, startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "c".repeat(64);
const FLEET = "skein-next-tracking";
const BOX = "alpha-main";
// Only `skein-test-` values: no credential of anybody's.
const PLANE_TOKEN = "skein-test-plane-token";
const PROJECT = "https://plane.example.com/acme/projects/5b00388b-e528-4770-94f5-c0e9dccfcfb5/issues";

const root = freshFixture(fixtureRoot(), "skein-next-tracking-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "https://github.com/acme/alpha.git",
  work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
const reposFile = () => JSON.parse(fs.readFileSync(path.join(home, "repos.json"), "utf8")).find(r => r.id === "alpha");
const bin = path.join(root, "bin");
fs.mkdirSync(bin);
const sbx = path.join(bin, "sbx");
writeExecutable(sbx, "#!/bin/bash\ncase \"$1\" in\n  ls) echo '[]'; exit 0 ;;\nesac\nexit 0\n");
const listeners = [];
fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
fs.mkdirSync(path.join(fleet, BOX), { recursive: true });
{
  const srv = net.createServer(c => c.destroy());
  await new Promise(res => srv.listen(path.join(fleet, BOX, "session.sock"), res));
  listeners.push(srv);
}

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_LS_CMD: `${sbx} ls --json`,
    SKEIN_ATTACH_CMD: "exec cat",
    SKEIN_SHELL_CMD: "exec cat",
    PATH: `${bin}:${process.env.PATH}`,
    SKEIN_SELF: "",
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const json = (body, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });

// What the faked box list says the box is doing: "stale" is a stopped box to the page (groups.mjs).
let boxState = "working";
await page.route("**/api/boxes", async route => {
  if (route.request().method() !== "GET") return route.continue();
  const real = await (await route.fetch()).json();
  route.fulfill(json(real.map(b => (b.name === BOX ? { ...b, repo: "alpha", state: boxState, branch: "main" } : b))));
});
// Every request the page sent, by path, with its method and body.
const sent = [];
page.on("request", r => {
  const u = new URL(r.url());
  if (u.pathname.startsWith("/api/")) sent.push({ method: r.method(), path: u.pathname, body: r.postData() });
});
let boxCur = { connection: "", has_tracking_override: false, effective_connection: "", wired: false, agent: "claude", repo_connection: "" };
await page.route(`**/api/boxes/${BOX}/settings`, route => route.fulfill(json(boxCur)));
await page.route(`**/api/boxes/${BOX}/tracking`, route => route.fulfill({ status: 204, body: "" }));
await page.route(`**/api/boxes/${BOX}/sync`, route => {
  boxCur = { ...boxCur, wired: true };
  route.fulfill(json({ ok: true, note: `${BOX} is tracking work as skein-test-agent. Restart its agent to load the tracker's tools`, restart_agent: true }));
});
await page.route(`**/api/boxes/${BOX}/restart-agent`, route => route.fulfill(json({ ok: true })));
const dialogs = [];
page.on("dialog", d => { dialogs.push(`${d.type()}: ${d.message()}`); d.dismiss().catch(() => {}); });

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 6000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(80); }
  return !!(await f());
};
const text = sel => page.locator(sel).innerText();
const server = () => page.evaluate(async () => (await fetch("/api/sync")).json());
const card = id => `#tracking [data-conn="${id}"]`;
let CONN = "";

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#nav-settings").count()) > 0);

console.log("\nSettings → Work tracking");
await check("Settings lists Work tracking, and it says there are no connections yet", async () => {
  await page.locator("#nav-settings").click();
  await page.locator('.setnav [data-setting="tracking"]').click();
  if (!(await until(async () => (await page.locator("#trknote").count()) && (await text("#trknote")).startsWith("No connections yet")))) {
    throw new Error(`the page says ${JSON.stringify(await text("#tracking"))}`);
  }
  if (!(await page.locator("#identities").isHidden()) || !(await page.locator("#cost").isHidden())) throw new Error("another setting's page is still on screen");
});
await check("a connection added with its token is saved by the real route, and the token is not left on the page", async () => {
  await page.locator("#trkadd").click();
  const fresh = card("");
  await page.locator(`${fresh} [data-field="label"]`).fill("Plane");
  await page.locator(`${fresh} [data-field="token"]`).fill(PLANE_TOKEN);
  await page.locator(`${fresh} [data-field="gateway_url"]`).fill("https://plane.example.com");
  await page.locator(`${fresh} [data-field="gateway_url"]`).press("Enter");
  if (!(await until(async () => ((await server()).connections || []).length === 1))) throw new Error("the server has no connection");
  const s = await server();
  CONN = s.connections[0].id;
  if (!s.connections[0].token_set || s.connections[0].label !== "Plane") throw new Error(`the server has ${JSON.stringify(s.connections)}`);
  if (fs.readFileSync(path.join(home, "private", "tokens", CONN), "utf8").trim() !== PLANE_TOKEN) throw new Error("the token stored is not the one typed");
  if (!(await until(async () => (await page.locator(`${card(CONN)} [data-state]`).count()) && (await text(`${card(CONN)} [data-state]`)) === "ready"))) {
    throw new Error(`the card says ${JSON.stringify(await text("#tracking"))}`);
  }
  if (!(await text(`${card(CONN)} [data-said]`)).includes("Saved, with its token.")) throw new Error(`the card says ${await text(card(CONN))}`);
  const values = await page.locator('#tracking input[data-field="token"]').evaluateAll(is => is.map(i => i.value));
  if (values.some(Boolean) || (await page.content()).includes(PLANE_TOKEN)) throw new Error("the token is still on the page");
  if (!(await text("#trknote")).startsWith("Ready.")) throw new Error(`the note says ${await text("#trknote")}`);
});
await check("the URL changed alone keeps the stored token", async () => {
  const before = sent.length;
  await page.locator(`${card(CONN)} [data-field="gateway_url"]`).fill("https://plane.example.net");
  await page.locator(`${card(CONN)} [data-field="gateway_url"]`).blur();
  if (!(await until(async () => (await server()).connections[0].gateway_url === "https://plane.example.net"))) throw new Error("the URL was not saved");
  const post = sent.slice(before).find(r => r.path === "/api/sync/connections");
  if (!post || "token" in JSON.parse(post.body)) throw new Error(`sent ${post && post.body}`);
  if (!(await server()).connections[0].token_set) throw new Error("the token is gone");
});

await check("a token pasted into a saved card replaces the stored one, and is not left in its field", async () => {
  const stored = () => { try { return fs.readFileSync(path.join(home, "private", "tokens", CONN), "utf8").trim(); } catch { return ""; } };
  await page.locator(`${card(CONN)} [data-field="token"]`).fill(`${PLANE_TOKEN}-2`);
  await page.locator(`${card(CONN)} [data-field="token"]`).blur();
  if (!(await until(() => stored() === `${PLANE_TOKEN}-2`))) throw new Error("the new token was not stored");
  if (!(await until(async () => (await text(`${card(CONN)} [data-said]`)).includes("Saved, with its token.")))) throw new Error(`the card says ${await text(card(CONN))}`);
  if (await page.locator(`${card(CONN)} [data-field="token"]`).inputValue()) throw new Error("the token is still in its field");
  if ((await page.content()).includes(PLANE_TOKEN)) throw new Error("the token is on the page");
});

console.log("\na repo's tracker");
await check("a repo's page chooses its connection, saved alone, and says what its boxes would claim from", async () => {
  await page.evaluate(() => openRepo("alpha"));
  if (!(await until(async () => (await page.locator("#rpsync").count()) > 0))) throw new Error(`the page says ${await text("#repopage")}`);
  if (!(await text("#rpsyncsays")).includes("claim work from nowhere")) throw new Error(`it says ${await text("#rpsyncsays")}`);
  const before = sent.length;
  await page.locator("#rpsync").selectOption(CONN);
  if (!(await until(() => reposFile().sync_connection === CONN))) throw new Error(`repos.json has ${JSON.stringify(reposFile())}`);
  const post = sent.slice(before).filter(r => r.path === "/api/repos/alpha/settings");
  if (post.length !== 1 || post[0].body !== JSON.stringify({ sync_connection: CONN })) throw new Error(`sent ${JSON.stringify(post)}`);
  if (!(await until(async () => (await text("#rpsyncsays")).startsWith("Its boxes claim work from Plane.")))) throw new Error(`it says ${await text("#rpsyncsays")}`);
  if (!(await text('#repopage [data-row="sync_connection"]')).includes("From each box's next wiring.")) throw new Error("the row does not say when it applies");
});
await check("a Plane project that is not one is refused with the server's reason, and one that is is saved", async () => {
  await page.locator("#rpplane").fill("not a project");
  await page.locator("#rpplane").blur();
  if (!(await until(async () => (await text('#repopage [data-said="plane_project"]')).startsWith("Not saved: that isn't a Plane project")))) {
    throw new Error(`the row says ${await text('#repopage [data-row="plane_project"]')}`);
  }
  await page.locator("#rpplane").fill(PROJECT);
  await page.locator("#rpplane").blur();
  if (!(await until(() => reposFile().plane_project === PROJECT))) throw new Error(`repos.json has ${JSON.stringify(reposFile())}`);
  if (reposFile().sync_connection !== CONN) throw new Error("saving the project changed the connection");
});

console.log("\nForget and Remove");
await check("Remove says which repo still chooses it, and offers nothing to press", async () => {
  await page.evaluate(() => { NX.setting = "tracking"; go("settings"); });
  if (!(await until(async () => (await page.locator(`${card(CONN)} [data-used]`).count()) && (await text(`${card(CONN)} [data-used]`)) === "Used by alpha."))) {
    throw new Error(`the card says ${await text("#tracking")}`);
  }
  await page.locator(`${card(CONN)} [data-trk="remove"]`).click();
  if (!(await until(async () => (await page.locator(`${card(CONN)} [data-ask="remove"]`).count()) > 0))) throw new Error("nothing was asked");
  if (!(await text(`${card(CONN)} [data-ask="remove"]`)).startsWith("alpha uses it: choose another connection on that repo's page first")) throw new Error(await text(card(CONN)));
  if (await page.locator(`${card(CONN)} [data-trk="remove-go"]`).count()) throw new Error("Remove can be pressed while a repo chooses it");
  await page.locator(`${card(CONN)} [data-trk="cancel"]`).click();
});
// Forgetting the token and removing the connection are the host terminal's (SKEIN-1944): the card
// shows the request to send from the Mac, and the suite sends it as the host (`asHost`).
const hostLineIn = async (sel, says, line) => {
  if ((await text(`${sel} [data-hostfloor] .hfsays`)) !== says) throw new Error(`it says ${await text(sel)}`);
  if ((await text(`${sel} [data-hostfloor] .hfcmd .mono`)) !== line) throw new Error(`the line is ${await text(`${sel} [data-hostfloor] .hfcmd .mono`)}`);
  if (await page.locator(`${sel} button.danger`).count()) throw new Error("the page still offers to do it itself");
};
await check("Forget asks in its card first and gives the request to send from the Mac, which forgets the token", async () => {
  await page.locator(`${card(CONN)} [data-trk="forget"]`).click();
  if (!(await until(async () => (await page.locator(`${card(CONN)} [data-ask="forget"]`).count()) > 0))) throw new Error("nothing was asked");
  const path_ = `/api/sync/connections/${encodeURIComponent(CONN)}/token`;
  await hostLineIn(`${card(CONN)} [data-ask="forget"]`,
    "Forgetting a stored token is done from your Mac's terminal, not the cockpit. Run this there:",
    `curl -sS -X DELETE -H "Authorization: Bearer $(cat ~/.skein/private/host-token)" 'http://127.0.0.1:7878${path_}'`);
  await page.waitForTimeout(300);
  if (!(await server()).connections[0].token_set) throw new Error("the page forgot the token itself");
  const sentAsHost = await asHost(base, home, "DELETE", path_);
  if (sentAsHost.status !== 200) throw new Error(`the server answered the host ${sentAsHost.status} ${sentAsHost.text}`);
  await page.locator(`${card(CONN)} [data-trk="cancel"]`).click();
  await page.evaluate(() => showTracking());
  if (!(await until(async () => !(await server()).connections[0].token_set))) throw new Error("the server still has the token");
  if (fs.existsSync(path.join(home, "private", "tokens", CONN))) throw new Error("the token file is still there");
  if (!(await until(async () => (await text(`${card(CONN)} [data-state]`)) === "no token"))) throw new Error(`the card says ${await text(card(CONN))}`);
  if (!(await text("#trknote")).startsWith("Plane is not usable yet")) throw new Error(`the note says ${await text("#trknote")}`);
});

console.log("\nWire up");
await check("Wire up names the connection, and choosing a connection mints nothing", async () => {
  boxCur = { ...boxCur, effective_connection: "Plane", repo_connection: "Plane" };
  await page.evaluate(name => openBox(name), BOX);
  await page.locator("#boxsetbtn").click();
  if (!(await until(async () => (await page.locator("#bswirego").count()) > 0))) throw new Error(`the panel says ${await text("#boxset")}`);
  if ((await text("#bswirego")) !== "Wire up Plane" || await page.locator("#bswirego").isDisabled()) throw new Error(`the button says ${await text("#bswirego")}`);
  const before = sent.length;
  await page.locator('#boxset [data-set="tracking"]').selectOption("none");
  if (!(await until(() => sent.slice(before).some(r => r.path === `/api/boxes/${BOX}/tracking`)))) throw new Error("the choice was not saved");
  await page.waitForTimeout(300);
  if (sent.slice(before).some(r => r.path === `/api/boxes/${BOX}/sync`)) throw new Error("choosing a connection minted a token");
});
await check("Wire up mints through its own route, says what it said, and offers the agent's restart", async () => {
  const before = sent.length;
  await page.locator("#bswirego").click();
  if (!(await until(async () => (await text("#bswiresaid")).includes("is tracking work as skein-test-agent")))) throw new Error(`it says ${await text("#bswire")}`);
  const posts = sent.slice(before).filter(r => r.path === `/api/boxes/${BOX}/sync`);
  if (posts.length !== 1 || posts[0].method !== "POST") throw new Error(`sent ${JSON.stringify(posts)}`);
  if (!(await until(async () => (await page.locator("#bsrestartagent").count()) > 0))) throw new Error("no restart is offered");
  if ((await text("#bswirego")) !== "Mint a new token at Plane") throw new Error(`the button now says ${await text("#bswirego")}`);
});
await check("the agent's restart is asked of its own route, with its runtime", async () => {
  const before = sent.length;
  await page.locator("#bsrestartagent").click();
  if (!(await until(async () => (await text("#bswiresaid")).startsWith("Its agent restarted")))) throw new Error(`it says ${await text("#bswire")}`);
  const posts = sent.slice(before).filter(r => r.path === `/api/boxes/${BOX}/restart-agent`);
  if (posts.length !== 1 || posts[0].body !== JSON.stringify({ runtime: "claude" })) throw new Error(`sent ${JSON.stringify(posts)}`);
  if (await page.locator("#bsrestartagent").count()) throw new Error("the restart is still offered");
});
await check("Wire up held back for a stopped box is offered once the board reads it running, with no reopening", async () => {
  boxState = "stale";
  await page.evaluate(() => loadBoxes());
  if (!(await until(() => page.locator("#bswirego").isDisabled()))) throw new Error(`the button says ${await text("#bswirego")}`);
  boxState = "working";
  await page.evaluate(() => loadBoxes());
  if (!(await until(async () => !(await page.locator("#bswirego").isDisabled())))) throw new Error(`still held back: ${await text("#bswiresays")}`);
});

console.log("\nRemoving it");
await check("with no repo choosing it, Remove asks and gives the request to send from the Mac, which removes it", async () => {
  await page.evaluate(() => openRepo("alpha"));
  if (!(await until(async () => (await page.locator("#rpsync").count()) > 0))) throw new Error("the repo page did not open");
  await page.locator("#rpsync").selectOption("");
  if (!(await until(() => reposFile().sync_connection === ""))) throw new Error(`repos.json has ${JSON.stringify(reposFile())}`);
  await page.evaluate(() => { NX.setting = "tracking"; go("settings"); });
  if (!(await until(async () => (await page.locator(`${card(CONN)} [data-used]`).count()) && (await text(`${card(CONN)} [data-used]`)) === "No repo uses it yet."))) {
    throw new Error(`the card says ${await text("#tracking")}`);
  }
  await page.locator(`${card(CONN)} [data-trk="remove"]`).click();
  const path_ = `/api/sync/connections/${encodeURIComponent(CONN)}`;
  await hostLineIn(`${card(CONN)} [data-ask="remove"]`,
    "Removing a connection is done from your Mac's terminal, not the cockpit. Run this there:",
    `curl -sS -X DELETE -H "Authorization: Bearer $(cat ~/.skein/private/host-token)" 'http://127.0.0.1:7878${path_}'`);
  await page.waitForTimeout(300);
  if (!((await server()).connections || []).length) throw new Error("the page removed it itself");
  const sentAsHost = await asHost(base, home, "DELETE", path_);
  if (sentAsHost.status !== 200) throw new Error(`the server answered the host ${sentAsHost.status} ${sentAsHost.text}`);
  if (!(await until(async () => !((await server()).connections || []).length))) throw new Error("the server still has it");
  await page.evaluate(() => showTracking());
  if (!(await until(async () => (await text("#trknote")).startsWith("No connections yet")))) throw new Error(`the note says ${await text("#trknote")}`);
});

await check("the page raised no errors and no browser dialog", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
  if (dialogs.length) throw new Error(dialogs.join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-tracking-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
for (const srv of listeners) srv.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

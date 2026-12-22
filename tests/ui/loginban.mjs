// The login terminal (SKEIN-212, SKEIN-1725): the one-click repair of the fleet's login.
//
// The owner's ask, verbatim: "there should be a popup that this happened and ask me to login.
// There should be an easy way to do it. I just click something, a session opens I login there and
// then it closes and everything else starts working."
//
// The "popup" is an Inbox item, drawn from the queue's `login` row (`loginItems`,
// cockpit/src/login.mjs), and the "something" opens login.js's terminal. next-inbox.mjs holds the
// item and what the page says once a sign-in ends; these are the terminal's own contracts:
//   * a press opens a socket onto exactly GET /api/login/:runtime/terminal, and a second press while
//     one is open opens nothing;
//   * the server's text frames are its voice: written to the terminal, the coaching line never
//     reported as an outcome, and the last other sentence is;
//   * the socket CLOSING is the end of the flow: the surface goes, and whoever opened it is told
//     once, with what the server last said;
//   * Close ends it even when the socket never says it closed.
//
// Driven: the real page from a real server, the item pressed as a person presses it. The queue's
// row and health's `logins` are the test's, because nothing here can make a real login die, and the
// socket is Playwright's `routeWebSocket`, so the test is the server's end of it: what the login
// does in the sandbox is `login_session`'s, and what is under test is what the page does around it.
//
// # How each check is made to fail
//
// - `openLogin`'s `if (LG.open) return` dropped: "a second press while one is open opens nothing".
// - `encodeURIComponent(runtime)` dropped: "the runtime is encoded into the path".
// - `loginOutcome` taking the coaching line: "a login abandoned after the coaching reports no
//   outcome, not the instruction".
// - `onclose`'s `if (LG.open !== st) return` dropped: "the caller is told once".
// - `closeLogin` not calling `onclose` itself: "Close takes the terminal down without the socket's
//   word", and the check after it, which the terminal left up covers.
//
//   node tests/ui/loginban.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor, streamFromRoutes } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "l".repeat(64);
const root = freshFixture(fixtureRoot(), "skein-loginban-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(fleet, { recursive: true });
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({ door, token: API_TOKEN, env: { SKEIN_HOME: home, SKEIN_FLEET_ROOT: fleet } });

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });

// The queue's login row for `runtime`, and health saying whether that runtime is signed in.
const loginRow = runtime => ({ source: "login", need: "you", repo: "", name: runtime, headline: `The fleet's ${runtime} login expired.`,
  state: "expired", url: "/#health", fix: "skein login", asked: new Date(Date.now() - 30 * 60e3).toISOString() });
const held = { queue: [loginRow("claude")], live: false };
await page.route("**/api/queue", route => route.fulfill({ status: 200, contentType: "application/json",
  body: JSON.stringify(held.queue.length ? { standing: { standing: "needs-you", rows: held.queue.length }, waiting: held.queue } : { standing: { standing: "calm" }, waiting: [] }) }));
await page.route("**/api/health", async route => {
  const res = await route.fetch();
  const body = await res.json();
  route.fulfill({ response: res, json: { ...body, logins: held.live ? held.queue.map(r => r.name).concat("claude") : [], expired_logins: [] } });
});
await streamFromRoutes(page);

// The server's end of every login socket the page opens, in order. A `quiet` one never answers the
// page's close, as a socket that never opened may not.
const sockets = [];
const socket = { quiet: false };
await page.routeWebSocket(/\/api\/login\/[^/]+\/terminal/, ws => {
  if (socket.quiet) ws.onClose(() => {});
  sockets.push({ url: ws.url(), ws });
});

await page.goto(`http://127.0.0.1:${door.port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const detail = page.locator("#inboxdetail");
const loginOpen = () => page.locator("#loginterm").isVisible();
const said = () => detail.locator(".idsaid").innerText().catch(() => "");
const notices = () => page.locator("#notices .ntext").allInnerTexts();
const termText = () => page.evaluate(() => {
  const buf = LG.open && LG.open.term.buffer.active;   // login.js: the open terminal
  if (!buf) return "";
  const out = [];
  for (let i = 0; i < buf.length; i++) out.push(buf.getLine(i).translateToString(true));
  return out.join("\n");
});
// Press the item's "Log in to <runtime>", as a person does: the row, then its answer.
// A fresh home opens on Set up; the item is the Inbox's.
const press = async runtime => {
  await page.locator("#nav-inbox").click();
  const row = page.locator("#inboxlist .qrow", { hasText: `${runtime} login` });
  if (!(await until(async () => (await row.count()) === 1))) throw new Error(`no login item for ${runtime}: ${await page.locator("#inboxlist").innerText()}`);
  await row.click();
  const answer = detail.locator(".opt", { hasText: `Log in to ${runtime}` });
  if (!(await until(async () => (await answer.count()) === 1))) throw new Error(`the item offers no login: ${await detail.innerText()}`);
  await answer.click();
};
const opened = async n => {
  if (!(await until(async () => sockets.length === n && (await loginOpen())))) {
    throw new Error(`sockets: ${sockets.length}, want ${n}; the terminal is ${(await loginOpen()) ? "open" : "not open"}`);
  }
};
const shut = async () => { if (!(await until(async () => !(await loginOpen())))) throw new Error("the login terminal is still open"); };
const COACH = "skein: type /login once it starts, then /exit — `setup-token` returns a token\r\n";
const settle = () => page.waitForTimeout(1000);

console.log("\nthe press");
await check("the socket the press opens goes to the login route, and the terminal shows", async () => {
  await press("claude");
  await opened(1);
  const u = new URL(sockets[0].url);
  if (u.protocol !== "ws:" || u.host !== `127.0.0.1:${door.port}` || u.pathname !== "/api/login/claude/terminal") throw new Error(`it asked for ${sockets[0].url}`);
});
await check("a second press while one is open opens nothing", async () => {
  // The terminal covers the Inbox, so the answer is pressed where it is, under it.
  await detail.locator(".opt", { hasText: "Log in to claude" }).dispatchEvent("click");
  await settle();
  if (sockets.length !== 1) throw new Error(`${sockets.length} sockets`);
});

console.log("\nthe server's voice, and the close");
await check("every frame is written to the terminal, the server's voice included", async () => {
  const ws = sockets[0].ws;
  ws.send(COACH);
  ws.send(Buffer.from("hi from the sandbox\r\n"));
  ws.send("skein: login exited 1 — nothing changed\r\n");
  const want = ["type /login once it starts", "hi from the sandbox", "login exited 1 — nothing changed"];
  if (!(await until(async () => { const t = await termText(); return want.every(w => t.includes(w)); }))) throw new Error(`the terminal holds: ${await termText()}`);
});
await check("closing the socket closes the surface, and the item says the server's last sentence", async () => {
  sockets[0].ws.close();
  await shut();
  const want = /^Login exited 1 — nothing changed\. claude is still not signed in;/;
  if (!(await until(async () => want.test(await said())))) throw new Error(`the item says: ${JSON.stringify(await said())}`);
});
await check("a login abandoned after the coaching reports no outcome, not the instruction", async () => {
  await press("claude");
  await opened(2);
  sockets[1].ws.send(COACH);
  if (!(await until(async () => (await termText()).includes("type /login")))) throw new Error("the coaching never reached the terminal");
  await page.locator("#loginterm-close").click();
  await shut();
  const want = /^The sign-in closed and claude is still not signed in\./;
  if (!(await until(async () => want.test(await said())))) throw new Error(`the item says: ${JSON.stringify(await said())}`);
});
await check("the caller is told once, with the server's last sentence, when the person closes it", async () => {
  // A login that worked: health says so after, and the page says it in a notice — one per telling.
  await press("claude");
  await opened(3);
  sockets[2].ws.send("skein: every new box inherits this claude login, and 3 existing box(es) now hold it: a, b, c\r\n");
  if (!(await until(async () => (await termText()).includes("every new box inherits")))) throw new Error("the sentence never reached the terminal");
  held.live = true;
  held.queue = [];
  // Close says it ended, and then the socket's own close arrives too.
  await page.locator("#loginterm-close").click();
  await shut();
  const want = "Signed in to claude: every new box inherits this claude login, and 3 existing box(es) now hold it: a, b, c.";
  if (!(await until(async () => (await notices()).includes(want)))) throw new Error(`notices: ${JSON.stringify(await notices())}`);
  await settle();
  const told = (await notices()).filter(n => n === want).length;
  if (told !== 1) throw new Error(`told ${told} times`);
});

console.log("\na socket that never says it closed");
await check("Close takes the terminal down without the socket's word, and the next press opens again", async () => {
  held.live = false;
  held.queue = [loginRow("claude")];
  await page.evaluate(() => Promise.all([loadQueue(), loadInboxLists()]));   // inbox.js: read the queue now
  socket.quiet = true;
  await press("claude");
  await opened(4);
  await page.locator("#loginterm-close").click();
  await shut();
  socket.quiet = false;
  await press("claude");
  await opened(5);
  await page.locator("#loginterm-close").click();
  await shut();
});

console.log("\nthe runtime's name");
await check("the runtime is encoded into the path", async () => {
  held.queue = [loginRow("code x")];
  await page.evaluate(() => Promise.all([loadQueue(), loadInboxLists()]));
  await press("code x");
  await opened(6);
  const u = new URL(sockets[5].url);
  if (u.pathname !== "/api/login/code%20x/terminal") throw new Error(`it asked for ${sockets[5].url}`);
  await page.locator("#loginterm-close").click();
  await shut();
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "loginban-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await page.unrouteAll({ behavior: "ignoreErrors" });
await closeBrowser(browser);
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

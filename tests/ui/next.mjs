// The new cockpit at /next (SKEIN-1587), in a real browser against a real `skein-server`.
//
// The rail lists the fixture's boxes under their repos — quiet repos folded to one line, the
// stopped box in its own folded line — a click on a box opens it in a tab with a terminal that
// works both ways over the server's own terminal route, the tab keys and the palette reach it, and
// a reload keeps the tab and opens its repo.
//
// # The fixture
//
// Boxes exist because they are placed (`board::load_views` reads the placement records). A placed
// box is running when something listens on `<fleet>/<box>/session.sock` (`place::local_liveness`
// for an unstamped record), so the running ones get a plain unix listener there and the stopped one
// gets the directory and no socket. The terminal is `$SKEIN_ATTACH_CMD`, a real PTY on the server
// running `cat` behind a marker line: what is typed comes back through the PTY's own echo and
// through `cat`, so a line seen twice is a round trip through the real socket and the real PTY.
//
// # How each check was made to fail
//
// Each was broken, the page and server rebuilt, and the suite run. The first check named went red,
// and where later checks went red too it is because they start from what the first one does:
//
// - `openBox` not pushing the tab: "a click on a box opens it in a tab", and every tab check after.
// - the terminal's `onData` not sending: "what is typed reaches the box and its answer comes back"
//   alone.
// - `railTree` opening every repo with a running box: "every repo has its line, a quiet one folded
//   with its count" and "a repo with nothing open folds to one line", and the checks that click a
//   folded line.
// - the capture-phase tab key listener ignoring every key: "⌥1 from inside a terminal goes to the
//   first tab" alone.
// - `/next` taken out of `open_to_all`: "the token is exchanged and the visitor lands back on
//   /next", and everything after it, since the page never loads.
//
//   node tests/ui/next.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "n".repeat(64);
const FLEET = "skein-next-fleet";
const READY = "next-terminal-ready";
// Boxes are named `<repo>-<branch>`, which is how `repos::repo_for_box` finds their repo.
const RUNNING = ["alpha-main", "alpha-fix", "beta-docs"];
const STOPPED = ["beta-old"];

const root = freshFixture(fixtureRoot(), "skein-next-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.writeFileSync(path.join(home, "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
// `gamma` has no box at all, and still gets its line.
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify(["alpha", "beta", "gamma"].map(id => ({
  id, source: `/src/${id}`, work: path.join(root, "work", id), store: path.join(root, "store", id),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}))));
const bin = path.join(root, "bin");
fs.mkdirSync(bin);
const sbx = path.join(bin, "sbx");
writeExecutable(sbx, "#!/bin/bash\ncase \"$1\" in\n  ls) echo '[]'; exit 0 ;;\nesac\nexit 0\n");
// Unstamped records: `ensure_box_session` leaves such a box alone and the attach override runs.
const listeners = [];
for (const name of [...RUNNING, ...STOPPED]) {
  fs.writeFileSync(path.join(home, "places", `${name}.json`),
    JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  fs.mkdirSync(path.join(fleet, name), { recursive: true });
}
for (const name of RUNNING) {
  const srv = net.createServer(c => c.destroy());
  await new Promise(res => srv.listen(path.join(fleet, name, "session.sock"), res));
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
    SKEIN_REGISTRY: path.join(root, "sandboxes.json"),
    SKEIN_LS_CMD: `${sbx} ls --json`,
    SKEIN_ATTACH_CMD: `printf '${READY}\\r\\n'; exec cat`,
    PATH: `${bin}:${process.env.PATH}`,
    // Set and empty, so a server started inside a box does not add that box to the fixture's
    // fleet: `board::load_views` takes `$SANDBOX_VM_ID` as its own box unless this is set.
    SKEIN_SELF: "",
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const base = `http://127.0.0.1:${door.port}`;
const railText = () => page.locator("#railbody").innerText();
const visible = sel => page.locator(sel).first().isVisible();
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
// What the box's terminal shows, read off xterm's own buffer rather than its rendering.
const screen = name => page.evaluate(n => {
  const s = terms.get(n);
  if (!s) return "";
  const buf = s.term.buffer.active, out = [];
  for (let i = 0; i < buf.length; i++) out.push(buf.getLine(i)?.translateToString(true) ?? "");
  return out.join("\n");
}, name);

await page.goto(`${base}/next?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

console.log("\nthe rail");
await check("the token is exchanged and the visitor lands back on /next", async () => {
  if (new URL(page.url()).pathname !== "/next") throw new Error(`landed on ${page.url()}`);
  // The title carries the Inbox's count when something waits (SKEIN-1589).
  if (!/^(\(\d+\) )?skein$/.test(await page.title())) throw new Error(`the page is titled ${await page.title()}`);
});
await check("the rail shows Inbox, Fleet and Settings", async () => {
  for (const sel of ["#nav-inbox", "#nav-fleet", "#nav-settings", "#rfilter", "#gauges"]) {
    if (!(await visible(sel))) throw new Error(`${sel} is not on screen`);
  }
});
await check("every repo has its line, a quiet one folded with its count", async () => {
  if (!(await until(async () => (await railText()).includes("alpha")))) throw new Error(`the rail says: ${await railText()}`);
  for (const [repo, note] of [["alpha", "2 running"], ["beta", "1 running"], ["gamma", "none running"]]) {
    const line = page.locator(`#railbody .rrepo.folded[data-repo="${repo}"]`);
    if (!(await line.isVisible())) throw new Error(`${repo} is not a folded line: ${await railText()}`);
    const said = await line.innerText();
    if (!said.includes(note)) throw new Error(`${repo}'s line says ${JSON.stringify(said)}, want ${note}`);
  }
});
await check("a repo with nothing open folds to one line", async () => {
  const shown = await page.locator("#railbody .rbox").count();
  if (shown) throw new Error(`${shown} box rows are drawn before anything is open: ${await railText()}`);
});
await check("the stopped box sits in its own folded line", async () => {
  const line = page.locator("#railbody [data-stopped]");
  if (!(await line.isVisible())) throw new Error(`no stopped line: ${await railText()}`);
  if (!(await line.innerText()).includes("1")) throw new Error(`the stopped line says ${await line.innerText()}`);
  await line.click();
  if (!(await until(() => visible('#railbody .rbox[data-box="beta-old"]')))) throw new Error("unfolding it shows no box");
  await line.click();
});
// The count is what the Inbox lists, not every row of the queue: a working box is a row there too
// (SKEIN-1589). Fails on the rail counting `/api/queue`'s rows.
await check("the Inbox count is what the Inbox lists", async () => {
  await until(async () => (await page.locator("#inboxlist .qrow").count()) > 0);
  const want = await page.locator("#inboxlist .qrow").count();
  const shown = await page.locator("#inboxcount").isVisible() ? Number(await page.locator("#inboxcount").innerText()) : 0;
  if (shown !== want) throw new Error(`the rail says ${shown}, the Inbox lists ${want}`);
});
await check("the filter shows every match unfolded", async () => {
  await page.keyboard.press("/");
  await page.keyboard.type("fix");
  if (!(await until(() => visible('#railbody .rbox[data-box="alpha-fix"]')))) throw new Error(`no match drawn: ${await railText()}`);
  const others = await page.locator("#railbody .rbox").count();
  if (others !== 1) throw new Error(`${others} rows drawn for one match`);
  await page.keyboard.press("Escape");
});

console.log("\nopening a box");
await check("a click on a box opens it in a tab", async () => {
  await page.locator('#railbody .rrepo[data-repo="alpha"] .chev').click();
  await page.locator('#railbody .rbox[data-box="alpha-main"]').click();
  const tab = page.locator('#tabs .tab[data-tab="alpha-main"]');
  if (!(await until(() => tab.isVisible()))) throw new Error("no tab for alpha-main");
  if ((await tab.getAttribute("aria-selected")) !== "true") throw new Error("the new tab is not the selected one");
  if (!(await visible("#place-box .xterm"))) throw new Error("no terminal on screen");
});
await check("the box open in a tab is bold in the rail", async () => {
  const row = page.locator('#railbody .rbox.open[data-box="alpha-main"] .bn');
  if (!(await row.isVisible())) throw new Error("the rail does not mark it open");
  // Read again until the rail settles: it redraws on every board poll, and a style read from the
  // row it just replaced comes back as "" (CI run 48488666612: "drawn at weight ").
  let weight = "";
  await until(async () => {
    weight = await row.evaluate(el => el.isConnected ? getComputedStyle(el).fontWeight : "").catch(() => "");
    return Number(weight) >= 600;
  });
  if (!(Number(weight) >= 600)) throw new Error(`its name is drawn at weight ${weight}`);
});
await check("the terminal is the box's, over the server's terminal route", async () => {
  if (!(await until(async () => (await screen("alpha-main")).includes(READY)))) {
    throw new Error(`the terminal shows ${JSON.stringify(await screen("alpha-main"))}`);
  }
});
await check("what is typed reaches the box and its answer comes back", async () => {
  await page.locator("#place-box .thost.on .xterm").click();
  await page.keyboard.type("hello-next");
  await page.keyboard.press("Enter");
  // Once from the PTY's echo, once from `cat`.
  const twice = async () => ((await screen("alpha-main")).match(/hello-next/g) || []).length >= 2;
  if (!(await until(twice))) throw new Error(`the terminal shows ${JSON.stringify(await screen("alpha-main"))}`);
});

console.log("\ntabs, keys and the palette");
await check("the palette opens on ⌘K from inside the terminal and opens a second box", async () => {
  await page.locator("#place-box .thost.on .xterm").click();
  await page.keyboard.press("Control+k");
  if (!(await until(() => visible("#pal.open")))) throw new Error("the palette did not open");
  await page.keyboard.type("beta-docs");
  await page.keyboard.press("Enter");
  const tab = page.locator('#tabs .tab[data-tab="beta-docs"]');
  if (!(await until(async () => (await tab.getAttribute("aria-selected")) === "true"))) throw new Error("beta-docs is not the selected tab");
  if (await visible("#pal.open")) throw new Error("the palette stayed open");
});
await check("⌥1 from inside a terminal goes to the first tab", async () => {
  await page.locator("#place-box .thost.on .xterm").click();
  await page.keyboard.press("Alt+Digit1");
  const tab = page.locator('#tabs .tab[data-tab="alpha-main"]');
  if (!(await until(async () => (await tab.getAttribute("aria-selected")) === "true"))) throw new Error("alpha-main is not selected");
});
await check("⌥] steps to the next tab", async () => {
  await page.keyboard.press("Alt+BracketRight");
  const tab = page.locator('#tabs .tab[data-tab="beta-docs"]');
  if (!(await until(async () => (await tab.getAttribute("aria-selected")) === "true"))) throw new Error("beta-docs is not selected");
});
await check("a reload keeps the tabs, and a box open in one opens its repo", async () => {
  await page.reload({ waitUntil: "domcontentloaded" });
  const tabs = page.locator("#tabs .tab");
  if (!(await until(async () => (await tabs.count()) === 2))) throw new Error(`${await tabs.count()} tabs after the reload`);
  if (!(await until(() => visible('#railbody .rrepo:not(.folded)[data-repo="beta"]')))) throw new Error(`beta is folded: ${await railText()}`);
});
await check("closing a tab takes its box off the strip", async () => {
  await page.locator('#tabs .tab[data-tab="beta-docs"] .tx').click();
  if (!(await until(async () => (await page.locator('#tabs .tab[data-tab="beta-docs"]').count()) === 0))) throw new Error("the tab is still there");
});
await check("Inbox and Fleet list what the server sent", async () => {
  await page.locator("#nav-fleet").click();
  if (!(await until(async () => (await page.locator("#fleetlist .frow[data-row]").count()) === 4))) {
    throw new Error(`Fleet lists ${await page.locator("#fleetlist .frow[data-row]").count()} boxes, want 4`);
  }
  await page.locator("#nav-inbox").click();
  if (!(await visible("#place-inbox"))) throw new Error("the Inbox is not on screen");
});
if (process.env.SKEIN_NEXT_SHOT) {
  await page.locator('#railbody .rbox[data-box="alpha-main"]').click();
  await page.waitForTimeout(600);
  await page.screenshot({ path: process.env.SKEIN_NEXT_SHOT });
  console.log(`screenshot: ${process.env.SKEIN_NEXT_SHOT}`);
}
await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await browser.close();
for (const srv of listeners) srv.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

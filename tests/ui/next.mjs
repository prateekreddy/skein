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
// - palette.js's `newBoxRepos` call given no `here`: "⌘N from inside a box's terminal asks which
//   repo, the box's own first".
// - `palNewBoxIn` not calling `newBoxFromRepo`: "↵ asks for a box in that repo, from its page, ...".
// - `nextKeySheet` given every action (`ACTIONS`) rather than `NX_KEY_ACTS`'s: "? lists the keys
//   /next acts on, and none it ignores".
// - box.js's terminal no longer handing ⌘N back: "⌘N from inside a box's terminal asks which repo,
//   the box's own first".
// - keys.js without its `loadView` wrap: "a reload comes back to the key list".
// - `goneTabs` reading an empty list as every box gone: "an empty fleet list closes no tab", and
//   the check after it, which starts from the tabs that one leaves (none).
// - loadBoxes not calling `goneTabs` at all: "a list that names boxes and leaves one out closes its
//   tab, moves off it and saves that" alone.
// - boot.js's dispatcher back on `shortcutFor` rather than `nextShortcutFor`: "n, with nothing
//   focused, asks which repo a new box is for" alone.
// - `nextShortcutFor` without its typing guard: "n typed into the filter is a letter of the
//   filter, and opens nothing", and the two key-list checks after it, under the palette that
//   n left open. "n typed into a box's terminal ..." stays green then: xterm
//   stops the keydown of a printable key itself, so the page's listener never sees it. That check
//   is about the terminal keeping the letter, which no change in keys.mjs can break.
// - `/` taken out of `open_to_all`: "the token is exchanged and the visitor lands back on /", and
//   everything after it, since the page never loads.
// - noauth.js's `fetch` wrapper not calling `wallUnauthorised`: "a visitor with no token is told
//   how to open the cockpit, not shown an empty fleet", and the check after it.
// - `askAgain` not reloading on an answer that is not a 401: "the wall notices the token arrive
//   and opens the cockpit by itself" alone.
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
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
// `gamma` has no box at all, and still gets its line.
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify(["alpha", "beta", "gamma"].map(id => ({
  id, source: `/src/${id}`, work: path.join(root, "work", id), store: path.join(root, "store", id),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}))));
const bin = path.join(root, "bin");
fs.mkdirSync(bin);
// The box's terminal: what is typed comes back through the PTY's echo and once more from the
// loop, and the line `tty-size` is answered with the PTY's own size, as `stty` reads it.
const attach = path.join(bin, "attach");
writeExecutable(attach, `#!/bin/sh\nprintf '${READY}\\r\\n'\nwhile IFS= read -r l; do\n  case "$l" in\n    tty-size) echo "size $(stty size)" ;;\n    *) printf '%s\\n' "$l" ;;\n  esac\ndone\n`);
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
    SKEIN_ATTACH_CMD: `exec ${attach}`,
    PATH: `${bin}:${process.env.PATH}`,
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

// Every request the page makes, and what answered it, for the check at the end.
const asked = [];
page.on("request", r => asked.push({ url: r.url(), status: null, req: r }));
page.on("response", r => { const a = asked.find(x => x.req === r.request()); if (a) a.status = r.status(); });
page.on("websocket", ws => asked.push({ url: ws.url(), status: "ws" }));

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });

console.log("\nthe rail");
await check("the token is exchanged and the visitor lands back on /", async () => {
  if (new URL(page.url()).pathname !== "/") throw new Error(`landed on ${page.url()}`);
  // The title carries the Inbox's count when something waits (SKEIN-1589).
  if (!/^(\(\d+\) )?skein$/.test(await page.title())) throw new Error(`the page is titled ${await page.title()}`);
});
await check("the rail shows Inbox, Fleet and Settings", async () => {
  for (const sel of ["#nav-inbox", "#nav-fleet", "#nav-settings", "#rfilter", "#gauges"]) {
    if (!(await visible(sel))) throw new Error(`${sel} is not on screen`);
  }
});
await check("every repo has its line, a quiet one folded with its count", async () => {
  // The boxes and the repos are two reads, in either order: no count is said before the first, and
  // gamma, which has no box, has no line before the second.
  if (!(await until(async () => { const t = await railText(); return t.includes("gamma") && /\d running/.test(t); }))) throw new Error(`the rail says: ${await railText()}`);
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
// What would make this fail: the page sending its resize frame in any shape but the one the
// terminal route reads (`{ resize: { cols, rows } }`, box.js), or not sending one when the window
// changes; the PTY then keeps the size it was opened at.
await check("the box's terminal is the size the window gives it", async () => {
  const size = () => page.evaluate(n => { const t = terms.get(n).term; return `${t.rows} ${t.cols}`; }, "alpha-main");
  const before = await size();
  await page.setViewportSize({ width: 1100, height: 700 });
  if (!(await until(async () => (await size()) !== before))) throw new Error(`the terminal stayed ${before} in a smaller window`);
  await page.locator("#place-box .thost.on .xterm").click();
  let want = "";
  const answered = async () => {
    want = await size();
    const said = [...(await screen("alpha-main")).matchAll(/^size (\d+ \d+)$/gm)].map(m => m[1]);
    return said.at(-1) === want;
  };
  for (let i = 0; i < 3 && !(await answered()); i++) {
    await page.keyboard.type("tty-size");
    await page.keyboard.press("Enter");
    await until(answered, 2000);
  }
  if (!(await answered())) {
    const said = [...(await screen("alpha-main")).matchAll(/^size .*$/gm)].map(m => m[0]);
    throw new Error(`the terminal is ${want} on the page and the box's PTY says ${JSON.stringify(said)}`);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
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

console.log("\n⌘N and the key list (SKEIN-1727)");
// The box is not really made: the two routes are answered here, the second with a refusal, so the
// check reads what the page asked for and where it said the answer, with no ghost box left behind.
const creates = [];
await page.route("**/api/repos/*/box-name", r => r.fulfill({ status: 200, contentType: "application/json",
  body: JSON.stringify({ name: "quiet-lynx", box: `${new URL(r.request().url()).pathname.split("/")[3]}-quiet-lynx` }) }));
await page.route("**/api/boxes/*/create", r => {
  creates.push({ box: decodeURIComponent(new URL(r.request().url()).pathname.split("/")[3]), body: JSON.parse(r.request().postData() || "null") });
  r.fulfill({ status: 409, contentType: "application/json", body: JSON.stringify({ error: "refused by the test" }) });
});
const palLabels = () => page.locator("#pal-list .pal-item .lbl").allInnerTexts();
await check("⌘N from inside a box's terminal asks which repo, the box's own first", async () => {
  await page.keyboard.press("Control+k");
  await page.keyboard.type("beta-docs");
  await page.keyboard.press("Enter");
  await page.locator("#place-box .thost.on .xterm").click();
  await page.keyboard.press("Control+n");
  if (!(await until(() => visible("#pal.open")))) throw new Error("⌘N did not open the palette");
  const ask = await page.locator("#pal-input").getAttribute("placeholder");
  if (ask !== "New box in which repo…") throw new Error(`the palette asks ${JSON.stringify(ask)}`);
  const got = await palLabels();
  if (JSON.stringify(got) !== JSON.stringify(["beta", "alpha", "gamma", "Add a repo…"])) throw new Error(`it offers ${JSON.stringify(got)}`);
  if ((await page.locator("#pal-list .pal-item.on .lbl").innerText()) !== "beta") throw new Error("beta is not the one selected");
});
await check("↵ asks for a box in that repo, from its page, and a refusal is said there", async () => {
  await page.keyboard.press("Enter");
  if (!(await until(async () => creates.length === 1))) throw new Error("no box was asked for");
  if (creates[0].box !== "beta-quiet-lynx" || JSON.stringify(creates[0].body) !== JSON.stringify({ repo: "beta" })) {
    throw new Error(`asked for ${JSON.stringify(creates[0])}`);
  }
  if (!(await until(() => visible("#place-repo")))) throw new Error("the repo page is not on screen");
  if (!(await until(async () => (await page.locator("#rpnewsaid").count()) && (await page.locator("#rpnewsaid").innerText()).includes("refused by the test")))) {
    throw new Error("the refusal is not said on the repo page");
  }
});
await page.unroute("**/api/repos/*/box-name");
await page.unroute("**/api/boxes/*/create");
// SKEIN-1759: an ordinary Chrome or Firefox tab keeps ⌘N for a new window, and Playwright's key
// reaches the page over CDP past that, so the checks above cannot say whether ⌘N works for a
// person. `n` is the key that does, and it must stay the terminal's while a terminal has the focus.
await check("n, with nothing focused, asks which repo a new box is for", async () => {
  await page.evaluate(() => document.activeElement && document.activeElement.blur());
  await page.keyboard.press("n");
  if (!(await until(() => visible("#pal.open")))) throw new Error("n did not open the palette");
  const ask = await page.locator("#pal-input").getAttribute("placeholder");
  if (ask !== "New box in which repo…") throw new Error(`the palette asks ${JSON.stringify(ask)}`);
  await page.keyboard.press("Escape");
  if (!(await until(async () => !(await visible("#pal.open"))))) throw new Error("esc did not close the palette");
});
await check("n typed into a box's terminal reaches the box, and opens nothing", async () => {
  await page.locator('#tabs [data-tab="beta-docs"]').click();
  await page.locator("#place-box .thost.on .xterm").click();
  await page.keyboard.type("nnn-in-term");
  await page.keyboard.press("Enter");
  const twice = async () => ((await screen("beta-docs")).match(/nnn-in-term/g) || []).length >= 2;
  if (!(await until(twice))) throw new Error(`the terminal shows ${JSON.stringify(await screen("beta-docs"))}`);
  if (await visible("#pal.open")) throw new Error("n in the terminal opened the palette");
});
await check("n typed into the filter is a letter of the filter, and opens nothing", async () => {
  await page.locator("#rfilter").click();
  await page.keyboard.type("n");
  if (await visible("#pal.open")) throw new Error("n in the filter opened the palette");
  const typed = await page.locator("#rfilter").inputValue();
  await page.locator("#rfilter").fill("");
  await page.keyboard.press("Escape");
  if (typed !== "n") throw new Error(`the filter holds ${JSON.stringify(typed)}`);
});
await check("? lists the keys /next acts on, and none it ignores", async () => {
  await page.evaluate(() => document.activeElement && document.activeElement.blur());
  await page.keyboard.press("?");
  if (!(await until(() => visible("#keysheet")))) throw new Error("? did not open the key list");
  const said = await page.locator("#keysheet").innerText();
  for (const want of ["Ctrl+N", "Ctrl+K", "new box", "installed app or full screen", "Alt+1", "reply in your own words"]) {
    if (!said.includes(want)) throw new Error(`the list does not say ${JSON.stringify(want)}`);
  }
  // The current cockpit's board and review keys, which /next does not bind.
  for (const not of ["open its diff", "load by box", "move the current tab left"]) {
    if (said.includes(not)) throw new Error(`the list says ${JSON.stringify(not)}, which /next does not act on`);
  }
  // ⌘F is bound in keys.mjs for the current cockpit; listed here only once /next acts on it.
  const acts = await page.evaluate(() => Object.keys(NX_KEY_ACTS));
  if (!acts.includes("tx-search") && said.includes("search the transcript")) throw new Error("the list offers ⌘F, which /next does not act on");
  if ((await page.locator('.setnav [data-setting="keys"]').getAttribute("aria-current")) !== "page") throw new Error("its nav entry is not marked current");
});
await check("a reload comes back to the key list", async () => {
  await page.reload({ waitUntil: "domcontentloaded" });
  if (!(await until(() => visible("#keysheet")))) throw new Error("the key list is not on screen after the reload");
  if (await visible("#cost")) throw new Error("Cost is on screen too");
});
console.log("\na tab for a box the fleet no longer lists (SKEIN-1776)");
// The fleet's answer is rewritten here rather than a box destroyed: what is under test is the
// page's reading of the list, and the two answers it must tell apart are an empty list (a slow
// `sbx ls`, or the fleet not read yet) and a list that names boxes and leaves one out.
const tabNames = () => page.locator("#tabs [data-tab]").evaluateAll(els => els.map(e => e.dataset.tab));
const savedTabs = () => page.evaluate(() => JSON.parse(localStorage.getItem("skein.next.view") || "{}").tabs || []);
let answer = null;
await page.route("**/api/boxes", async r => {
  const real = await (await r.fetch()).json();
  r.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(answer(real)) });
});
await check("an empty fleet list closes no tab", async () => {
  await page.locator('#tabs [data-tab="beta-docs"]').click();
  const before = await tabNames();
  if (!before.includes("beta-docs")) throw new Error(`the tabs are ${JSON.stringify(before)}, want beta-docs among them`);
  answer = () => [];
  await page.evaluate(() => loadBoxes());
  const after = await tabNames();
  if (JSON.stringify(after) !== JSON.stringify(before)) throw new Error(`the tabs went from ${JSON.stringify(before)} to ${JSON.stringify(after)}`);
  if (!(await visible("#place-box"))) throw new Error("the box is no longer on screen");
});
await check("a list that names boxes and leaves one out closes its tab, moves off it and saves that", async () => {
  answer = real => real.filter(b => b.name !== "beta-docs");
  await page.evaluate(() => loadBoxes());
  if (!(await until(async () => !(await tabNames()).includes("beta-docs")))) throw new Error(`the tabs are still ${JSON.stringify(await tabNames())}`);
  if ((await page.evaluate(() => NX.box)) === "beta-docs" && (await page.evaluate(() => NX.place)) === "box") throw new Error("beta-docs is still on screen");
  const saved = await savedTabs();
  if (saved.includes("beta-docs") || !saved.length) throw new Error(`the saved tabs are ${JSON.stringify(saved)}`);
});
// `ignoreErrors`: the page polls the list on its own, so a poll can be inside the handler above,
// waiting on `r.fetch()`, when the route goes. Playwright then continues that request itself, and
// the handler's `fulfill` would throw "Route is already handled" into nothing that catches it.
await page.unroute("**/api/boxes", { behavior: "ignoreErrors" });
if (process.env.SKEIN_NEXT_SHOT) {
  await page.locator('#railbody .rbox[data-box="alpha-main"]').click();
  await page.waitForTimeout(600);
  await page.screenshot({ path: process.env.SKEIN_NEXT_SHOT });
  console.log(`screenshot: ${process.env.SKEIN_NEXT_SHOT}`);
}
console.log("\na visitor without the token");
// SKEIN-1762. A browser with no cookie gets a 401 from every /api route, and `readJson` turns each
// into a null, so before the wall this was an empty rail and an empty Inbox with nothing saying a
// token exists. Its own context, so it carries no cookie from the checks above.
const visitorCtx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
const visitor = await visitorCtx.newPage();
visitor.setDefaultTimeout(6000);
await check("a visitor with no token is told how to open the cockpit, not shown an empty fleet", async () => {
  await visitor.goto(`${base}/`, { waitUntil: "domcontentloaded" });
  await visitor.waitForSelector("#noauth", { state: "visible", timeout: 8000 });
  const said = await visitor.locator("#noauth").innerText();
  // `apiauth::OPEN_FROM_THE_HOST`, as the API's own refusal gives it.
  const line = 'open "http://127.0.0.1:7878/?t=$(cat ~/.skein/private/api-token)"';
  for (const want of ["token", line, "the install's last words"]) {
    if (!said.includes(want)) throw new Error(`the wall never says ${JSON.stringify(want)}: ${said}`);
  }
  // It covers the page: the empty rail behind it is not to be read as "no boxes".
  const top = await visitor.evaluate(() => document.elementFromPoint(innerWidth / 2, innerHeight / 2)?.closest("#noauth") != null);
  if (!top) throw new Error("the wall is not what is on top of the page");
});
// SKEIN-2084. What would make it fail: the command on one line that does not wrap, which made the
// card wider than a phone and cut every sentence at both sides.
await check("the wall fits a phone: every line of it is on the screen, and it scrolls from its first", async () => {
  try {
    for (const [width, height] of [[390, 844], [320, 568], [844, 390]]) {
      await visitor.setViewportSize({ width, height });
      const out = await visitor.evaluate(() => {
        const wall = document.getElementById("noauth"), bad = [];
        const lines = document.createTreeWalker(wall, NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        while (lines.nextNode()) {
          range.selectNodeContents(lines.currentNode);
          for (const r of range.getClientRects()) if (r.left < 0 || r.right > innerWidth) bad.push(`${lines.currentNode.textContent.slice(0, 40)} at ${Math.round(r.left)}–${Math.round(r.right)}`);
        }
        const inner = wall.querySelector(".noauth-c");
        wall.scrollTop = 0;
        const top = wall.querySelector(".noauth-t").getBoundingClientRect().top;
        wall.scrollTop = wall.scrollHeight;
        const bottom = wall.querySelector(".noauth-card").getBoundingClientRect().bottom;
        return { bad, wide: wall.scrollWidth - wall.clientWidth, cut: inner.scrollWidth - inner.clientWidth, top, bottom, tall: innerHeight };
      });
      if (out.bad.length || out.wide > 0 || out.cut > 0 || out.top < 0 || out.bottom > out.tall) throw new Error(`at ${width}x${height}: ${JSON.stringify(out)}`);
    }
  } finally { await visitor.setViewportSize({ width: 1280, height: 800 }); }
});
await check("the wall notices the token arrive and opens the cockpit by itself", async () => {
  // The way it arrives in life: the `?t=` link opened in another tab of the same browser, which
  // sets the cookie. The walled tab is not touched, and it must be walled to start with, or the
  // wall going away proves nothing.
  if (!(await visitor.locator("#noauth").isVisible())) throw new Error("there is no wall to lift");
  const other = await visitorCtx.newPage();
  await other.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await other.close();
  const gone = await until(async () => !(await visitor.locator("#noauth").count())
    && (await visitor.locator("#railbody").innerText().catch(() => "")).includes("alpha"), 10000);
  if (!gone) throw new Error(`the wall is still up: ${await visitor.locator("#noauth").innerText().catch(() => "(gone, but the rail is empty)")}`);
});
await visitorCtx.close();
// What would make this fail: the page loading a script, a style or a font from anywhere but its
// own server (it has to work with no network), or asking a route or an asset the server does not
// have — the server answers such a path 404, and the page reports it as its own generic failure.
await check("everything the page asks for is its own server's, and the server has it", () => {
  const own = new URL(base).host;
  const elsewhere = asked.filter(a => !/^(data|blob):/.test(a.url) && new URL(a.url).host !== own).map(a => a.url);
  if (elsewhere.length) throw new Error(`the page asked another host: ${elsewhere.slice(0, 5).join(", ")}`);
  const missing = asked.filter(a => a.status === 404).map(a => new URL(a.url).pathname);
  if (missing.length) throw new Error(`the server has no ${[...new Set(missing)].join(", ")}`);
  const routes = new Set(asked.map(a => new URL(a.url).pathname.replace(/^\/api\/boxes\/[^/]+\//, "/api/boxes/*/")));
  // The Inbox comes on the stream's `queue` event (SKEIN-1523), and `/api/queue` is asked only
  // after an answer or when the page fell behind, so it is not a route every page load asks.
  for (const want of ["/vendor/cockpit.js", "/api/boxes", "/api/events", "/api/boxes/*/terminal"]) {
    if (!routes.has(want)) throw new Error(`the page never asked ${want}, so this check saw too little: ${[...routes].join(" ")}`);
  }
});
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

// A box's view at /next (SKEIN-1593, and SKEIN-1629 for its header), in a real browser against a
// real `skein-server`.
//
// The box is real (placed, as in next.mjs) and so are both its terminals: the Agent is
// `$SKEIN_ATTACH_CMD` and the Shell `$SKEIN_SHELL_CMD`, each a real PTY on the server behind its
// own marker line, so a marker on screen is the route's `?agent=` or `?shell=1` answered by the
// command it names. Files, the transcript and the rules are faked in the BROWSER:
// what they read lives inside a box (its whole `/`, its private HOME), which this fixture has none
// of. The shapes faked are the ones the Rust tests pin (`files::tests::the_whole_box_is_listed_…`,
// `box_rules::tests::…`, `TranscriptView`). What is under test is what the
// PAGE asks and what it does with the answer. The header's states are the real `/api/boxes` row
// with its `state`, `failure` and `engine_seen` rewritten, as the engine would send them.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - the Shell socket sent `?agent=` like the Agent's: "the Shell is the box's shell, beside the
//   agent's session".
// - `showFiles` asking without `scope=box`: "Files opens the whole box at its checkout".
// - `boxHeadState` handing `failed` to `railDot`/`labelOf`: "a failed start says so, with its reason".
// - SKEIN-2059: `restartHolds` and the header reading one restart shared by every box, as box.js once
//   kept it: "two boxes restarting at once each keep their terminals closed, their own answer and
//   nobody else's".
// - SKEIN-2011, the page and the server rebuilt: box.js not drawing `#boxrestartwhy` ("a refused
//   restart says the server's reason, and a stopped box has nothing to restart", and the checks
//   after it, which inherit its stopped row); boot.js not calling `boxEndOnBoard` together with
//   `#bsendsaid` not falling back to `boxEndWait` ("a box that is not up says beside Restart and
//   beside Stop why …", whose Stop row kept the running box's words, and "Stop says it keeps the
//   checkout, says Delete waits while it runs, and stops", which said "").
// - box.js not drawing `step`/`todo` (the start-step lines): "a start says which step it is on" and
//   "a failed start says where it stopped and what to do".
// - SKEIN-1596, two at a time: the name input arming the delete on any text ("the delete is armed
//   only by the box's name typed"); `askAgentToPush` sending a "\r" after the request ("pushing
//   first types the request into the Agent and does not send it"); `deleteBox` sending `{}` (the
//   arming check again, and "a delete the server accepts"); the loss sentence drawn empty ("Delete
//   says what the box would lose before it asks for the name").
// - SKEIN-1651, each alone, the page and the server rebuilt: `deleteBox` back to `alert()` ("a
//   delete that left something to do says so in the page", at "drew no notice"); `notice()` given
//   the sentence without `destroyNotice`, so a clean delete says "but undefined" ("a delete the
//   server accepts closes the box"); `closeNotice` not removing (the first again, at "Close left
//   the notice"); the strip put inside `#place-box` (the same, at "inside the box's view").
// - box-transcript.js scrolling to the end after Load older, or offering it at the largest window:
//   "Load older keeps the message being read where it was, and says when nothing older is shown".
// - `listDir` drawing every answer as it comes: "the folder pressed last is the one shown, …".
// - SKEIN-1994, against next.css before the fix, the page and the server rebuilt: "a long list of
//   rules scrolls to its last rule…" (the list shrank to the pane and clipped its rows) and "a long
//   listing and a long file each scroll to their end" (the listing grew past the pane, unscrollable).
// - SKEIN-2084, against the page before it: "an ended terminal says how to open it again, and stays
//   ended until it is asked", at the line the ended terminal says.
//
//   node tests/ui/next-box.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { boxlikeNamespace, fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "b".repeat(64);
const FLEET = "skein-next-box";
const AGENT_READY = "next-box-agent-ready";
const SHELL_READY = "next-box-shell-ready";
const BOX = "alpha-main";

const root = freshFixture(fixtureRoot(), "skein-next-box-ui");
const home = path.join(root, "home");
const fleet = path.join(root, "fleet");
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify(["alpha"].map(id => ({
  id, source: `/src/${id}`, work: path.join(root, "work", id), store: path.join(root, "store", id),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}))));
// A box whose first start fails (SKEIN-2084). Its launch is a stand-in for `skein start`: it notes
// the branch it was handed, and fails with a reason where a start keeps one, until LATE_OK exists; it
// then places the box as BOX is placed.
const LATE = "alpha-late";
const LATE_LOG = path.join(root, "late-launches");
const LATE_OK = path.join(root, "late-may-start");
const LAUNCH_CMD = `echo {branch} >> '${LATE_LOG}'; `
  + `if [ -e '${LATE_OK}' ]; then sleep 1; rm -f '${home}'/starts/{name}.err; cat '${home}/places/${BOX}.json' > '${home}'/places/{name}.json; `
  + `else mkdir -p '${home}/starts'; echo 'the clone was refused' > '${home}'/starts/{name}.err; exit 1; fi`;
const listeners = [];
// Stamped, with a real namespace behind it, so the box is one skein can prove is its own (SKEIN-2006).
// Unstamped, every crossing the server makes into it on its own (the tool caches' prune, the probes)
// was refused at the crossing's guard as "placed before skein checked anchors", which is not what
// this suite is about, and its Agent tab was a box whose address cannot be proved.
const anchor = await boxlikeNamespace(root);
fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({
  sandbox: FLEET, ns_pid: anchor.ns_pid, home: "", tree: "",
  generation: anchor.generation, ns_start: anchor.ns_start,
}));
for (const name of [BOX, LATE]) {
  fs.mkdirSync(path.join(fleet, name), { recursive: true });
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
    SKEIN_LAUNCH_CMD: LAUNCH_CMD,
    SKEIN_ATTACH_CMD: `printf '${AGENT_READY}\\r\\n'; exec cat`,
    SKEIN_SHELL_CMD: `printf '${SHELL_READY}\\r\\n'; exec cat`,
  },
});

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
page.setDefaultTimeout(6000);
page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

// The header's state, as the engine would send it: the real row with these fields over it.
let rowOver = null;
await page.route("**/api/boxes", async route => {
  const real = await (await route.fetch()).json();
  route.fulfill(json(rowOver ? real.map(b => (b.name === BOX ? { ...b, ...rowOver } : b)) : real));
});
const sockets = [];
page.on("websocket", ws => sockets.push(new URL(ws.url()).search));

const asked = [];   // every box-view request, "<path>?<query>"
const seen = route => { const u = new URL(route.request().url()); asked.push(`${u.pathname}${u.search}`); return u; };
const LIST = {
  "": { path: "", entries: [{ name: "home", dir: true, size: 0 }, { name: "work", dir: true, size: 0 }, { name: "etc", dir: true, size: 0 }],
    places: { home: "home/agent", checkout: "work/alpha" }, reach: "enter", note: "" },
  "work/alpha": { path: "work/alpha", entries: [{ name: "docs", dir: true, size: 0 }, { name: "README.md", dir: false, size: 40 }],
    places: { home: "home/agent", checkout: "work/alpha" }, reach: "enter", note: "" },
  "home/agent": { path: "home/agent", entries: [{ name: ".bashrc", dir: false, size: 12 }],
    places: { home: "home/agent", checkout: "work/alpha" }, reach: "enter", note: "" },
  // A directory too long for the pane, holding a file too long for it (SKEIN-1994).
  "var/big": { path: "var/big", entries: Array.from({ length: 300 }, (_, i) => ({ name: `entry-${i + 1}.md`, dir: false, size: 900 })),
    places: { home: "home/agent", checkout: "work/alpha" }, reach: "enter", note: "" },
};
await page.route(`**/api/boxes/${BOX}/files?*`, route => {
  const u = seen(route);
  const at = u.searchParams.get("path") || "";
  if (LIST[at]) route.fulfill(json(LIST[at]));
  else route.fulfill({ ...json({ error: "not a directory" }), status: 404 });
});
await page.route(`**/api/boxes/${BOX}/file?*`, route => {
  const u = seen(route);
  const at = u.searchParams.get("path");
  const body = at === "work/alpha/README.md" ? "# Alpha\n\nSee [the docs](docs/guide.md)." : at === "home/agent/.bashrc" ? "export X=1\n"
    : at === "var/big/entry-300.md" ? Array.from({ length: 400 }, (_, i) => `paragraph ${i + 1} of a long file`).join("\n\n") : "";
  route.fulfill({ status: 200, contentType: "text/plain", body });
});
let txAsks = [];
await page.route(`**/api/boxes/${BOX}/transcript?*`, route => {
  const u = seen(route);
  txAsks.push(Number(u.searchParams.get("bytes")));
  route.fulfill(json({
    path: "/home/agent/.claude/projects/x/abc.jsonl", current: true, size: 4 * 1048576, scanned: 262144, from: 0,
    complete: false, latest: true,
    messages: [
      { role: "user", ts: "2026-12-10T10:00:00Z", text: "add the attestation tests", tools: [], sidechain: false, at: 1 },
      { role: "assistant", ts: "2026-12-10T10:01:00Z", text: "Added **14 cases**.", tools: ["Bash(cargo test)"], sidechain: false, at: 2 },
    ],
  }));
});
const ruleOf = (id, text, scope = "box", setBy = "box", state = "active") => ({ id, text, scope, setBy, setAt: "2026-12-01T10:00:00Z", state, history: [] });
let rules = {
  rules: ["never push to main", "run the gates before every push"],
  entries: [ruleOf("o-1", "never push to main", "box", "owner"), ruleOf("a-1", "run the gates before every push")],
  proposals: [], path: "/home/agent/.local/state/skein/rules.jsonl", boxRead: true, note: "",
};
// The owner's changes (`box_rules::Change`), each body as sent. The answer is the rules after it,
// made here by a small stand-in for `box_rules::plan` and `fold`, or `ruleRefuse` as a 409.
const ruleSent = [];
let ruleRefuse = "";
const ruleApply = c => {
  const e = rules.entries;
  const at = new Date().toISOString();
  const rule = (id, text, scope, setBy) => ({ id, text, scope, setBy, setAt: at, state: "active", history: [] });
  if (c.action === "add") e.push(rule(`o-n${e.length}`, c.text, c.scope, "owner"));
  if (c.action === "edit") Object.assign(e.find(r => r.id === c.id), { text: c.text, setBy: "owner" });
  if (c.action === "retract") Object.assign(e.find(r => r.id === c.id), { state: "retracted", history: [{ op: "retract", by: "owner", text: "", at }] });
  if (c.action === "merge") {
    const id = `o-m${e.length}`;
    for (const r of e) if (c.ids.includes(r.id)) Object.assign(r, { state: "replaced", replacedBy: id, history: [{ op: "merge", by: "owner", text: "", at }] });
    e.push(rule(id, c.text, "box", "owner"));
  }
  if (c.action === "accept" || c.action === "decline") rules.proposals.find(p => p.id === c.id).state = c.action === "accept" ? "accepted" : "declined";
  rules.rules = e.filter(r => r.state === "active").map(r => r.text);
};
await page.route(`**/api/boxes/${BOX}/rules`, route => {
  seen(route);
  if (route.request().method() !== "POST") { route.fulfill(json(rules)); return; }
  const c = route.request().postDataJSON();
  ruleSent.push(c);
  if (ruleRefuse) { route.fulfill({ ...json({ error: ruleRefuse }), status: 409 }); return; }
  ruleApply(c);
  route.fulfill(json(rules));
});
// The settings are the real server's, whose changes are checked on disk under this fixture's
// SKEIN_HOME. A check of a box that matches no repo has the server asked about ADRIFT in its place.
const ADRIFT = "adrift-box";
let settingsOf = BOX;
// One read, since turning a switch off removes its file, and may between a look and a read.
const flagOnDisk = (box, flag) => {
  try { return fs.readFileSync(path.join(home, "declared", box, flag), "utf8").trim() === "1"; }
  catch (e) { if (e.code === "ENOENT") return false; throw e; }
};
const allowedOnDisk = () => flagOnDisk(ADRIFT, "uncovered");
const brokerOnDisk = () => flagOnDisk(BOX, "gh-broker");
const posts = [];
await page.route(`**/api/boxes/${BOX}/settings`, route => {
  seen(route);
  if (route.request().method() === "POST") posts.push(route.request().postDataJSON());
  return route.continue({ url: route.request().url().replace(BOX, settingsOf) });
});

const base = `http://127.0.0.1:${door.port}`;
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
  return !!(await f());
};
const screenOf = (map, name) => page.evaluate(([m, n]) => {
  const s = (m === "shell" ? shells : terms).get(n);
  if (!s) return "";
  const buf = s.term.buffer.active, out = [];
  for (let i = 0; i < buf.length; i++) out.push(buf.getLine(i)?.translateToString(true) ?? "");
  return out.join("\n");
}, [map, name]);
const tab = key => page.locator(`#boxtabs .btab[data-pane="${key}"]`);
const text = sel => page.locator(sel).innerText();
// Scroll what is under the middle of `sel` with the wheel, as a person does, until it stops moving.
const wheelToEnd = async sel => {
  const box = await page.locator(sel).boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  for (let last = null, now = ""; now !== last;) {
    last = now;
    await page.mouse.wheel(0, 3000);
    await page.waitForTimeout(80);
    now = await page.evaluate(() => [...document.querySelectorAll("*")].map(e => e.scrollTop).join());
  }
};
// Whether the last of `item` is drawn whole inside each of `within`, and is what is under its middle.
const lastWhole = (item, within) => page.evaluate(([item, within]) => {
  const el = [...document.querySelectorAll(item)].at(-1);
  const r = el.getBoundingClientRect();
  const outside = within.filter(w => { const b = document.querySelector(w).getBoundingClientRect(); return r.top < b.top - 0.5 || r.bottom > b.bottom + 0.5; });
  const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
  return outside.length || !hit || !el.contains(hit) ? `cut by ${outside.join(", ") || "nothing"}, under it ${hit ? hit.id || hit.className : "nothing"}, at ${Math.round(r.top)}–${Math.round(r.bottom)}` : "";
}, [item, within]);

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await until(async () => (await page.locator("#railbody").innerText()).includes("alpha"));
await page.evaluate(n => openBox(n), BOX);

console.log("\nthe tabs");
await check("a box has Agent, Shell, Files, Transcript and Rules, and opens on the Agent", async () => {
  const labels = await page.locator("#boxtabs .btab").evaluateAll(els => els.map(e => e.firstChild.textContent));
  if (JSON.stringify(labels) !== JSON.stringify(["Agent", "Shell", "Files", "Transcript", "Rules"])) throw new Error(`the tabs are ${labels}`);
  if ((await tab("agent").getAttribute("aria-selected")) !== "true") throw new Error("the Agent is not the open tab");
  if (!(await until(async () => (await screenOf("agent", BOX)).includes(AGENT_READY)))) throw new Error(`the agent's terminal shows ${JSON.stringify(await screenOf("agent", BOX))}`);
});
await check("the Shell is the box's shell, beside the agent's session", async () => {
  await tab("shell").click();
  if (!(await until(async () => (await screenOf("shell", BOX)).includes(SHELL_READY)))) throw new Error(`the shell shows ${JSON.stringify(await screenOf("shell", BOX))}`);
  if (!sockets.some(s => new URLSearchParams(s).get("shell") === "1")) throw new Error(`the sockets opened were ${JSON.stringify(sockets)}`);
  await page.locator("#place-box .thost.on .xterm").click();
  await page.keyboard.type("in-the-shell");
  await page.keyboard.press("Enter");
  if (!(await until(async () => ((await screenOf("shell", BOX)).match(/in-the-shell/g) || []).length >= 2))) throw new Error("what is typed in the shell does not come back");
  if ((await screenOf("agent", BOX)).includes("in-the-shell")) throw new Error("the shell's typing reached the agent");
  await tab("agent").click();
  const agentSockets = sockets.filter(s => s.startsWith("?agent=")).length;
  if (agentSockets !== 1) throw new Error(`going back to the Agent opened ${agentSockets} agent sockets, want the one kept`);
});

console.log("\nFiles");
await check("Files opens the whole box at its checkout, with the root above it", async () => {
  await tab("files").click();
  if (!(await until(async () => (await page.locator("#fents").count()) && (await text("#fents")).includes("README.md")))) throw new Error(`the pane says ${await text("#bp-files")}`);
  const lists = asked.filter(a => a.startsWith(`/api/boxes/${BOX}/files`));
  if (!lists.every(a => a.includes("scope=box"))) throw new Error(`a listing was asked without scope=box: ${lists}`);
  if (!lists[0].endsWith("path=")) throw new Error(`the first listing is not the root's: ${lists[0]}`);
  const crumbs = await text("#fcrumbs");
  if (!/^\/\s*\/?\s*work\s*\/\s*alpha$/.test(crumbs.replace(/\n/g, " ").trim())) throw new Error(`the crumbs say ${JSON.stringify(crumbs)}`);
});
await check("a markdown file is drawn, and Home and the root are a click away", async () => {
  await page.locator('#fents [data-file="work/alpha/README.md"]').click();
  if (!(await until(async () => (await page.locator("#fview .fmd h1").count()) === 1))) throw new Error(`the view says ${await text("#fview")}`);
  if (!asked.some(a => a.includes("/file?scope=box&path=work%2Falpha%2FREADME.md"))) throw new Error(`the read was ${asked.filter(a => a.includes("/file?"))}`);
  await page.locator('#bp-files .fplace[data-dir="home/agent"]').click();
  if (!(await until(async () => (await text("#fents")).includes(".bashrc")))) throw new Error(`Home lists ${await text("#fents")}`);
  await page.locator('#fcrumbs .fcr[data-dir=""]').click();
  if (!(await until(async () => (await text("#fents")).includes("etc/")))) throw new Error(`the root lists ${await text("#fents")}`);
});
await check("a directory the box refuses says why, in the box's words", async () => {
  await page.evaluate(n => listDir(n, "nowhere"), BOX);
  if (!(await until(async () => (await page.locator("#fnote").count()) && (await text("#fnote")).includes("not a directory")))) throw new Error(`the pane says ${await text("#bp-files")}`);
});
await check("the folder pressed last is the one shown, when the one before it answers later", async () => {
  let answer = null;
  const slow = async route => {
    if (new URL(route.request().url()).searchParams.get("path") !== "work/alpha") { await route.fallback(); return; }
    await new Promise(r => { answer = r; });
    await route.fallback();
  };
  await page.route(`**/api/boxes/${BOX}/files?*`, slow);
  try {
    await page.evaluate(n => { window.__slow = listDir(n, "work/alpha"); }, BOX);
    if (!(await until(() => answer !== null))) throw new Error("the first folder was not asked for");
    await page.evaluate(n => listDir(n, "home/agent"), BOX);
    if (!(await text("#fents")).includes(".bashrc")) throw new Error(`Home lists ${await text("#fents")}`);
    answer();
    await page.evaluate(() => window.__slow);
    if (!(await text("#fents")).includes(".bashrc")) throw new Error(`the earlier folder's late answer took its place: ${await text("#fents")}`);
  } finally { if (answer) answer(); await page.unroute(`**/api/boxes/${BOX}/files?*`, slow); }
});
// SKEIN-1994: a long listing and a long file each scroll to their end, at desktop and laptop widths.
await check("a long listing and a long file each scroll to their end", async () => {
  try {
    for (const width of [1440, 800]) {
      await page.setViewportSize({ width, height: 900 });
      await page.evaluate(n => listDir(n, "var/big"), BOX);
      if (!(await until(async () => (await page.locator("#fents .fent").count()) === 300))) throw new Error(`at ${width}px the listing says ${await text("#fents")}`);
      await wheelToEnd("#fents");
      const listing = await lastWhole("#fents .fent", ["#fents", "#bp-files"]);
      if (listing) throw new Error(`at ${width}px the last entry is not shown whole: ${listing}`);
      await page.locator('#fents [data-file="var/big/entry-300.md"]').click();
      if (!(await until(async () => (await page.locator("#fview .fmd p").count()) === 400))) throw new Error(`at ${width}px the view says ${await text("#fview")}`);
      await wheelToEnd("#fview");
      const file = await lastWhole("#fview .fmd p", ["#fview", "#bp-files"]);
      if (file) throw new Error(`at ${width}px the file's last paragraph is not shown whole: ${file}`);
    }
  } finally {
    await page.setViewportSize({ width: 1440, height: 900 });
  }
});

console.log("\nTranscript and Rules");
await check("the Transcript is the record's tail, and Load older asks for more of it", async () => {
  await tab("transcript").click();
  if (!(await until(async () => (await page.locator("#bp-transcript .txmsg").count()) === 2))) throw new Error(`the pane says ${await text("#bp-transcript")}`);
  if ((await page.locator("#bp-transcript .txmsg.assistant strong").innerText()) !== "14 cases") throw new Error("the agent's markdown is not drawn");
  await page.locator("#txolder").click();
  if (!(await until(() => txAsks.length >= 2))) throw new Error("Load older asked nothing");
  if (!(txAsks.at(-1) > txAsks[0])) throw new Error(`asked ${txAsks}`);
});
await check("Load older keeps the message being read where it was, and says when nothing older is shown", async () => {
  // A record of 200 messages, read from its end: each window holds the messages it reaches back to,
  // and none of them its beginning.
  const all = Array.from({ length: 200 }, (_, i) => ({ role: i % 2 ? "assistant" : "user", ts: "2026-12-10T10:00:00Z",
    text: `message ${i} of a long conversation`, tools: [], sidechain: false, at: 1000 * (i + 1) }));
  const long = route => {
    const bytes = Number(new URL(route.request().url()).searchParams.get("bytes"));
    const n = bytes >= 4 * 1048576 ? 160 : bytes >= 1048576 ? 100 : 60;
    route.fulfill(json({ path: "/x/long.jsonl", current: true, size: 90 * 1048576, scanned: bytes, from: 1, complete: false, latest: true, messages: all.slice(-n) }));
  };
  await page.route(`**/api/boxes/${BOX}/transcript?*`, long);
  const msgs = () => page.locator("#txconv .txmsg").count();
  try {
    await page.evaluate(n => showTranscript(n, { bytes: 256 * 1024 }), BOX);
    if (!(await until(async () => (await msgs()) === 60))) throw new Error(`${await msgs()} messages`);
    const down = at => page.evaluate(a => {
      const conv = document.getElementById("txconv");
      return conv.querySelector(`.txmsg[data-at="${a}"]`).getBoundingClientRect().top - conv.getBoundingClientRect().top;
    }, at);
    const oldest = all.at(-60).at;
    await page.evaluate(() => { document.getElementById("txconv").scrollTop = 0; });
    const was = await down(oldest);
    await page.locator("#txolder").click();
    if (!(await until(async () => (await msgs()) === 100))) throw new Error(`${await msgs()} messages after Load older`);
    const now = await down(oldest);
    if (Math.abs(now - was) > 2) throw new Error(`the message at ${was}px down the pane is at ${now}px after Load older`);
    await page.locator("#txolder").click();
    if (!(await until(async () => (await msgs()) === 160))) throw new Error(`${await msgs()} messages after Load older again`);
    await page.locator("#txolder").click();
    if (!(await until(async () => !(await page.locator("#txolder").count())))) throw new Error("Load older is still offered where it shows nothing more");
    if (!(await text("#txconv .txolder")).startsWith("Nothing older is shown here.")) throw new Error(`it says ${await text("#txconv .txolder")}`);
  } finally {
    await page.unroute(`**/api/boxes/${BOX}/transcript?*`, long);
    await page.evaluate(n => showTranscript(n, { bytes: 256 * 1024 }), BOX);
  }
});
await check("Rules lists the box's standing rules, with their count on the tab", async () => {
  if (!(await until(async () => (await tab("rules").innerText()).replace(/\s/g, "") === "Rules2"))) throw new Error(`the tab says ${await tab("rules").innerText()}`);
  await tab("rules").click();
  if (!(await until(async () => (await page.locator("#ruleslist .rule").count()) === 2))) throw new Error(`the pane says ${await text("#bp-rules")}`);
  if (!(await text("#ruleslist")).includes("never push to main")) throw new Error(await text("#ruleslist"));
  if (!(await text("#bp-rules")).includes("rules.jsonl")) throw new Error("the pane does not say where the box keeps its rules");
  rules = { rules: [], entries: [], proposals: [], path: rules.path, boxRead: true, note: "No standing rules are recorded for this box." };
  await tab("agent").click();
  await tab("rules").click();
  if (!(await until(async () => (await page.locator("#rulesnote").count()) && (await text("#rulesnote")).includes("No standing rules")))) throw new Error(`the pane says ${await text("#bp-rules")}`);
});
// SKEIN-1994: a box with many rules is read by scrolling the pane with the wheel, as a person does,
// down to the last rule, which must be drawn whole inside the pane and inside its own list.
await check("a long list of rules scrolls to its last rule, at desktop and laptop widths", async () => {
  const many = Array.from({ length: 60 }, (_, i) =>
    `rule ${i + 1}: ${"before touching the shared build folder, read the brief and say what you will change; ".repeat(3)}`);
  rules = {
    rules: many, entries: many.map((t, i) => ruleOf(`a-${i + 1}`, t)),
    proposals: [], path: "/home/agent/.local/state/skein/rules.jsonl", boxRead: true, note: "",
  };
  try {
    for (const width of [1440, 800]) {
      await page.setViewportSize({ width, height: 900 });
      await tab("agent").click();
      await tab("rules").click();
      if (!(await until(async () => (await page.locator("#ruleslist .rule").count()) === 60))) throw new Error(`at ${width}px the pane says ${await text("#bp-rules")}`);
      await wheelToEnd("#bp-rules");
      const seen = await lastWhole("#ruleslist .rule", ["#ruleslist", "#bp-rules"]);
      if (seen) throw new Error(`at ${width}px the last rule is not shown whole: ${seen}`);
    }
  } finally {
    await page.setViewportSize({ width: 1440, height: 900 });
  }
});

// SKEIN-1995: the owner's hand on the rules. What would make each step fail: who set a rule not
// drawn; the history shown before it is asked for; an edit, retract, merge, add or answer sending
// another body than its own; a retract sent without its confirmation, or sent by Keep; a merge
// allowed of one rule or of two scopes; a refusal dropping what was typed; no filter on a long list;
// the add not starting at the box's repo, or offering every box, which the Memory page keeps (SKEIN-1525).
const ruleRows = () => page.locator("#ruleslist .rule").count();
const lastSent = () => JSON.stringify(ruleSent.at(-1));
await check("the owner edits, retracts, merges and adds rules, and answers the box's asks, from the Rules tab", async () => {
  const rule = ruleOf;
  rules = {
    entries: [rule("o-1", "never push to main", "box", "owner"), rule("a-2", "run the gates", "box", "box"),
      rule("o-3", "one PR per lane", "repo", "owner"), rule("a-4", "an old rule", "box", "box", "retracted")],
    proposals: [{ id: "p-1", change: "edit", ids: ["o-1"], text: "never push to main or release", scope: "box", reason: "releases too", at: "t", state: "waiting", before: ["never push to main"] }],
    path: "/home/agent/.local/state/skein/rules.jsonl", boxRead: true, note: "",
  };
  ruleApply({});
  await tab("agent").click();
  await tab("rules").click();
  if (!(await until(async () => (await ruleRows()) === 3))) throw new Error(`the pane says ${await text("#bp-rules")}`);
  const who = await page.locator("#ruleslist .rlwho").allInnerTexts();
  if (JSON.stringify(who) !== JSON.stringify(["you", "the box", "repo-wide"])) throw new Error(`who set them: ${JSON.stringify(who)}`);
  const ask = await text("#ruleasks");
  if (!ask.includes("never push to main or release") || !ask.includes("releases too")) throw new Error(`the ask reads ${ask}`);
  if (await page.locator("#rulespast").count()) throw new Error("the history is shown before it is asked for");
  await page.locator("#rulepast").click();
  if (!(await text("#rulespast")).includes("an old rule")) throw new Error(`the history says ${await text("#rulespast")}`);

  await page.locator('[data-edit="a-2"]').click();
  if ((await page.locator("#ruledraft").inputValue()) !== "run the gates") throw new Error("the edit does not start from the rule's text");
  await page.locator("#ruledraft").fill("run the gates  before a push");
  await page.locator("#rulego").click();
  if (!(await until(() => ruleSent.length === 1))) throw new Error("the edit sent nothing");
  if (lastSent() !== JSON.stringify({ action: "edit", id: "a-2", text: "run the gates before a push" })) throw new Error(`the edit sent ${lastSent()}`);
  if (!(await until(async () => (await text("#ruleslist")).includes("run the gates before a push")))) throw new Error(`the list says ${await text("#ruleslist")}`);
  if (!(await text("#rulessaid")).startsWith("Saved.")) throw new Error(`it says ${await text("#rulessaid")}`);

  await page.locator('[data-retract="o-1"]').click();
  const sure = await text('#ruleslist [role="alertdialog"]');
  if (!sure.includes("Retract “never push to main”?")) throw new Error(`the confirmation says ${sure}`);
  await page.locator("#rulekeep").click();
  if (ruleSent.length !== 1 || (await ruleRows()) !== 3) throw new Error("Keep it retracted the rule");
  await page.locator('[data-retract="o-1"]').click();
  await page.locator("#rulegone").click();
  if (!(await until(async () => (await ruleRows()) === 2))) throw new Error(`after the retract the list says ${await text("#ruleslist")}`);
  if (lastSent() !== JSON.stringify({ action: "retract", id: "o-1" })) throw new Error(`the retract sent ${lastSent()}`);

  await page.locator('[data-accept="p-1"]').click();
  if (!(await until(async () => !(await page.locator("#ruleasks").count())))) throw new Error("the accepted ask is still drawn");
  if (lastSent() !== JSON.stringify({ action: "accept", id: "p-1" })) throw new Error(`the answer sent ${lastSent()}`);

  await page.locator("#ruleadd").click();
  if (!(await page.locator("#rulego").isDisabled())) throw new Error("an empty rule can be added");
  // SKEIN-1525: a rule given to one box reaches its repo's other boxes unless the owner says not.
  const reach = await page.locator('#ruleform input[name="rulescope"]').evaluateAll(xs => xs.map(x => `${x.value}${x.checked ? "*" : ""}`));
  if (JSON.stringify(reach) !== JSON.stringify(["box", "repo*"])) throw new Error(`the add offers ${JSON.stringify(reach)}`);
  await page.locator('#ruleform input[name="rulescope"][value="box"]').check();
  await page.locator("#ruledraft").fill("ask before deleting a branch");
  await page.locator("#ruledraft").press("Control+Enter");
  if (!(await until(async () => (await ruleRows()) === 3))) throw new Error(`after the add the list says ${await text("#ruleslist")}`);
  if (lastSent() !== JSON.stringify({ action: "add", text: "ask before deleting a branch", scope: "box" })) throw new Error(`the add sent ${lastSent()}`);

  await page.locator("#rulemerge").click();
  await page.locator('[data-pick="a-2"]').check();
  if (!(await page.locator("#rulego").isDisabled())) throw new Error("one rule can be merged");
  if (!(await text("#ruleproblem")).includes("two rules or more")) throw new Error(`it says ${await text("#ruleproblem")}`);
  await page.locator('[data-pick="o-3"]').check();
  if (!(await page.locator("#rulego").isDisabled())) throw new Error("a repo-wide rule can be merged with a box's");
  await page.locator('[data-pick="o-3"]').uncheck();
  const added = rules.entries.find(r => r.text === "ask before deleting a branch").id;
  await page.locator(`[data-pick="${added}"]`).check();
  if ((await page.locator("#ruledraft").inputValue()) !== "run the gates before a push ask before deleting a branch") throw new Error(`the merge starts from ${await page.locator("#ruledraft").inputValue()}`);
  await page.locator("#ruledraft").fill("gates before a push, and ask before deleting a branch");
  await page.locator("#rulego").click();
  if (!(await until(async () => (await ruleRows()) === 2))) throw new Error(`after the merge the list says ${await text("#ruleslist")}`);
  if (lastSent() !== JSON.stringify({ action: "merge", ids: ["a-2", added], text: "gates before a push, and ask before deleting a branch" })) throw new Error(`the merge sent ${lastSent()}`);

  ruleRefuse = "no active rule o-3";
  await page.locator('[data-edit="o-3"]').click();
  await page.locator("#ruledraft").fill("one PR per lane, always");
  await page.locator("#rulego").click();
  if (!(await until(async () => (await text("#rulessaid")).includes("Not changed: no active rule o-3")))) throw new Error(`it says ${await text("#rulessaid")}`);
  if ((await page.locator("#ruledraft").inputValue()) !== "one PR per lane, always") throw new Error("the refusal dropped what was typed");
  ruleRefuse = "";
  await page.keyboard.press("Escape");
  if (await page.locator("#ruledraft").count()) throw new Error("Escape left the edit open");

  rules = { entries: Array.from({ length: 14 }, (_, i) => rule(`a-${i}`, `rule number ${i}`, "box", "box")), proposals: [], path: rules.path, boxRead: true, note: "" };
  ruleApply({});
  await tab("agent").click();
  await tab("rules").click();
  if (!(await until(async () => (await ruleRows()) === 14))) throw new Error(`the long list says ${await text("#bp-rules")}`);
  await page.locator("#rulefilter").fill("number 12");
  if (!(await until(async () => (await ruleRows()) === 1))) throw new Error(`the filter left ${await ruleRows()} rows`);
  if ((await page.locator("#ruleslist .rn").innerText()) !== "13") throw new Error("a filtered rule lost its number");
});
// SKEIN-2044. What would make them fail: `showRules` or `showTranscript` writing the failure over the
// whole pane, which takes the field being typed in.
const failOnce = async (url, shown, again) => {
  const refuse = route => route.fulfill({ ...json({ error: "the box is not answering" }), status: 502 });
  await page.route(url, refuse);
  try {
    await page.evaluate(again, BOX);
    if (!(await until(async () => (await page.locator(shown).count()) && (await page.locator(shown).isVisible())))) throw new Error(`the failure is not said: ${await text(".bpane.on")}`);
  } finally { await page.unroute(url, refuse); }
};
await check("a rule being written stays when the rules cannot be read again, which is said above it until they are", async () => {
  await page.locator("#rulefilter").fill("");
  await page.locator("#ruleadd").click();
  await page.keyboard.type("ask ");
  await failOnce(`**/api/boxes/${BOX}/rules`, "#rulesunread", n => showRules(n));
  await page.keyboard.type("first");
  const got = await page.locator("#ruledraft").inputValue();
  if (got !== "ask first") throw new Error(`the field reads ${JSON.stringify(got)}`);
  const said = await text("#rulesunread");
  if (said !== "This box's rules could not be read again: the box is not answering. Below they are as last read.") throw new Error(`it says ${JSON.stringify(said)}`);
  await page.evaluate(n => showRules(n), BOX);
  if (!(await until(async () => !(await page.locator("#rulesunread").count())))) throw new Error("it still says so once they are read");
  if ((await page.locator("#ruledraft").inputValue()) !== "ask first") throw new Error("reading them again dropped the rule");
  await page.keyboard.press("Escape");
});
await check("a search being typed stays when the record cannot be read again, which is said above it until it is", async () => {
  await tab("transcript").click();
  if (!(await until(async () => (await page.locator("#bp-transcript .txmsg").count()) > 0))) throw new Error(`the pane says ${await text("#bp-transcript")}`);
  await page.locator("#txq").click();
  await page.keyboard.type("gear");
  await failOnce(`**/api/boxes/${BOX}/transcript?*`, "#txnote", n => showTranscript(n));
  await page.keyboard.type("box");
  const got = await page.locator("#txq").inputValue();
  if (got !== "gearbox") throw new Error(`the field reads ${JSON.stringify(got)}`);
  const said = await text("#txnote");
  if (said !== "could not read the record: the box is not answering") throw new Error(`it says ${JSON.stringify(said)}`);
  await page.evaluate(n => showTranscript(n), BOX);
  if (!(await until(async () => !(await page.locator("#txnote").isVisible())))) throw new Error("it still says so once it is read");
  await page.keyboard.press("Escape");
});

console.log("\nRestart");
// The two restart routes are faked: a real one ends this fixture's session. What is under test is
// which one the page picks for a row, whether it asks first, and what it does with the terminals.
const restarts = [];
let restartAnswer = null;
const browserDialogs = [];
page.on("dialog", d => { browserDialogs.push(d.message()); d.dismiss().catch(() => {}); });
for (const what of ["restart", "restart-agent"]) {
  await page.route(`**/api/boxes/${BOX}/${what}`, async route => {
    // Which terminals were still open when the request went: a whole-box restart closes both first.
    const open = await page.evaluate(n => ({ agent: terms.has(n), shell: shells.has(n) }), BOX);
    restarts.push({ what, body: JSON.parse(route.request().postData() || "null"), open });
    route.fulfill(restartAnswer ? { ...json(restartAnswer), status: 409 } : { status: 204 });
  });
}
const rowIs = async over => {
  rowOver = { agent: "claude", cover: "", stale: [], ...over };
  await page.evaluate(() => loadBoxes());
  const want = !["stale", "unknown", "failed", "starting"].includes(over.state);
  if (!(await until(async () => (await page.locator("#boxrestartbtn").isEnabled()) === want))) throw new Error(`Restart is ${want ? "disabled" : "enabled"}: ${await text("#boxhead")}`);
};
const agentSockets = () => sockets.filter(q => q.startsWith("?agent=")).length;
await check("an idle box's Restart restarts its agent alone, at once, and opens a terminal onto the new session", async () => {
  await tab("agent").click();
  await rowIs({ state: "idle" });
  const before = agentSockets();
  await page.locator("#boxrestartbtn").click();
  if (await page.locator("#boxrestartask").count()) throw new Error("an idle box was asked about");
  if (!(await until(async () => (await page.locator("#boxrestartsaid").count()) && (await text("#boxrestartsaid")) === "Claude restarted in alpha-main."))) throw new Error(`the header says ${await text("#boxhead")}`);
  if (JSON.stringify(restarts.map(r => [r.what, r.body])) !== JSON.stringify([["restart-agent", { runtime: "claude" }]])) throw new Error(`sent ${JSON.stringify(restarts)}`);
  if (!(await until(() => agentSockets() === before + 1))) throw new Error(`the agent's terminal was not opened again (${agentSockets() - before} new sockets)`);
  if (!(await until(async () => (await screenOf("agent", BOX)).includes(AGENT_READY)))) throw new Error("the new agent terminal shows nothing");
});
await check("a working box asks in the page first, with Cancel focused, and Cancel and Escape send nothing", async () => {
  restarts.length = 0;
  await rowIs({ state: "working" });
  await page.locator("#boxrestartbtn").click();
  if (!(await until(async () => (await page.locator("#boxrestartask").count()) === 1))) throw new Error(`no question: ${await text("#boxhead")}`);
  const ask = await text("#boxrestartask");
  if (!ask.includes("Restart Claude in alpha-main?") || !ask.includes("cuts off what the agent is doing")) throw new Error(`it asks ${JSON.stringify(ask)}`);
  if ((await page.evaluate(() => document.activeElement?.id)) !== "boxrestartno") throw new Error("Cancel does not have the focus");
  if (!(await page.locator("#boxrestartbtn").isDisabled())) throw new Error("Restart can be pressed again while it is asking");
  await page.locator("#boxrestartno").click();
  if (!(await until(async () => (await page.locator("#boxrestartask").count()) === 0))) throw new Error("Cancel left the question");
  await page.locator("#boxrestartbtn").click();
  await until(async () => (await page.locator("#boxrestartask").count()) === 1);
  await page.keyboard.press("Escape");
  if (!(await until(async () => (await page.locator("#boxrestartask").count()) === 0))) throw new Error("Escape left the question");
  await page.waitForTimeout(300);
  if (restarts.length) throw new Error(`a cancelled restart sent ${JSON.stringify(restarts)}`);
  await page.locator("#boxrestartbtn").click();
  await until(async () => (await page.locator("#boxrestartyes").count()) === 1);
  if ((await text("#boxrestartyes")) !== "Restart") throw new Error(`the button says ${await text("#boxrestartyes")}`);
  await page.locator("#boxrestartyes").click();
  if (!(await until(() => restarts.length === 1))) throw new Error("the agreed restart sent nothing");
  if (restarts[0].what !== "restart-agent") throw new Error(`sent ${JSON.stringify(restarts)}`);
});
await check("a box under an older cover restarts whole, says why, and closes its terminals before it asks the server", async () => {
  restarts.length = 0;
  await tab("shell").click();
  await until(async () => (await screenOf("shell", BOX)).includes(SHELL_READY));
  await tab("agent").click();
  await rowIs({ state: "idle", cover: "older", stale: ["scope"] });
  if (!(await page.locator("#boxrestartbtn").getAttribute("title")).includes("its GitHub access was changed")) throw new Error(`its title is ${await page.locator("#boxrestartbtn").getAttribute("title")}`);
  // Under the word, not only in the button's title (SKEIN-752).
  if (!(await until(async () => (await page.locator("#boxdetail").count()) && (await text("#boxdetail")) === "It started before its GitHub access was changed, which only a restart of the whole box picks up: Restart does that."))) throw new Error(`the header says ${await text("#boxhead")}`);
  await page.locator("#boxrestartbtn").click();
  if (!(await until(async () => (await page.locator("#boxrestartask").count()) === 1))) throw new Error("a whole-box restart did not ask");
  const ask = await text("#boxrestartask");
  if (!ask.includes("Restart alpha-main?") || !ask.includes("started before its GitHub access was changed") || !ask.includes("stops everything running in it")) throw new Error(`it asks ${JSON.stringify(ask)}`);
  if ((await text("#boxrestartyes")) !== "Restart box") throw new Error(`the button says ${await text("#boxrestartyes")}`);
  const before = agentSockets();
  await page.locator("#boxrestartyes").click();
  if (!(await until(() => restarts.length === 1))) throw new Error("nothing was sent");
  if (JSON.stringify(restarts.map(r => [r.what, r.body, r.open])) !== JSON.stringify([["restart", null, { agent: false, shell: false }]])) throw new Error(`sent ${JSON.stringify(restarts)}`);
  if (!(await until(async () => (await page.locator("#boxrestartsaid").count()) && (await text("#boxrestartsaid")) === "alpha-main restarted."))) throw new Error(`the header says ${await text("#boxhead")}`);
  if (!(await until(() => agentSockets() === before + 1))) throw new Error("the agent's terminal did not come back");
});
// What would make this fail: box.js showing the refusal as words with nothing to press, or sending
// the whole-box restart without asking.
await check("a row that did not know the box is out of date: the server ends nothing, and the page asks about the whole box", async () => {
  restarts.length = 0;
  restartAnswer = { stale: ["launcher"], error: "alpha-main started before the last update" };
  await rowIs({ state: "idle" });
  await page.locator("#boxrestartbtn").click();
  if (!(await until(async () => (await page.locator("#boxrestartask").count()) === 1))) throw new Error(`no question: ${await text("#boxhead")}`);
  const ask = await text("#boxrestartask");
  if (!ask.includes("Restart alpha-main?") || !ask.includes("started before the last update") || !ask.includes("stops everything running in it")) throw new Error(`it asks ${JSON.stringify(ask)}`);
  if ((await page.evaluate(() => document.activeElement?.id)) !== "boxrestartno") throw new Error("Cancel does not have the focus");
  if (JSON.stringify(restarts.map(r => r.what)) !== JSON.stringify(["restart-agent"])) throw new Error(`sent ${JSON.stringify(restarts)}`);
  restartAnswer = null;
  await page.locator("#boxrestartyes").click();
  if (!(await until(async () => (await page.locator("#boxrestartsaid").count()) && (await text("#boxrestartsaid")) === "alpha-main restarted."))) throw new Error(`the header says ${await text("#boxhead")}`);
  if (JSON.stringify(restarts.map(r => r.what)) !== JSON.stringify(["restart-agent", "restart"])) throw new Error(`sent ${JSON.stringify(restarts)}`);
});
await check("a refused restart says the server's reason, and a stopped box has nothing to restart", async () => {
  restarts.length = 0;
  restartAnswer = { error: "the box would not stop" };
  await rowIs({ state: "idle" });
  await page.locator("#boxrestartbtn").click();
  if (!(await until(async () => (await page.locator("#boxrestartsaid.bad").count()) && (await text("#boxrestartsaid")) === "Claude not restarted in alpha-main: the box would not stop"))) throw new Error(`the header says ${await text("#boxhead")}`);
  restartAnswer = null;
  await rowIs({ state: "stale" });
  if (!(await until(async () => (await page.locator("#boxrestartwhy").count()) && (await text("#boxrestartwhy")) === "It is not running, so there is nothing to restart. Opening its Agent or Shell tab starts it again, as it was left."))) throw new Error(`a stopped box's header says ${await text("#boxhead")}`);
  if (await page.locator("#boxdetail").count()) throw new Error(`a stopped box's header says it twice: ${await text("#boxhead")}`);
  if (browserDialogs.length) throw new Error(`a browser dialog was used: ${JSON.stringify(browserDialogs)}`);
  rowOver = null;
  await page.evaluate(() => loadBoxes());
});
await check("two boxes restarting at once each keep their terminals closed, their own answer and nobody else's", async () => {
  const TWO = "alpha-two";
  fs.copyFileSync(path.join(home, "places", `${BOX}.json`), path.join(home, "places", `${TWO}.json`));
  fs.mkdirSync(path.join(fleet, TWO), { recursive: true });
  const srv = net.createServer(c => c.destroy());
  await new Promise(res => srv.listen(path.join(fleet, TWO, "session.sock"), res));
  listeners.push(srv);
  // Both on an older launcher, so each restart is of the whole box; each answered when let go.
  const row = (await page.evaluate(() => NX.boxes)).find(b => b.name === BOX);
  const list = route => route.fulfill(json([BOX, TWO].map(name => ({ ...row, name, state: "idle", agent: "claude", failure: "", cover: "older", stale: ["scope"] }))));
  await page.route("**/api/boxes", list);
  const going = new Map();
  const hold = route => going.set(new URL(route.request().url()).pathname.split("/")[3], route);
  for (const n of [BOX, TWO]) await page.route(`**/api/boxes/${n}/restart`, hold);
  const opened = [];
  const onSocket = ws => opened.push(new URL(ws.url()).pathname.split("/")[3]);
  page.on("websocket", onSocket);
  const said = async () => (await page.locator("#boxrestartsaid").count()) ? await text("#boxrestartsaid") : "";
  const show = async n => { await page.evaluate(b => openBox(b), n); await until(async () => (await page.evaluate(() => NX.box)) === n); };
  const says = async (n, want) => {
    await show(n);
    if (!(await until(async () => (await said()) === want))) throw new Error(`${n}'s header says ${JSON.stringify(await said())}, want ${JSON.stringify(want)}`);
    if (await page.locator("#boxrestartsaid.bad").count()) throw new Error(`${n}'s header says it failed`);
  };
  try {
    await page.evaluate(() => loadBoxes());
    for (const n of [BOX, TWO]) {
      await show(n);
      await tab("agent").click();
      if (!(await until(async () => page.locator("#boxrestartbtn").isEnabled()))) throw new Error(`${n} cannot be restarted: ${await text("#boxhead")}`);
      await page.locator("#boxrestartbtn").click();
      await page.locator("#boxrestartyes").click();
      if (!(await until(() => going.has(n)))) throw new Error(`${n}'s restart was not sent`);
    }
    opened.length = 0;
    const doing = n => `Restarting ${n}…`;
    await says(BOX, doing(BOX));
    await says(TWO, doing(TWO));
    await going.get(TWO).fulfill(json({}));
    await says(TWO, "alpha-two restarted.");
    await says(BOX, doing(BOX));
    await page.waitForTimeout(500);
    if (opened.includes(BOX)) throw new Error("a terminal was opened onto a box still restarting");
    if (!(await until(() => opened.includes(TWO)))) throw new Error("the restarted box's terminal did not come back");
    await going.get(BOX).fulfill(json({}));
    await says(BOX, "alpha-main restarted.");
    if (!(await until(() => opened.filter(n => n === BOX).length === 1))) throw new Error(`terminals opened: ${opened}`);
    await says(TWO, "alpha-two restarted.");
    const states = await page.evaluate(() => NX.boxes.map(b => `${b.name}:${b.state}`));
    if (JSON.stringify(states) !== JSON.stringify([`${BOX}:idle`, `${TWO}:idle`])) throw new Error(`the board says ${states}`);
  } finally {
    page.off("websocket", onSocket);
    // One left unanswered would hold its box's terminals closed for the rest of the suite.
    for (const route of going.values()) await route.fulfill(json({})).catch(() => {});
    for (const n of [BOX, TWO]) await page.unroute(`**/api/boxes/${n}/restart`, hold);
    await page.unroute("**/api/boxes", list);
    fs.rmSync(path.join(home, "places", `${TWO}.json`));
    await page.evaluate(n => { closeBox(n); }, TWO);
    await show(BOX);
    await page.evaluate(() => loadBoxes());
  }
});

console.log("\nAttach");
// The upload is faked, answering as `upload.rs` does; tests/ui/attach.mjs drives the real one into a
// real box. What is under test here is that each of the three ways in reaches the upload and the
// path reaches the agent's terminal.
const uploads = [];
await page.route(`**/api/boxes/${BOX}/upload`, route => {
  const h = route.request().headers();
  const name = decodeURIComponent(h["x-skein-name"] || "");
  uploads.push({ name, type: h["content-type"], size: (route.request().postDataBuffer() || Buffer.alloc(0)).length });
  route.fulfill(json({ path: `/tmp/skein-drop-${h["x-skein-drop"]}/${name}`, ms: { chose: 0, body: 1, verdict: 0, total: 1 } }));
});
const attachSays = async (pathEnd) => until(async () => {
  const el = page.locator("#boxattach");
  return (await el.count()) && (await el.innerText()).startsWith("attached → /tmp/skein-drop-") && (await el.innerText()).includes(pathEnd);
});
await check("Attach picks a file, uploads it, and types its in-box path into the Agent, even from another tab", async () => {
  await tab("files").click();
  const chooser = page.waitForEvent("filechooser");
  await page.locator("#boxattachbtn").click();
  await (await chooser).setFiles({ name: "shot.png", mimeType: "image/png", buffer: Buffer.alloc(64, 7) });
  if (!(await until(() => uploads.length === 1))) throw new Error("nothing was uploaded");
  if (JSON.stringify(uploads[0]) !== JSON.stringify({ name: "shot.png", type: "image/png", size: 64 })) throw new Error(`uploaded ${JSON.stringify(uploads)}`);
  if ((await tab("agent").getAttribute("aria-selected")) !== "true") throw new Error("the Agent tab was not opened for the handover");
  if (!(await until(async () => /\/tmp\/skein-drop-\S+\/shot\.png/.test((await screenOf("agent", BOX)).replace(/\n/g, ""))))) throw new Error(`the agent shows ${JSON.stringify(await screenOf("agent", BOX))}`);
  if (!(await attachSays("/shot.png"))) throw new Error(`the page says ${JSON.stringify(await page.locator("#boxattach").innerText().catch(() => ""))}`);
});
await check("a pasted file is attached, and pasted text still goes to the terminal as text", async () => {
  await page.evaluate(() => {
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array(8)], "pasted.png", { type: "image/png" }));
    document.querySelector("#place-box .thost.on textarea").dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
  });
  if (!(await until(() => uploads.length === 2))) throw new Error("the pasted file was not uploaded");
  if (uploads[1].name !== "pasted.png") throw new Error(`uploaded ${JSON.stringify(uploads)}`);
  if (!(await until(async () => /\/tmp\/skein-drop-\S+\/pasted\.png/.test((await screenOf("agent", BOX)).replace(/\n/g, ""))))) throw new Error("the pasted file's path did not reach the agent");
  await page.evaluate(() => {
    const dt = new DataTransfer();
    dt.setData("text/plain", "plain-words-pasted");
    document.querySelector("#place-box .thost.on textarea").dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
  });
  if (!(await until(async () => (await screenOf("agent", BOX)).replace(/\n/g, "").includes("plain-words-pasted")))) throw new Error("pasted text did not reach the terminal");
  if (uploads.length !== 2) throw new Error(`pasted text was uploaded: ${JSON.stringify(uploads)}`);
});
const dropOn = (sel, name) => page.evaluate(([sel, name]) => {
  const dt = new DataTransfer();
  dt.items.add(new File(["dropped"], name, { type: "text/plain" }));
  const el = document.querySelector(sel);
  // Whether the DROP's default was left to the browser: each of the three must be taken, and the
  // first two being taken says nothing of the third.
  let kept = true;
  for (const type of ["dragenter", "dragover", "drop"]) kept = el.dispatchEvent(new DragEvent(type, { dataTransfer: dt, bubbles: true, cancelable: true }));
  return kept;
}, [sel, name]);
await check("a file dropped on the box is attached, and the browser is never left to open it", async () => {
  const kept = await dropOn("#terms", "dropped.txt");
  if (kept) throw new Error("the drop was left to the browser, which would navigate to the file");
  if (!(await until(() => uploads.length === 3))) throw new Error("the dropped file was not uploaded");
  if (!(await until(async () => /\/tmp\/skein-drop-\S+\/dropped\.txt/.test((await screenOf("agent", BOX)).replace(/\n/g, ""))))) throw new Error("the dropped file's path did not reach the agent");
});
await check("a drop on a box's row in the rail attaches to that box, and a drop with no box says so", async () => {
  await page.evaluate(() => go("inbox"));
  await dropOn("#inboxlist", "nowhere.txt");
  if (!(await until(async () => (await page.locator("#notices .ntext").count()) === 1))) throw new Error("a drop with no box said nothing");
  if (!(await text("#notices .ntext")).startsWith("Open a box first")) throw new Error(`it says ${await text("#notices .ntext")}`);
  await page.evaluate(() => { notices.length = 0; renderNotices(); });
  if (uploads.length !== 3) throw new Error(`a drop with no box uploaded: ${JSON.stringify(uploads)}`);
  await dropOn(`#railbody [data-box="${BOX}"]`, "onrow.txt");
  if (!(await until(() => uploads.length === 4))) throw new Error("the drop on the row was not uploaded");
  if (uploads[3].name !== "onrow.txt") throw new Error(`uploaded ${JSON.stringify(uploads)}`);
  if (!(await until(async () => (await page.evaluate(() => NX.place === "box" && NX.box)) === BOX))) throw new Error("the box was not opened");
  if (!(await until(async () => /\/tmp\/skein-drop-\S+\/onrow\.txt/.test((await screenOf("agent", BOX)).replace(/\n/g, ""))))) throw new Error("the path did not reach the agent");
  // The checks below begin on the Rules tab, where the ones above found the box.
  await tab("rules").click();
});

console.log("\nSettings");
await check("the settings open beside the tab, each saying when it takes effect", async () => {
  await page.locator("#boxsetbtn").click();
  if (!(await until(async () => (await page.locator("#boxset .bsrow").count()) >= 5))) throw new Error(`the panel says ${await text("#boxset")}`);
  const disk = await text('#boxset .bsrow[data-row="disk"]');
  if (!disk.includes("Applies at once.")) throw new Error(`disk: ${disk}`);
  const priv = await text('#boxset .bsrow[data-row="privileged"]');
  if (!priv.includes("From this box's next start.")) throw new Error(`skein developer box: ${priv}`);
  // SKEIN-1698: the row is named as skein's developer box, the name the classic page gives it.
  if (!priv.includes("skein developer box") || /workshop/i.test(priv)) throw new Error(`the developer box row is named ${priv}`);
  if (await page.locator('#boxset .bsrow[data-row="git-scope"]').count()) throw new Error("the removed GitHub-scope choice is drawn");
  if (!(await page.locator("#bp-rules").isVisible())) throw new Error("the open tab went away when the settings opened");
});
await check("a changed setting is saved alone", async () => {
  await page.locator('#boxset [data-set="disk"]').fill("10g");
  await page.locator('#boxset [data-set="disk"]').blur();
  if (!(await until(() => posts.length > 0))) throw new Error("nothing was saved");
  if (JSON.stringify(posts) !== JSON.stringify([{ setting: "disk", value: "10g" }])) throw new Error(`sent ${JSON.stringify(posts)}`);
  if (!(await until(async () => (await text('#boxset [data-said="disk"]')).includes("Saved")))) throw new Error(`the row says ${await text('#boxset .bsrow[data-row="disk"]')}`);
});
await check("a setting the server refuses says why, and the rest stay as they were", async () => {
  await page.locator('#boxset [data-set="disk"]').fill("lots");
  await page.locator('#boxset [data-set="disk"]').blur();
  if (!(await until(async () => (await text('#boxset [data-said="disk"]')).includes("Not saved: \"lots\" is not a size")))) throw new Error(`the row says ${await text('#boxset .bsrow[data-row="disk"]')}`);
  if (posts.some(p => p.setting !== "disk")) throw new Error(`sent ${JSON.stringify(posts)}`);
  await page.locator("#boxsetbtn").click();
  if (await page.locator("#boxset").isVisible()) throw new Error("Settings did not close the panel");
});
// SKEIN-864: the panel says what the mount cover is; read as one sentence from the row's label, value and hint, for a box that matches a
// repository and one that matches none.
//
// **Waited for, not read at the first row** (CI run 49277073324). Reopened on the same box,
// `loadBoxSettings` leaves the last panel drawn while it asks again, so the row is there at once
// holding the PREVIOUS answer; read then, an uncovered box read "on" wherever the answer was slow.
// So this waits for the sentence it wants and, if that never comes, reports what the row last said.
//
// The panel keeps what it last drew until the settings route answers (`loadBoxSettings` redraws
// only once it has), so a row read straight after opening can be the previous box state's. Emptied
// first, a row found is this opening's.
const openFreshSettings = async () => {
  await page.evaluate(() => { document.getElementById("boxset").innerHTML = ""; });
  await page.locator("#boxsetbtn").click();
};
const coverSays = async (of, want) => {
  settingsOf = of;
  await openFreshSettings();
  const row = '#boxset .bsrow[data-row="exposure"]';
  const read = async () => ((await page.locator(row).count())
    ? `${await text(`${row} .bsl`)}: ${await text(`${row} .bsv`)}. ${await text(`${row} .bshint`)}`
    : `no mount cover row; the panel says ${await text("#boxset")}`);
  await until(async () => (await read()) === want);
  const said = await read();
  await page.locator("#boxsetbtn").click();
  return said;
};
await check("the settings say what the mount cover is, from the box's exposure", async () => {
  const coveredWant = "Mount cover: on. This box sees only its own repo's folders.";
  const covered = await coverSays(BOX, coveredWant);
  if (covered !== coveredWant) throw new Error(`covered: ${covered}`);
  const uncoveredWant = "Mount cover: off. This box matches no repo, so it sees every repo.";
  const uncovered = await coverSays(ADRIFT, uncoveredWant);
  if (uncovered !== uncoveredWant) throw new Error(`uncovered: ${uncovered}`);
});

// SKEIN-863: under Mount cover, the switch that lets a box skein would refuse start anyway. Drawn
// only for an uncovered box (or one already allowed); pressed, it goes to the real server, and the
// flag the refusal reads is checked on disk, on and then off again.
const uncoveredRow = '#boxset .bsrow[data-row="uncovered"]';
const uncoveredSwitch = `${uncoveredRow} button.sw[data-set="uncovered"]`;
await check("Start uncovered is drawn for an uncovered box only, and flips the box's flag", async () => {
  settingsOf = BOX;
  await openFreshSettings();
  if (!(await until(async () => (await page.locator('#boxset .bsrow[data-row="exposure"]').count()) > 0))) throw new Error(`no Mount cover row: ${await text("#boxset")}`);
  if (await page.locator(uncoveredRow).count()) throw new Error("a covered box is offered Start uncovered");
  await page.locator("#boxsetbtn").click();

  settingsOf = ADRIFT;
  await openFreshSettings();
  if (!(await until(async () => (await page.locator(uncoveredSwitch).count()) === 1))) throw new Error(`no Start uncovered switch for an uncovered box: ${await text("#boxset")}`);
  const order = await page.locator("#boxset .bsrow").evaluateAll(els => els.map(e => e.dataset.row));
  if (order[order.indexOf("exposure") + 1] !== "uncovered") throw new Error(`the switch is not right under Mount cover: ${order}`);
  const row = await text(uncoveredRow);
  if (!row.includes("Start uncovered") || /workshop/i.test(row)) throw new Error(`the row says ${row}`);
  if ((await page.locator(uncoveredSwitch).getAttribute("aria-checked")) !== "false" || allowedOnDisk()) throw new Error("the switch starts on");

  await page.locator(uncoveredSwitch).click();
  if (!(await until(() => allowedOnDisk()))) throw new Error(`the server never wrote the flag; the row says ${await text(uncoveredRow)}`);
  if (!(await until(async () => (await page.locator(uncoveredSwitch).getAttribute("aria-checked")) === "true"))) throw new Error(`the switch is not drawn on: ${await text(uncoveredRow)}`);
  if (!(await until(async () => (await text(`${uncoveredRow} .bssaid`)).includes("Saved")))) throw new Error(`the row says ${await text(uncoveredRow)}`);

  await page.locator(uncoveredSwitch).click();
  if (!(await until(() => !allowedOnDisk()))) throw new Error("turning it off left the flag on disk");
  if (!(await until(async () => (await page.locator(uncoveredSwitch).getAttribute("aria-checked")) === "false"))) throw new Error(`the switch is not drawn off: ${await text(uncoveredRow)}`);
  await page.locator("#boxsetbtn").click();
  settingsOf = BOX;
});

// SKEIN-2002: each box's own switch for the GitHub broker, saved to the real server, which writes
// the flag the box's next start reads; on and then off again.
const brokerRow = '#boxset .bsrow[data-row="gh_broker"]';
const brokerSwitch = `${brokerRow} button.sw[data-set="gh_broker"]`;
await check("GitHub through the broker shows, says when it applies, and flips the box's flag", async () => {
  await openFreshSettings();
  if (!(await until(async () => (await page.locator(brokerSwitch).count()) === 1))) throw new Error(`no GitHub through the broker switch: ${await text("#boxset")}`);
  const row = await text(brokerRow);
  if (!row.includes("GitHub through the broker") || !row.includes("From this box's next start.")) throw new Error(`the row says ${row}`);
  if ((await page.locator(brokerSwitch).getAttribute("aria-checked")) !== "false" || brokerOnDisk()) throw new Error("the switch starts on");

  await page.locator(brokerSwitch).click();
  if (!(await until(() => brokerOnDisk()))) throw new Error(`the server never wrote the flag; the row says ${await text(brokerRow)}`);
  if (!(await until(async () => (await page.locator(brokerSwitch).getAttribute("aria-checked")) === "true"))) throw new Error(`the switch is not drawn on: ${await text(brokerRow)}`);
  if (!(await until(async () => (await text(`${brokerRow} .bssaid`)).includes("Saved")))) throw new Error(`the row says ${await text(brokerRow)}`);

  await page.locator(brokerSwitch).click();
  if (!(await until(() => !brokerOnDisk()))) throw new Error("turning it off left the flag on disk");
  if (!(await until(async () => (await page.locator(brokerSwitch).getAttribute("aria-checked")) === "false"))) throw new Error(`the switch is not drawn off: ${await text(brokerRow)}`);
  await page.locator("#boxsetbtn").click();
});

console.log("\nStop and Delete");
// The loss and the destroy are faked here, the loss in each of its three shapes, because the real
// routes need a box with a checkout (the Rust tests read real ones: `diff::tests`, `sandbox::tests`)
// and a destroy that ran would end this fixture's box. What is under test is that the page shows
// the loss before asking, sends the typed name and nothing until it is the box's, and offers the
// safe step.
let loss = { known: true, commits: 3, changes: 1, stashes: 0, from: "box" };
const destroys = [];
const stops = [];
let refuseDestroy = "";
let destroyWarning = "";
// A browser alert is what SKEIN-1651 removed: playwright dismisses one unseen, so they are counted.
const dialogs = [];
page.on("dialog", d => { dialogs.push(d.message()); d.dismiss().catch(() => {}); });
await page.route(`**/api/boxes/${BOX}/unpushed`, route => { seen(route); route.fulfill(json(loss)); });
await page.route(`**/api/boxes/${BOX}/destroy`, route => {
  destroys.push(JSON.parse(route.request().postData() || "null"));
  if (refuseDestroy) return route.fulfill({ status: 400, contentType: "application/json", body: JSON.stringify({ error: refuseDestroy }) });
  route.fulfill(json({ warning: destroyWarning || null }));
});
// A stop answers when `stopHeld` is released, so what the panel says while one runs can be read.
let stopHeld = null;
await page.route(`**/api/boxes/${BOX}/stop`, async route => {
  stops.push(route.request().method());
  if (stopHeld) await stopHeld.promise;
  route.fulfill(json({}));
});
// Stop, through its question. For a box at work: with nothing asked this waits for the question's own
// button and fails. An idle box is stopped by the first press.
const pressStop = async () => {
  await page.locator("#bsstop").click();
  await page.locator("#bsstopyes").click();
};
const openDelete = async () => {
  if (!(await page.locator("#boxset").isVisible())) await page.locator("#boxsetbtn").click();
  await until(async () => (await page.locator("#bsdel").count()) === 1);
  if ((await page.locator("#bsdel").getAttribute("aria-expanded")) !== "true") await page.locator("#bsdel").click();
};
await check("Delete says what the box would lose before it asks for the name", async () => {
  await openDelete();
  if (!(await until(async () => (await page.locator("#bslosssays").count()) === 1))) throw new Error(`the panel says ${await text("#bsend")}`);
  const says = await text("#bslosssays");
  if (says !== "Deleting alpha-main loses work no remote has: 3 commits no remote has and 1 uncommitted change. It cannot be undone.") throw new Error(`it says ${JSON.stringify(says)}`);
  if ((await text("#bsdelgo")) !== "Delete and lose 3 commits and 1 uncommitted change") throw new Error(`the button says ${await text("#bsdelgo")}`);
  if (!(await page.locator("#bspush").isVisible())) throw new Error("pushing first is not offered");
});
await check("the delete is armed only by the box's name typed, and sends that name", async () => {
  if (!(await page.locator("#bsdelgo").isDisabled())) throw new Error("the delete is armed before anything is typed");
  await page.locator("#bstyped").fill("alpha-mai");
  if (!(await page.locator("#bsdelgo").isDisabled())) throw new Error("a name one letter short armed the delete");
  await page.locator("#bstyped").press("Enter");
  await page.waitForTimeout(300);
  if (destroys.length) throw new Error(`sent ${JSON.stringify(destroys)} for a name that is not the box's`);
  refuseDestroy = "the fleet said no";
  await page.locator("#bstyped").fill("alpha-main");
  if (await page.locator("#bsdelgo").isDisabled()) throw new Error("the box's name did not arm the delete");
  await page.locator("#bsdelgo").click();
  if (!(await until(async () => (await text("#bsendsaid")).includes("Not deleted: the fleet said no")))) throw new Error(`the panel says ${await text("#bsend")}`);
  if (JSON.stringify(destroys) !== JSON.stringify([{ name: "alpha-main" }])) throw new Error(`sent ${JSON.stringify(destroys)}`);
  if (!NXtabsHas(await page.evaluate(() => NX.tabs), BOX)) throw new Error("a refused delete closed the box");
});
function NXtabsHas(tabs, name) { return Array.isArray(tabs) && tabs.includes(name); }
await check("a box that could not be read is never said to have nothing to lose", async () => {
  loss = { known: false, why: "skein could not read alpha-main's checkout: no HEAD" };
  await page.locator("#bsrecheck").click();
  if (!(await until(async () => (await page.locator("#bslosssays").count()) && (await text("#bslosssays")).startsWith("skein could not tell")))) throw new Error(`it says ${await text("#bsend")}`);
  const says = await text("#bslosssays");
  if (!says.includes("no HEAD") || /loses only the box/.test(says)) throw new Error(`it says ${JSON.stringify(says)}`);
  if ((await text("#bsdelgo")) !== "Delete alpha-main anyway") throw new Error(`the button says ${await text("#bsdelgo")}`);
  loss = { known: true, commits: 0, changes: 0, stashes: 0, from: "checkout" };
  await page.locator("#bsrecheck").click();
  if (!(await until(async () => (await text("#bsend")).includes("loses only the box")))) throw new Error(`it says ${await text("#bsend")}`);
  if (!(await text("#bslossfrom")).includes("Read from its checkout")) throw new Error(`from: ${await text("#bsend")}`);
  if (await page.locator("#bspush").count()) throw new Error("pushing first is offered with nothing to push");
});
await check("pushing first types the request into the Agent and does not send it", async () => {
  loss = { known: true, commits: 2, changes: 0, stashes: 0, from: "box" };
  await page.locator("#bsrecheck").click();
  await until(async () => (await page.locator("#bspush").count()) === 1);
  await page.locator("#bspush").click();
  if ((await tab("agent").getAttribute("aria-selected")) !== "true") throw new Error("the Agent tab is not the open one");
  if (!(await until(async () => (await screenOf("agent", BOX)).includes("push every branch")))) throw new Error(`the agent shows ${JSON.stringify(await screenOf("agent", BOX))}`);
  if (!(await text("#bsendsaid")).includes("not sent")) throw new Error(`the panel says ${await text("#bsendsaid")}`);
  // The agent here is `cat` on a PTY: what is typed is echoed once, and a line that was sent comes
  // back a second time as cat's output.
  await page.waitForTimeout(500);
  const times = ((await screenOf("agent", BOX)).match(/push every branch/g) || []).length;
  if (times !== 1) throw new Error(`the request is on the agent's screen ${times} times, so it was sent`);
});
// SKEIN-2072. The Agent's socket is closed under the page, as a dropped connection closes it, and
// then every new one is refused. What would make it fail: "Typed" said of a socket that is gone, or
// the request parked on it for ever; or a dropped terminal not reconnected when it can be.
await check("a dropped terminal is reconnected and typed into, and one that cannot be is said to be, with nothing typed", async () => {
  const drop = async () => {
    await page.evaluate(n => terms.get(n).ws.close(), BOX);
    if (!(await until(() => page.evaluate(n => terms.get(n).ws.readyState === 3, BOX)))) throw new Error("the terminal did not drop, so this proves nothing");
  };
  // What goes out on a socket that is open; the screen may still show the request typed before.
  await page.evaluate(() => {
    window.__typed = [];
    const send = window.__realSend = WebSocket.prototype.send;
    WebSocket.prototype.send = function (d) { if (this.readyState === 1 && typeof d !== "string") window.__typed.push(new TextDecoder().decode(d)); return send.call(this, d); };
  });
  const typed = async () => (await page.evaluate(() => window.__typed)).filter(t => t.includes("push every branch")).length;
  await drop();
  await page.locator("#bspush").click();
  if (!(await until(async () => (await typed()) === 1))) throw new Error(`the request went out ${await typed()} times on an open terminal, and the panel says ${JSON.stringify(await text("#bsendsaid"))}`);
  if (!(await until(async () => (await text("#bsendsaid")).startsWith("Typed into its Agent tab")))) throw new Error(`the panel says ${await text("#bsendsaid")}`);
  await page.evaluate(() => {
    window.__realWS = window.WebSocket;
    window.WebSocket = class extends window.__realWS { constructor(u) { super(String(u).replace("/terminal?", "/no-terminal?")); } };
  });
  try {
    await drop();
    await page.locator("#bspush").click();
    if (!(await until(async () => (await text("#bsendsaid")).startsWith("Nothing was typed: its terminal is not connected.")))) throw new Error(`the panel says ${JSON.stringify(await text("#bsendsaid"))}`);
    // The same request from the repo page's Remove, which leaves for the box and says it in a notice.
    await page.evaluate(n => { repoAskPush(n); }, BOX);
    if (!(await until(async () => (await page.locator("#notices .ntext").allInnerTexts()).some(t => t.startsWith(`Nothing was typed to ${BOX}: its terminal is not connected.`))))) throw new Error("the repo page's Push branch says nothing");
    if ((await typed()) !== 1) throw new Error("something was typed though it says nothing was");
  } finally {
    await page.evaluate(n => { window.WebSocket = window.__realWS; WebSocket.prototype.send = window.__realSend; notices.length = 0; renderNotices(); reconnectTerm(n, "agent"); }, BOX);
  }
});
// SKEIN-2163. What would make it fail: the ask to push kept in the field that holds Stop's question,
// so that waiting for the terminal draws a question with no words whose button stops the box, or
// Stop's own question keeps the ask from being made.
await check("asking the agent to push first asks nothing about Stop, and works while Stop asks", async () => {
  if (!(await until(() => page.evaluate(n => terms.get(n).live && terms.get(n).ws.readyState === 1, BOX)))) throw new Error("the terminal is not connected, so this proves nothing");
  await page.evaluate(n => { terms.get(n).live = false; }, BOX);
  try {
    await page.locator("#bspush").click();
    if (!(await until(async () => (await text("#bsendsaid")) === "Waiting for its terminal to connect…"))) throw new Error(`the panel says ${JSON.stringify(await text("#bsendsaid"))}`);
    if (await page.locator("#bsstopask").count()) throw new Error(`Stop asks ${JSON.stringify(await text("#bsstopask"))}`);
    if (!(await page.locator("#bspush").isDisabled())) throw new Error("the ask can be pressed again while it waits");
    await page.evaluate(n => { boxNamed(n).state = "working"; }, BOX);
    await page.locator("#bsstop").click();
    if ((await text("#bsstopyes")) !== "Stop box") throw new Error(`Stop's question offers ${JSON.stringify(await text("#bsstopyes"))}`);
  } finally {
    // The terminal's first output, which is what the ask waits for.
    await page.evaluate(n => { const s = terms.get(n); s.live = true; s.ws.dispatchEvent(new MessageEvent("message", { data: new ArrayBuffer(0) })); }, BOX);
  }
  const said = () => until(async () => (await text("#bsendsaid")).startsWith("Typed into its Agent tab"));
  if (!(await said())) throw new Error(`the panel says ${JSON.stringify(await text("#bsendsaid"))}`);
  if (!(await page.locator("#bsstopyes").count())) throw new Error("the ask took Stop's question away");
  await page.evaluate(() => { boxEnd.said = ""; renderBoxEnd(); });
  await page.locator("#bspush").click();
  if (!(await said())) throw new Error("with Stop's question open, the ask does nothing");
  await page.locator("#bsstopno").click();
  await page.evaluate(() => loadBoxes());
});
// SKEIN-2011: while the stop runs, Delete is held back and the panel says why. What would make it
// fail: nothing said while the press is in flight, which is how it was.
await check("Stop says it keeps the checkout, says Delete waits while it runs, and stops", async () => {
  if (!(await text('#boxset .bsrow[data-row="stop"]')).includes("Its checkout, and everything in it, stays")) throw new Error(await text("#bsend"));
  let release;
  stopHeld = { promise: new Promise(r => { release = r; }) };
  await pressStop();
  try {
    if (!(await until(async () => (await page.locator("#bsdel").isDisabled()) && (await text("#bsendsaid")) === "Stopping alpha-main. Delete waits until the stop is done.")))
      throw new Error(`while it stops, Delete is ${(await page.locator("#bsdel").isDisabled()) ? "disabled" : "enabled"} and the panel says ${JSON.stringify(await text("#bsendsaid"))}`);
  } finally { stopHeld = null; release(); }
  if (!(await until(async () => (await text("#bsendsaid")).includes("Stopped.")))) throw new Error(`the panel says ${await text("#bsend")}`);
  if (JSON.stringify(stops) !== JSON.stringify(["POST"])) throw new Error(`stop sent ${JSON.stringify(stops)}`);
});
// SKEIN-2072: the person goes to another box while a Stop or a Delete runs, held here until let go.
// What would make it fail: what came of it written on whichever box's panel is open by then, or a
// delete closing that panel. The second box is a row the first one's is copied into; its routes
// answer from this page's stubs or refuse, and nothing here needs more of it.
await check("what came of a Stop or a Delete is said of its own box, and the panel of the box open by then is left alone", async () => {
  const TWO = "alpha-three";
  const row = (await page.evaluate(() => NX.boxes)).find(b => b.name === BOX);
  const list = route => route.fulfill(json([BOX, TWO].map(name => ({ ...row, name, state: "idle", agent: "claude" }))));
  await page.route("**/api/boxes", list);
  let held = null;
  const hold = route => { held = route; };
  await page.route(`**/api/boxes/${BOX}/stop`, hold);
  await page.route(`**/api/boxes/${BOX}/destroy`, hold);
  const panelOf = async n => {
    await page.evaluate(b => openBox(b), n);
    if (!(await page.locator("#boxset").isVisible())) await page.locator("#boxsetbtn").click();
    if (!(await until(async () => (await page.locator(`#bsend[data-subject="${n}"]`).count()) === 1))) throw new Error(`${n}'s settings did not open`);
  };
  const untouched = async when => {
    if (!(await page.locator("#boxset").isVisible())) throw new Error(`${when}: the other box's settings were closed`);
    if ((await page.locator("#bstyped").inputValue()) !== "alpha-thr") throw new Error(`${when}: what was typed there is gone`);
    if (await text("#bsendsaid")) throw new Error(`${when}: the other box's panel says ${JSON.stringify(await text("#bsendsaid"))}`);
  };
  const noticed = async want => {
    if (!(await until(async () => (await page.locator("#notices .ntext").allInnerTexts()).includes(want)))) throw new Error(`notices: ${JSON.stringify(await page.locator("#notices .ntext").allInnerTexts())}`);
  };
  try {
    await page.evaluate(() => loadBoxes());
    await panelOf(BOX);
    await page.locator("#bsstop").click();
    if (!(await until(() => held))) throw new Error("no stop was sent");
    await panelOf(TWO);
    await openDelete();
    await page.locator("#bstyped").fill("alpha-thr");
    await held.fulfill({ ...json({ error: "its session would not end" }), status: 500 });
    held = null;
    await noticed("alpha-main: Not stopped: its session would not end");
    await untouched("after the stop");
    await panelOf(BOX);
    await openDelete();
    await page.locator("#bstyped").fill(BOX);
    await page.locator("#bsdelgo").click();
    if (!(await until(() => held))) throw new Error("no delete was sent");
    await panelOf(TWO);
    await openDelete();
    await page.locator("#bstyped").fill("alpha-thr");
    // Back on its own panel the delete is still under way, not offered again.
    await panelOf(BOX);
    if (!(await until(() => page.locator("#bsdel").isDisabled()))) throw new Error("a delete under way is offered again");
    await panelOf(TWO);
    await openDelete();
    await page.locator("#bstyped").fill("alpha-thr");
    await held.fulfill(json({ warning: "its token was not revoked" }));
    await noticed("alpha-main is deleted, but its token was not revoked");
    await untouched("after the delete");
  } finally {
    await page.unroute("**/api/boxes", list);
    await page.unroute(`**/api/boxes/${BOX}/stop`, hold);
    await page.unroute(`**/api/boxes/${BOX}/destroy`, hold);
    await page.evaluate(([one, two]) => { notices.length = 0; renderNotices(); closeBox(two); loadBoxes(); openBox(one); }, [BOX, TWO]);
  }
});
await check("a delete the server accepts closes the box", async () => {
  refuseDestroy = "";
  await openDelete();
  await until(async () => (await page.locator("#bstyped").count()) === 1);
  await page.locator("#bstyped").fill("alpha-main");
  await page.locator("#bsdelgo").click();
  if (!(await until(async () => !NXtabsHas(await page.evaluate(() => NX.tabs), BOX)))) throw new Error("the deleted box's tab is still open");
  if (destroys.length !== 2 || destroys[1].name !== "alpha-main") throw new Error(`sent ${JSON.stringify(destroys)}`);
  // The notice is drawn as the box's view closes, so there being none now is there being none.
  if (await page.locator("#notices").count()) throw new Error(`a delete with nothing left to do said ${JSON.stringify(await text("#notices"))}`);
  await page.evaluate(n => openBox(n), BOX);
});
// SKEIN-2072. A box deleted from its own page, and one the list no longer has. What would make it
// fail: the terminal of the box the page moves to given the focus, so what is typed next reaches
// its agent; or that terminal never focused, when the person goes to it themselves.
await check("after a delete the page moves to another box, and what is typed next reaches no terminal", async () => {
  const GONE = "alpha-gone";
  const row = (await page.evaluate(() => NX.boxes)).find(b => b.name === BOX);
  let names = [BOX, GONE];
  const list = route => route.fulfill(json(names.map(name => ({ ...row, name, state: "idle", agent: "claude" }))));
  await page.route("**/api/boxes", list);
  await page.route(`**/api/boxes/${GONE}/unpushed`, route => route.fulfill(json({ known: true, commits: 0, changes: 0, stashes: 0, from: "box" })));
  await page.route(`**/api/boxes/${GONE}/destroy`, route => { names = [BOX]; route.fulfill(json({})); });
  const typedNowhere = async (words, how) => {
    if (!(await until(async () => (await page.evaluate(() => NX.place === "box" && NX.box)) === BOX))) throw new Error(`${how}: the page did not move to ${BOX}`);
    await page.waitForTimeout(300);
    await page.keyboard.type(words);
    await page.waitForTimeout(500);
    if ((await screenOf("agent", BOX)).includes(words)) throw new Error(`${how}: what was typed reached ${BOX}'s agent`);
  };
  const reopen = async () => { names = [BOX, GONE]; await page.evaluate(() => loadBoxes()); await page.evaluate(n => openBox(n), GONE); };
  try {
    await page.evaluate(n => { setPane(n, "agent"); openBox(n); }, BOX);
    await reopen();
    await openDelete();
    await page.locator("#bstyped").fill(GONE);
    await page.locator("#bsdelgo").click();
    await typedNowhere("zqzq", "deleted here");
    await reopen();
    names = [BOX];
    await page.evaluate(() => loadBoxes());
    await typedNowhere("zxzx", "gone from the list");
    await page.evaluate(n => openBox(n), BOX);
    await page.waitForTimeout(300);
    await page.keyboard.type("zyzy");
    if (!(await until(async () => (await screenOf("agent", BOX)).includes("zyzy")))) throw new Error("gone to by the person, its terminal does not take what is typed");
  } finally {
    await page.unroute("**/api/boxes", list);
    for (const r of ["unpushed", "destroy"]) await page.unroute(`**/api/boxes/${GONE}/${r}`);
    await page.evaluate(([one, two]) => { closeBox(two); loadBoxes(); openBox(one); }, [BOX, GONE]);
  }
});
await check("a delete that left something to do says so in the page, until it is closed", async () => {
  destroyWarning = "its work-tracking token was not revoked: revoke it by hand";
  try {
    // The delete before this one closed the settings on a panel drawn mid-delete, and this fixture's
    // box is still there to reopen, so that panel is what is in the DOM until the settings are read
    // again. `openDelete` would take it for an open one; wait for the fresh one instead.
    await page.locator("#boxsetbtn").click();
    if (!(await until(async () => (await page.locator('#bsdel[aria-expanded="false"]:not([disabled])').count()) === 1))) throw new Error(`the panel says ${await text("#boxset")}`);
    await page.locator("#bsdel").click();
    if (!(await until(async () => (await page.locator("#bstyped").count()) === 1))) throw new Error(`the panel says ${await text("#bsend")}`);
    await page.locator("#bstyped").fill("alpha-main");
    await page.locator("#bsdelgo").click();
    const want = "alpha-main is deleted, but its work-tracking token was not revoked: revoke it by hand";
    if (!(await until(async () => (await page.locator("#notices .ntext").count()) === 1))) throw new Error("the page drew no notice for the warning");
    if ((await text("#notices .ntext")) !== want) throw new Error(`the notice says ${JSON.stringify(await text("#notices .ntext"))}`);
    if (dialogs.length) throw new Error(`the warning came as a browser alert: ${JSON.stringify(dialogs)}`);
    // The box's view is gone, and the notice is not in it: it is still there in another place.
    if (NXtabsHas(await page.evaluate(() => NX.tabs), BOX)) throw new Error("the deleted box's tab is still open");
    if (await page.locator("#place-box #notices").count()) throw new Error("the notice is inside the box's view");
    await page.locator("#nav-fleet").click();
    await page.waitForTimeout(300);
    if (!(await page.locator("#notices .ntext").isVisible())) throw new Error("the notice went when the place changed");
    await page.locator("#notices button[data-notice]").click();
    if (!(await until(async () => (await page.locator("#notices").count()) === 0))) throw new Error("Close left the notice on screen");
  } finally {
    // Whatever happened, the checks below have the box open and no notice left over.
    destroyWarning = "";
    await page.evaluate(n => { notices.length = 0; renderNotices(); openBox(n); }, BOX);
  }
});

console.log("\nthe header's states");
const headSays = async (over, want, detail) => {
  rowOver = over;
  await page.evaluate(() => loadBoxes());
  if (!(await until(async () => (await text("#boxstate")) === want))) throw new Error(`the header says ${JSON.stringify(await text("#boxhead"))}`);
  const d = (await page.locator("#boxdetail").count()) ? await text("#boxdetail") : "";
  if (detail && !detail.test(d)) throw new Error(`under it: ${JSON.stringify(d)}`);
};
await check("a box being started says starting", () => headSays({ state: "starting" }, "starting"));
await check("a failed start says so, with its reason", () =>
  headSays({ state: "failed", failure: "sbx: no space left on device" }, "failed to start", /no space left on device/));
// `BoxView.start`, as `fleet::StartStep::view` spells it.
const CLONE = { step: "clone", doing: "Cloning the repo into the box", number: 3, of: 7 };
await check("a start says which step it is on", async () => {
  await headSays({ state: "starting", start: CLONE }, "starting");
  if (!(await until(async () => (await page.locator("#boxstep").count()) === 1))) throw new Error(`no step line: ${JSON.stringify(await text("#boxhead"))}`);
  const step = await text("#boxstep");
  if (step !== "Step 3 of 7: Cloning the repo into the box") throw new Error(`the step reads ${JSON.stringify(step)}`);
});
// Within a step that takes minutes, what it is doing now (`BoxView.start.now`, SKEIN-409).
await check("a start names what its step is doing now", async () => {
  const PROV = { step: "provision", doing: "Installing the kit and hooks", number: 6, of: 7, now: "linking the shared folder" };
  await headSays({ state: "starting", start: PROV }, "starting");
  const want = "Step 6 of 7: Installing the kit and hooks — linking the shared folder";
  if (!(await until(async () => (await page.locator("#boxstep").count()) === 1 && (await text("#boxstep")) === want)))
    throw new Error(`the step reads ${JSON.stringify((await page.locator("#boxstep").count()) ? await text("#boxstep") : "")}`);
});
await check("a failed start says where it stopped and what to do, beside its reason", async () => {
  const todo = "The clone did not finish. Check that the branch exists and the repo can be reached, then start it again.";
  await headSays({ state: "failed", failure: "git clone: Remote branch nope not found", start: { ...CLONE, what_to_do: todo } },
    "failed to start", /Remote branch nope not found/);
  if (!(await until(async () => (await page.locator("#boxtodo").count()) === 1))) throw new Error(`no what-to-do line: ${JSON.stringify(await text("#boxhead"))}`);
  const step = await text("#boxstep");
  if (step !== "Stopped at step 3 of 7: Cloning the repo into the box") throw new Error(`the step reads ${JSON.stringify(step)}`);
  if (await text("#boxtodo") !== todo) throw new Error(`what to do reads ${JSON.stringify(await text("#boxtodo"))}`);
});
await check("a compacting box says compacting", () => headSays({ state: "compacting" }, "compacting", /summarised/));
await check("a box whose engine went quiet says not reporting, and for how long", () =>
  headSays({ state: "not-reporting", engine_seen: new Date(Date.now() - 7 * 60000).toISOString() }, "not reporting", /last reported 7 min ago/));

// SKEIN-2011: a box that is not up has Restart and Stop disabled, and each says why beside it, in
// words on the page rather than only in a tooltip, and which step works instead. The owner's box
// read `unknown` (placed in an earlier boot, no session, no directory) with both disabled and the
// header saying nothing. What would make it fail: `#boxrestartwhy` not drawn, or drawn for a box
// that is up; the panel's Stop row keeping the reason it was drawn with after the box changed; Stop
// held back on a box that is up with its agent quiet.
await check("a box that is not up says beside Restart and beside Stop why they are held back, and what to do", async () => {
  if (!(await page.locator("#boxset").isVisible())) await page.locator("#boxsetbtn").click();
  await page.locator("#bsstop").waitFor();
  const cases = [
    ["unknown", "skein cannot tell whether it is running, so Restart is held back. Opening its Agent or Shell tab starts it, or reconnects to it if it is up after all.",
      "skein cannot tell whether it is running, so Stop is held back. Opening its Agent or Shell tab starts it, or reconnects to it if it is up after all."],
    ["stale", "It is not running, so there is nothing to restart. Opening its Agent or Shell tab starts it again, as it was left.",
      "It is not running, so there is nothing to stop. Opening its Agent or Shell tab starts it again, as it was left."],
    ["starting", "It is still starting, so there is nothing to restart yet. Restart comes back once it is up.",
      "It is still starting. Stop ends the start and leaves the box stopped, to start again or delete."],
    ["failed", "Its last start failed, so nothing is running to restart. Opening its Agent or Shell tab starts it again.",
      "Its last start failed, so nothing is running to stop. Opening its Agent or Shell tab starts it again."],
  ];
  for (const [state, restart, stop] of cases) {
    rowOver = { agent: "claude", state, ...(state === "failed" ? { failure: "sbx: no space left on device" } : {}) };
    await page.evaluate(() => loadBoxes());
    const said = async () => (await page.locator("#boxrestartwhy").count()) && (await page.locator("#boxrestartwhy").isVisible())
      && (await text("#boxrestartwhy")) === restart && (await text("#bsstopwhen")) === stop;
    if (!(await until(said))) {
      throw new Error(`${state}: beside Restart ${JSON.stringify((await page.locator("#boxrestartwhy").count()) ? await text("#boxrestartwhy") : null)}, `
        + `beside Stop ${JSON.stringify(await text("#bsstopwhen"))}`);
    }
    if (await page.locator("#boxrestartbtn").isEnabled()) throw new Error(`${state}: Restart is enabled`);
    if ((await page.locator("#bsstop").isEnabled()) !== (state === "starting")) throw new Error(`${state}: Stop is ${state === "starting" ? "disabled" : "enabled"}`);
    if ((await page.locator("#boxrestartbtn").getAttribute("title")) !== restart) throw new Error(`${state}: Restart's tooltip is ${await page.locator("#boxrestartbtn").getAttribute("title")}`);
  }
  rowOver = { agent: "claude", state: "not-reporting", engine_seen: new Date(Date.now() - 7 * 60000).toISOString() };
  await page.evaluate(() => loadBoxes());
  if (!(await until(async () => (await page.locator("#bsstop").isEnabled()) && (await page.locator("#boxrestartbtn").isEnabled()))))
    throw new Error(`a box up with its agent quiet: Stop ${await page.locator("#bsstop").isEnabled()}, Restart ${await page.locator("#boxrestartbtn").isEnabled()}`);
  if (await page.locator("#boxrestartwhy").count()) throw new Error(`a box that is up says ${JSON.stringify(await text("#boxrestartwhy"))}`);
  rowOver = null;
  await page.evaluate(() => loadBoxes());
  await page.locator("#boxsetbtn").click();
});

// SKEIN-2066, SKEIN-2180: a first start is stopped by one press, and the box it leaves, which was
// never made, is deleted with the folder that is named first. What would make it fail: Stop held back
// or asking about an agent there is none of; what it says keeping a checkout there may not be; or the
// folder not named, or said to go when skein leaves it.
await check("a box that is still starting is stopped, and its delete names the folder that goes with it", async () => {
  const before = stops.length;
  rowOver = { agent: "claude", state: "starting", start: CLONE };
  await page.evaluate(() => loadBoxes());
  if (!(await page.locator("#boxset").isVisible())) await page.locator("#boxsetbtn").click();
  await until(() => page.locator("#bsstop").isEnabled());
  await page.locator("#bsstop").click();
  if (!(await until(async () => (await text("#bsendsaid")) === "Stopped. You can start it again, or delete it."))) throw new Error(`the panel says ${JSON.stringify(await text("#bsendsaid"))}`);
  if (stops.length !== before + 1) throw new Error(`${stops.length - before} stops were sent`);
  const folder = "/boxes/alpha-main";
  loss = { known: true, commits: 0, changes: 2, stashes: 0, from: "checkout", folder };
  rowOver = { agent: "claude", state: "stale", unmade: true };
  await page.evaluate(() => loadBoxes());
  await openDelete();
  if (await page.locator("#bsrecheck").count()) await page.locator("#bsrecheck").click();
  if (!(await until(async () => (await page.locator("#bslossfolder").count()) && (await text("#bslossfolder")) === `Its folder ${folder} is removed with it.`))) throw new Error(`the panel says ${await text("#bsend")}`);
  if (!(await text("#bslosssays")).includes("2 uncommitted changes")) throw new Error(`it says ${await text("#bslosssays")}`);
  loss = { known: true, commits: 0, changes: 0, stashes: 0, from: "kept", folder };
  await page.locator("#bsrecheck").click();
  if (!(await until(async () => (await page.locator("#bslosssays").count()) && (await text("#bslosssays")).includes(`The folder ${folder} is left as it is`)))) throw new Error(`the panel says ${await text("#bsend")}`);
  if (await page.locator("#bslossfolder").count()) throw new Error("a folder that stays is said to go");
  await page.locator("#bsdel").click();
  rowOver = null;
  await page.evaluate(() => loadBoxes());
  await page.locator("#boxsetbtn").click();
});

// SKEIN-2084: an ended terminal is opened again by the person, by each way there is, and by nothing
// else. The stand-in session is `cat`, so ^D ends it as an agent that exits, or a stopped box, does.
await check("an ended terminal says how to open it again, and stays ended until it is asked", async () => {
  const kinds = { agent: "Agent", shell: "Shell" };
  const live = kind => page.evaluate(([k, n]) => { const s = (k === "shell" ? shells : terms).get(n); return !!s && !s.dead && s.ws.readyState === 1; }, [kind, BOX]);
  const opened = () => sockets.length;
  for (const kind of ["agent", "shell"]) {
    const marker = kind === "agent" ? AGENT_READY : SHELL_READY;
    const end = async () => {
      if (!(await until(async () => (await live(kind)) && (await screenOf(kind, BOX)).includes(marker)))) throw new Error(`${kind}: no live terminal to end: ${JSON.stringify(await screenOf(kind, BOX))}`);
      await page.locator("#place-box .thost.on .xterm").click();
      await page.keyboard.press("Control+d");
      const want = `This terminal has ended. Press Enter, or click ${kinds[kind]}, to open it again; that starts the box if it is not running.`;
      if (!(await until(async () => (await screenOf(kind, BOX)).replace(/\n/g, "").includes(want)))) throw new Error(`${kind}: the ended terminal says ${JSON.stringify(await screenOf(kind, BOX))}`);
    };
    const reopens = async (how, act) => {
      await end();
      const before = opened();
      await act();
      if (!(await until(async () => opened() === before + 1 && (await live(kind))))) throw new Error(`${kind}: ${how} opened ${opened() - before} terminals, live: ${await live(kind)}`);
      if ((await screenOf(kind, BOX)).includes("has ended")) throw new Error(`${kind}: ${how} kept the ended terminal`);
    };
    await tab(kind).click();
    await end();
    const before = opened();
    // What the page does by itself: a new board, and coming back to the box without choosing it.
    await page.evaluate(n => { go("inbox"); go("box", n); return loadBoxes(); }, BOX);
    await page.waitForTimeout(1000);
    if (opened() !== before) throw new Error(`${kind}: ${opened() - before} terminals were opened with nobody asking`);
    await page.locator("#place-box .thost.on .xterm").click();
    await page.keyboard.press("Enter");
    if (!(await until(async () => opened() === before + 1 && (await live(kind))))) throw new Error(`${kind}: Enter opened ${opened() - before} terminals`);
    await reopens("its tab", () => tab(kind).click());
    await reopens("the box's row in the list", () => page.locator(`#railbody [data-box="${BOX}"]`).first().click());
    await reopens("the box's tab in the strip", () => page.locator(`#tabs [data-tab="${BOX}"]`).first().click());
  }
});

// SKEIN-2084. What would make it fail: opening the box sending nothing, as it was (the page's words
// said it started again and it did not), or the create sent without `again`'s branch.
await check("opening a box whose first start failed starts it again, on its branch and with its task", async () => {
  const launches = () => (fs.existsSync(LATE_LOG) ? fs.readFileSync(LATE_LOG, "utf8").trim().split("\n") : []);
  const create = body => page.evaluate(async ([n, b]) => (await fetch(`/api/boxes/${n}/create`, {
    method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(b),
  })).status, [LATE, body]);
  // The box's directory is there for its session's socket, so its name is asked for under none.
  fs.renameSync(path.join(fleet, LATE), path.join(root, "late-session"));
  if ((await create({ repo: "alpha", branch: "feat/late", task: "count the files" })) !== 202) throw new Error("the first create was refused");
  fs.renameSync(path.join(root, "late-session"), path.join(fleet, LATE));
  // `skein start`'s launch writes this; the stand-in does not.
  fs.mkdirSync(path.join(home, "launch"), { recursive: true });
  fs.writeFileSync(path.join(home, "launch", `${LATE}.json`), JSON.stringify({ branch: "feat/late", agent: "claude" }));
  const state = () => page.evaluate(async n => { await loadBoxes(); return boxNamed(n)?.state; }, LATE);
  if (!(await until(async () => (await state()) === "failed"))) throw new Error(`the box's row is ${await state()}`);
  // The page coming to it, with nobody asking: it says what starts it again, and starts nothing.
  await page.evaluate(n => { setPane(n, "agent"); NX.tabs.push(n); go("box", n); }, LATE);
  const says = async want => (await until(async () => (await screenOf("agent", LATE)).replace(/\n/g, " ").replace(/\s+/g, " ").includes(want)))
    || (() => { throw new Error(`the terminal does not say ${JSON.stringify(want)}`); })();
  await says("Press Enter, or click Agent, to start it again.");
  await page.waitForTimeout(500);
  if (launches().length !== 1) throw new Error(`it was started ${launches().length} times with nobody asking`);
  // Asked, and refused by the same cause: tried once, not over and over.
  await page.locator("#place-box .thost.on .xterm").click();
  await page.keyboard.press("Enter");
  if (!(await until(async () => launches().length === 2))) throw new Error(`Enter launched it ${launches().length - 1} times: ${await screenOf("agent", LATE)}`);
  await page.waitForTimeout(500);
  fs.writeFileSync(LATE_OK, "");
  if (!(await until(async () => (await state()) === "failed"))) throw new Error(`the box's row is ${await state()}`);
  await tab("agent").click();
  await says("Starting it again.");
  if (!(await until(async () => (await screenOf("agent", LATE)).includes(AGENT_READY), 15000))) throw new Error(`the box is up and its terminal shows ${JSON.stringify(await screenOf("agent", LATE))}`);
  if (JSON.stringify(launches()) !== JSON.stringify(["feat/late", "feat/late", "feat/late"])) throw new Error(`launched on ${JSON.stringify(launches())}`);
  if (fs.readFileSync(path.join(home, "first-tasks", LATE), "utf8") !== "count the files") throw new Error("the task was lost");
});

await check("the page raised no errors", () => {
  page.seen.sayBlips();
  if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
});
if (process.env.SKEIN_NEXT_SHOT) {
  rowOver = null;
  await page.evaluate(() => loadBoxes());
  await tab("files").click();
  await page.locator("#boxsetbtn").click();
  await page.waitForTimeout(500);
  await page.screenshot({ path: process.env.SKEIN_NEXT_SHOT });
  console.log(`screenshot: ${process.env.SKEIN_NEXT_SHOT}`);
}

// What would make this fail: the fixture's record unstamped again, so the crossings the server makes
// into the box by itself are refused at the guard; the prune of its tool caches is one, at start.
await check("the server never refused the box's address as one it cannot prove", () => {
  const refused = log().split("\n").filter(l => l.includes("placed before skein checked anchors"));
  if (refused.length) throw new Error(refused.slice(0, 3).join(" | "));
});

const failed = report({ log });
if (failed.length) {
  const shot = path.join(root, "next-box-failure.png");
  await page.screenshot({ path: shot }).catch(() => {});
  console.log(`fixture kept for inspection: ${root} (screenshot ${shot})`);
}
await closeBrowser(browser);
for (const srv of listeners) srv.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

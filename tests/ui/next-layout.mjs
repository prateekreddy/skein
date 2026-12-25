// The cockpit (/) at the three widths people use it at — a phone (390px), a laptop (1280px)
// and a desktop (1600px) — measured in a real browser against a real `skein-server` (SKEIN-1789).
//
// Every claim is a measurement of a page a person could be looking at: a rectangle, what a click at
// a point would land on, how wide the page scrolls. "On screen" means hittable: the element is what
// `elementFromPoint` finds at its own centre, inside the window, not merely present in the DOM.
//
// What it measures:
// - at 390, the rail and the tab strip with no sideways scroll on the page, on the Inbox, on a box
//   and with the box's settings open;
// - at 1280 and 1600, a box's header with Restart beside it, and its settings with Stop and Delete;
// - the narrow window SKEIN-1597 built (screen 16): an Inbox item opens as a panel over the list
//   rather than beside it. `next-inbox.mjs` drives that panel's keys at 820px; this measures it at a
//   phone's width and checks the wide window still puts the item beside the list.
// - at 390 and 1280, the repo page, its move dialog, Fleet and Settings (SKEIN-1828): neither the
//   page nor the place's own scroller scrolls sideways, and its primary controls are on screen,
//   reached by a scroll down and never by a sideways one (New box, the jobs switch and Move; the
//   dialog's primary button and Cancel; Fleet's order switch and Name it; Settings' pages, and
//   Cost's Refresh and period).
//
// - at 820, between 721px and 900px wide (screen 16, SKEIN-1985): the rail folded to a 52px strip
//   with the Inbox's count, Fleet, Memory, a dot per open box, three gauges and Settings, each working; and
//   the tab strip kept to one row of what fits, the open box among it, with "+N" for the rest.
//
// Restart asking when the agent is working is `next-box.mjs`'s, and is not repeated here.
//
// # The fixture
//
// One repo, `alpha`, with three placed boxes, one of them with a name long enough to crowd a tab
// strip, all three open as tabs; and one question waiting from `alpha-main`, so the Inbox has an
// item. Settings is faked in the BROWSER, as in `next-box.mjs`: what it reads lives inside a box.
//
// # How each check was made to fail
//
// Each was broken, the page rebuilt and the suite run; the check named went red:
//
// - `.tab`'s `min-height` taken out, so a wrapped strip shares its 34px among its rows: "every
//   open box's tab is on screen, a full row tall" at 390 (the tabs were 14px).
// - the 720px media query's `#app { flex-direction:column }` taken out, so the 236px rail squeezes
//   the work area to 154px: "the rail is above the work area, the full width" at 390.
// - `.tab .tn` given a 600px min-width: "the page does not scroll sideways" at 390.
// - `.bsend`'s `position:sticky` taken out: "Settings has Stop and Delete on screen" at 1280.
// - the 900px media query's `.idetail { position:absolute }` taken out: "an Inbox item opens as a
//   panel over the list" at 390.
// - `#rpnew` given a 600px min-width: "the repo page does not scroll sideways, …" at 390 (the page
//   scrolled 226px).
// - `.mvleft` given a 600px min-width: "the move dialog is inside the window, …" at 390 (its overlay
//   and card scrolled sideways).
// - `.fscroll`'s `overflow-x` made visible: "Fleet does not scroll sideways, …" at 390 (`#fleetlist`
//   scrolled 350px; the page itself did not, which is why the place's scroller is asked too).
// - `#costkind` given a 600px min-width: "Settings does not scroll sideways, …" at 390 (`#cost`).
// - `.frecon .fwhere` left `nowrap`, as it was: "Fleet does not scroll sideways, …" at 390 and 1280
//   (`#fleetlist` scrolled sideways), with the loop below whose words do not break.
// - `.rpsk` made `nowrap` with `overflow:hidden` and `.rpsl` 600px wide, so the switch and Move are
//   clipped off their rows' edge with nothing scrolling: "the repo page …, and New box, the jobs
//   switch and Move are on screen" at 390 and 1280. This one passed until `reachAll` refused a
//   sideways scroll: `scrollIntoView` had scrolled the clipped row to show them.
//
// - redraw.js not putting a scroller's scroll back after a rebuild, as it was: "Move stays where it
//   was first drawn while the repo page's late answers arrive" at 1280 (the identities moved it on
//   screen from y 497 to 799 with its place in the page unchanged: `.rppage` is drawn inside the
//   part, so each answer rebuilt it scrolled to the top), the cause of CI's "#rpmove: off screen at
//   1177,813".
// - `.rploss`'s fixed two-line height taken out, as it was: "Move stays where it was first drawn
//   while the repo page's late answers arrive" at 390 (what each box has not pushed moved it from
//   201,1030 to 201,1284), the box rows growing as each answer landed under a press on Move.
//
// - `#rail`'s `min-width:0` taken out (SKEIN-2010): "the rail keeps its 236px, …" at 1280 and 1600
//   (340px), and "the rail is beside the work area, and the tab strip is one row …" at 1280 (52px).
//
//   node tests/ui/next-layout.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { closeBrowser, erring, ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const API_TOKEN = "y".repeat(64);
const FLEET = "skein-next-layout";
const BOXES = ["alpha-main", "alpha-feat-session-token-store-rework", "alpha-spike"];
// Two more, opened only in the 820px window, so its one-row tab strip has more than fits.
const EXTRA = ["alpha-docs-refresh", "alpha-release-notes"];

const root = freshFixture(fixtureRoot(), "skein-next-layout");
const home = path.join(root, "home");
// The fleet root is `f`, and the longest name is as long as fits, so that box's socket path is
// inside the 107 bytes a unix socket's address holds and it reads as running, as the other two do
// (SKEIN-2010). Past them, node bound it cut short, the box read as stopped, and a terminal opened
// on it would start it (SKEIN-2006). A link to a shorter root is not the way out: the harness puts
// the server's HOME at the deepest directory SKEIN_HOME and the fleet root share, which for a link
// beside the fixture is the fixture root every suite shares, and tearing that down ended the other
// suites' servers in CI. So the length is checked here, and the suite refuses rather than drawing
// the long box stopped.
const fleet = path.join(root, "f");
for (const name of [...BOXES, ...EXTRA]) {
  const sock = path.join(fleet, name, "session.sock");
  if (Buffer.byteLength(sock) > 107) throw new Error(`${sock} is ${Buffer.byteLength(sock)} bytes, past what a unix socket's address holds: shorten the fixture root or the name`);
}
fs.mkdirSync(path.join(home, "places"), { recursive: true });
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([{
  id: "alpha", source: "/src/alpha", work: path.join(root, "work", "alpha"), store: path.join(root, "store", "alpha"),
  agent: "claude", check: "", plane_project: "", sync_connection: "", review_queue: false,
}]));
const listeners = [];
for (const name of [...BOXES, ...EXTRA]) {
  fs.writeFileSync(path.join(home, "places", `${name}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  fs.mkdirSync(path.join(fleet, name), { recursive: true });
  const srv = net.createServer(c => c.destroy());
  await new Promise(res => srv.listen(path.join(fleet, name, "session.sock"), res));
  listeners.push(srv);
}
const asked = path.join(fleet, ".skein", "outbox", BOXES[0]);
fs.mkdirSync(asked, { recursive: true });
fs.writeFileSync(path.join(asked, "q-00000001.json"), JSON.stringify({
  schema: 1, id: "q-00000001", kind: "question", at: new Date(Date.now() - 10 * 60000).toISOString(),
  body: { question: "Should the enclave tests run against staging or the local stub?", options: ["Staging", "Local stub"] },
}));

const { check, report } = ledger();
const door = await openDoor();
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: home,
    SKEIN_FLEET_ROOT: fleet,
    SKEIN_ATTACH_CMD: "exec cat",
    SKEIN_SHELL_CMD: "exec cat",
  },
});
const base = `http://127.0.0.1:${door.port}`;
const browser = await chromium.launch();
const json = body => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

/** `sel`'s rectangle, rounded, or null when it is not in the page. */
const rect = (page, sel) => page.evaluate(s => {
  const e = document.querySelector(s);
  if (!e) return null;
  const r = e.getBoundingClientRect();
  return { left: Math.round(r.left), right: Math.round(r.right), top: Math.round(r.top), bottom: Math.round(r.bottom),
    width: Math.round(r.width), height: Math.round(r.height) };
}, sel);
/** "yes" when a click at the centre of `sel` would land on it: on screen and uncovered. Otherwise
 *  what is wrong, in words. */
const hittable = (page, sel) => page.evaluate(s => {
  const e = document.querySelector(s);
  if (!e) return "absent";
  const r = e.getBoundingClientRect();
  if (!r.width || !r.height) return "no box";
  const x = r.left + r.width / 2, y = r.top + r.height / 2;
  if (x < 0 || y < 0 || x > innerWidth || y > innerHeight) return `off screen at ${Math.round(x)},${Math.round(y)}`;
  const at = document.elementFromPoint(x, y);
  return at && (at === e || e.contains(at)) ? "yes" : `covered by ${at ? at.id || at.className || at.tagName : "nothing"}`;
}, sel);
/** True once `f` answers truthily, asked every 100ms for up to `ms`. */
const until = async (f, ms = 8000) => {
  for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await new Promise(r => setTimeout(r, 100)); }
  return !!(await f());
};
/** How far the page itself scrolls sideways: 0 when it does not. */
const sideways = page => page.evaluate(() => Math.max(document.documentElement.scrollWidth, document.body.scrollWidth) - innerWidth);
const hitAll = async (page, sels) => {
  const bad = [];
  for (const s of sels) { const h = await hittable(page, s); if (h !== "yes") bad.push(`${s}: ${h}`); }
  if (bad.length) throw new Error(bad.join("; "));
};
/** Each of `sels` scrolled to, then hittable. Only a scroll down counts: a control that needed any
 *  container, or the page, scrolled sideways to come into view is not on screen. `scrollIntoView`
 *  scrolls an `overflow:hidden` row sideways as readily as a scroller, which no person can, so a
 *  control clipped off a row's edge read as reachable until this was asked. */
const reachAll = async (page, sels) => {
  const bad = [];
  for (const s of sels) {
    const across = await page.evaluate(sel => {
      const e = document.querySelector(sel);
      if (!e) return null;
      const before = [];
      for (let a = e.parentElement; a; a = a.parentElement) before.push([a, a.scrollLeft]);
      const x = scrollX;
      e.scrollIntoView({ block: "center", inline: "nearest" });
      const moved = before.filter(([a, l]) => a.scrollLeft !== l).map(([a]) => a.id ? `#${a.id}` : a.className || a.tagName);
      if (scrollX !== x) moved.push("the page");
      return moved;
    }, s);
    if (across === null) { bad.push(`${s}: absent`); continue; }
    if (across.length) { bad.push(`${s}: reached only by scrolling ${across.join(", ")} sideways`); continue; }
    const h = await hittable(page, s);
    if (h !== "yes") bad.push(`${s}: ${h}`);
  }
  if (bad.length) throw new Error(bad.join("; "));
};
/** Neither the page nor any of `scrollers`, the place's own scrolling containers, scrolls sideways. */
const noSideways = async (page, scrollers) => {
  const over = await sideways(page);
  const bad = over > 0 ? [`the page scrolls ${over}px sideways`] : [];
  for (const s of scrollers) {
    const o = await page.evaluate(sel => { const e = document.querySelector(sel); return e ? e.scrollWidth - e.clientWidth : null; }, s);
    if (o === null) bad.push(`${s} is not in the page`);
    else if (o > 0) bad.push(`${s} scrolls ${o}px sideways`);
  }
  if (bad.length) throw new Error(bad.join("; "));
};

/** A page on the cockpit at `w`×`h`, with every box open in a tab and the last one on screen. */
async function cockpit(w, h) {
  const page = await browser.newPage({ viewport: { width: w, height: h } });
  page.setDefaultTimeout(8000);
  page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
  await page.route("**/api/boxes/*/settings", route => {
    const name = decodeURIComponent(new URL(route.request().url()).pathname.split("/")[3]);
    route.fulfill(json({
      name, repo: "alpha", connection: "", has_tracking_override: false, own_git_name: "", own_git_email: "",
      privileged: false, exposure: "covered", own_disk: "", effective_connection: "", effective_git_name: "A Dev",
      effective_git_email: "dev@example.com", effective_disk_mb: 10240, wired: false, agent: "claude", repo_connection: "",
    }));
  });
  await page.route("**/api/sync", route => route.fulfill(json({ connections: [], ready: true })));
  // The move dialog's measurements and paired machines, so it draws in full: the plan's shape is
  // `volume::carry::MovePlan`, the peers' `next-move.mjs`'s.
  const part = (bytes, size) => ({ bytes, size });
  await page.route("**/api/repos/alpha/move-plan", route => route.fulfill(json({
    id: "alpha", boxes: BOXES.map(key => ({ key, bytes: 1288490188, size: "1.2 GB" })), boxes_total: part(3865470566, "3.6 GB"),
    shared: part(524288000, "500 MB"), memories: part(204800, "200 KB"), caches: part(2147483648, "2 GB"),
    total: part(4390000000, "4.1 GB"), total_with_caches: part(6537483648, "6.1 GB"), free: part(53687091200, "50 GB"),
    never_sent: "Never sent: tokens and logins. On the other machine the repo uses the identity you choose there.",
    not_moved: "Not moved: Docker's volumes. Move them yourself with `docker run --rm -v skein-alpha-postgres-data:/v alpine tar -c /v`.",
  })));
  const status = machine => ({ fleet_id: "f", machine, protocol: 1, arch: "aarch64", cores: 12, cores_free: 8, holds_repos: true, takes_jobs: true });
  await page.route("**/api/machine/peers", route => route.fulfill(json({
    peers: [{ fleet_id: "aa", name: "mac-studio-in-the-back-office", address: "10.0.0.2:7879", paired_at: 1, heard: { at: 1, ago: 5, status: status("mac-studio-in-the-back-office") } }],
    forgotten_by: [], fresh_for: 30, protocol: 1,
  })));
  // This machine with no name yet, so Fleet draws its longest line: the sandbox's own hostname.
  await page.route("**/api/fleet/machine", route => route.request().method() === "GET"
    ? route.fulfill(json({ name: "", hostname: "skein-next-layout-sandbox-0f3a9c" })) : route.continue());
  await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page.waitForFunction(n => document.querySelectorAll("#railbody .rbox").length + document.querySelectorAll("#railbody .rrepo.folded").length >= 1
    && Array.isArray(NX.boxes) && NX.boxes.length >= n, BOXES.length + EXTRA.length, { timeout: 15000 });
  for (const name of BOXES) await page.evaluate(n => openBox(n), name);
  await page.waitForFunction(n => document.querySelectorAll("#tabs .tab").length === n, BOXES.length);
  return page;
}
const tabs = BOXES.map(n => `#tabs .tab[data-tab="${n}"]`);
/** The box's settings, opened, with its Stop and Delete drawn. */
async function openSettings(page) {
  if (!(await page.locator("#boxset").isVisible())) await page.locator("#boxsetbtn").click();
  await page.locator("#bsstop").waitFor();
  await page.locator("#bsdel").waitFor();
}
async function closeSettings(page) {
  if (await page.locator("#boxset").isVisible()) await page.locator("#boxsetbtn").click();
}

/** The repo page, its move dialog, Fleet and Settings at `w` (SKEIN-1828): at each, no sideways
 *  scroll on the page or on the place's own scroller, and its primary controls reachable. */
/** Where `sel` is on screen, and where it sits in the repo page's own scroller. Both: a control can
 *  stay put in the page and still leave the window, when the page under it gets shorter and its
 *  scroll is pulled back. */
const placeOnPage = (page, sel) => page.evaluate(q => {
  const e = document.querySelector(q), sc = document.querySelector(".rppage");
  if (!e || !sc) return null;
  const r = e.getBoundingClientRect(), b = sc.getBoundingClientRect();
  return { x: Math.round(r.left), y: Math.round(r.top), inX: Math.round(r.left - b.left + sc.scrollLeft), inY: Math.round(r.top - b.top + sc.scrollTop) };
}, sel);
/** The repo page opened afresh with each answer it reads after its first full draw held back, then
 *  let through one at a time: Move must stay where it was first drawn, since a person may be pressing
 *  it as an answer lands. Each answer is waited for by what the page draws from it. */
async function lateAnswersAt(page, w) {
  const late = [
    ["the identities", "**/api/fleet/git-grants", () => !!document.getElementById("rpgid") || !document.getElementById("rpgidreading")],
    ["what each box has not pushed", "**/api/boxes/*/unpushed", () => !document.querySelector("#repopage .rploss.asking, #repopage [data-loss=\"asking\"]")],
  ];
  const gates = [];
  for (const [, pat] of late) {
    let open;
    const held = new Promise(r => { open = r; });
    gates.push(open);
    await page.route(pat, async route => { await held; await route.continue().catch(() => {}); });
  }
  try {
    await check(`Move stays where it was first drawn while the repo page's late answers arrive (${w})`, async () => {
      await page.evaluate(() => { RP.id = ""; openRepo("alpha"); });
      await page.locator("#rpmove").waitFor();
      // Scrolled to, as a person about to press it would have it.
      await page.evaluate(() => document.getElementById("rpmove").scrollIntoView({ block: "center" }));
      const first = await placeOnPage(page, "#rpmove");
      const moved = [];
      for (const [i, [what, , done]] of late.entries()) {
        gates[i]();
        await page.waitForFunction(done, null, { timeout: 8000 }).catch(() => {});
        await page.waitForTimeout(300);
        const now = await placeOnPage(page, "#rpmove");
        if (!now || ["x", "y", "inX", "inY"].some(k => now[k] !== first[k])) {
          moved.push(`${what} moved it from ${JSON.stringify(first)} to ${JSON.stringify(now)}`);
        }
      }
      if (moved.length) throw new Error(moved.join("; "));
    });
  } finally {
    for (const g of gates) g();
    for (const [, pat] of late) await page.unroute(pat);
  }
}
async function placesAt(page, w) {
  await lateAnswersAt(page, w);
  await page.evaluate(() => openRepo("alpha"));
  await page.locator("#rpleave").waitFor();
  await check(`the repo page does not scroll sideways, and New box, the jobs switch and Move are on screen (${w})`, async () => {
    await noSideways(page, [".rppage"]);
    await reachAll(page, ["#rpnew", "#rpleave", "#rpmove"]);
    await noSideways(page, [".rppage"]);
  });
  await page.locator("#rpmove").click();
  await page.locator("#rpmovebox #mvgoes").waitFor();
  await check(`the move dialog is inside the window, does not scroll sideways, and its primary button and Cancel are on screen (${w})`, async () => {
    const card = await rect(page, "#rpmovebox .mvcard");
    if (card.left < 0 || card.right > w) throw new Error(`the dialog runs from ${card.left} to ${card.right}`);
    await noSideways(page, ["#rpmovebox", "#rpmovebox .mvcard"]);
    await reachAll(page, ["#rpmovebox .rpcfoot .btn.primary", '#rpmovebox .rpcfoot [data-mvd="close"]']);
    await noSideways(page, ["#rpmovebox", "#rpmovebox .mvcard"]);
  });
  await page.locator('#rpmovebox .rpcfoot [data-mvd="close"]').click();
  await page.locator("#rpmovebox").waitFor({ state: "detached" });

  await page.evaluate(() => go("fleet"));
  await page.locator('#fleetmachine [data-machine="edit"]').waitFor();
  await check(`Fleet does not scroll sideways, and its order switch and Name it are on screen (${w})`, async () => {
    // The server's own loops, and one more whose words are as long as any could be and one of them
    // does not break, kept in every list the stream sends: the Fleet page must wrap them.
    await page.evaluate(() => {
      const long = { name: "long-words", keeps: `${"unbroken".repeat(30)} and a sentence after it`,
        last: "failed", failures: 2, error: "the pass said nothing useful ".repeat(8),
        last_ended: new Date().toISOString(), why: "a clock of its own, ".repeat(12) };
      const take = takeReconcilers;
      takeReconcilers = list => take([...(list || []).filter(r => r.name !== long.name), long]);
      takeReconcilers(NX.reconcilers);
    });
    await page.locator('#fleetlist [data-reconciler="long-words"] [data-why]').waitFor();
    await noSideways(page, ["#fleetlist"]);
    await reachAll(page, ['#fleetby [data-by="state"]', '#fleetby [data-by="repo"]', '#fleetmachine [data-machine="edit"]']);
    await noSideways(page, ["#fleetlist"]);
  });

  await page.evaluate(() => go("settings"));
  await page.locator("#costrefresh").waitFor();
  await check(`Settings does not scroll sideways, and its pages and Cost's Refresh and period are on screen (${w})`, async () => {
    await noSideways(page, [".setpage", "#cost"]);
    await reachAll(page, ['.setnav [data-setting="cost"]', '.setnav [data-setting="identities"]', "#costrefresh", "#costkind button"]);
    await noSideways(page, [".setpage", "#cost"]);
  });
}

try {
  // ---------- a phone: 390 ----------
  console.log("\nat 390px");
  {
    const page = await cockpit(390, 844);
    await check("the rail is above the work area, the full width, with Inbox, Fleet and Settings on screen", async () => {
      const rail = await rect(page, "#rail"), main = await rect(page, "#main");
      if (rail.width !== 390 || main.width !== 390) throw new Error(`the rail is ${rail.width}px wide and the work area ${main.width}px`);
      if (main.top < rail.bottom) throw new Error(`the work area starts at ${main.top}, inside the rail (ends ${rail.bottom})`);
      await hitAll(page, ["#nav-inbox", "#nav-fleet"]);
      await page.locator("#nav-settings").scrollIntoViewIfNeeded();
      await hitAll(page, ["#nav-settings"]);
    });
    await check("every open box's tab is on screen, a full row tall, inside the window", async () => {
      await page.locator("#tabs").scrollIntoViewIfNeeded();
      await hitAll(page, [...tabs, ...tabs.map(t => `${t} .tx`), "#tabs .tabadd"]);
      for (const t of tabs) {
        const r = await rect(page, t);
        if (r.height < 28) throw new Error(`${t} is ${r.height}px tall`);
        if (r.left < 0 || r.right > 390) throw new Error(`${t} runs from ${r.left} to ${r.right}`);
      }
    });
    await check("on a box, the page does not scroll sideways", async () => {
      const over = await sideways(page);
      if (over > 0) throw new Error(`the page scrolls ${over}px sideways`);
    });
    await check("the box's header has Restart and Settings on screen", async () => {
      await page.locator("#boxhead").scrollIntoViewIfNeeded();
      await hitAll(page, ["#boxrestartbtn", "#boxsetbtn"]);
    });
    await check("its settings open over the box inside the window, with Stop and Delete reachable, and no sideways scroll", async () => {
      await openSettings(page);
      const set = await rect(page, "#boxset");
      if (set.left < 0 || set.right > 390) throw new Error(`the settings run from ${set.left} to ${set.right}`);
      for (const s of ["#bsstop", "#bsdel"]) {
        await page.locator(s).scrollIntoViewIfNeeded();
        await hitAll(page, [s]);
      }
      const over = await sideways(page);
      if (over > 0) throw new Error(`the page scrolls ${over}px sideways`);
      await closeSettings(page);
    });
    await page.evaluate(() => go("inbox"));
    await check("on the Inbox, the page does not scroll sideways and the item is not beside the list", async () => {
      await page.locator("#inboxlist .qrow").first().waitFor();
      if (await page.locator("#inboxdetail").isVisible()) throw new Error("the item is drawn beside a phone-wide list");
      const over = await sideways(page);
      if (over > 0) throw new Error(`the page scrolls ${over}px sideways`);
    });
    await check("an Inbox item opens as a panel over the list, inside the window, its answers on screen", async () => {
      await page.locator("#inboxlist .qrow").first().click();
      await page.locator("#inboxdetail .opt").first().waitFor();
      const how = await page.evaluate(() => getComputedStyle(document.getElementById("inboxdetail")).position);
      if (how !== "absolute") throw new Error(`the item is ${how}, not over the list`);
      const d = await rect(page, "#inboxdetail");
      if (d.left < 0 || d.right > 390) throw new Error(`the panel runs from ${d.left} to ${d.right}`);
      await page.locator("#inboxdetail .opt").first().scrollIntoViewIfNeeded();
      await hitAll(page, ["#inboxdetail .opt"]);
      const over = await sideways(page);
      if (over > 0) throw new Error(`the page scrolls ${over}px sideways with the panel open`);
      await page.keyboard.press("Escape");
      await page.locator("#inboxdetail").waitFor({ state: "hidden" });
    });
    await placesAt(page, 390);
    await check("the page raised no errors at 390", () => {
      page.seen.sayBlips();
      if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
    });
    await page.close();
  }

  // ---------- a narrow window: 820 (screen 16, SKEIN-1985) ----------
  console.log("\nat 820px");
  {
    const page = await cockpit(820, 900);
    for (const name of EXTRA) await page.evaluate(n => openBox(n), name);
    const open = [...BOXES, ...EXTRA];
    await page.waitForFunction(n => document.querySelectorAll("#tabs .tab").length === n, open.length);
    // What would make it fail: the 721-900px media query not hiding the rail or not showing the
    // strip, the strip not 52px, or it drawing every box rather than one dot per open box.
    await check("the rail folds to a 52px strip: the Inbox's count, Fleet, Memory, a dot per open box, three gauges and Settings", async () => {
      if (await page.locator("#rail").isVisible()) throw new Error("the full rail is still drawn");
      const strip = await rect(page, "#railstrip"), main = await rect(page, "#main");
      if (strip.width !== 52 || strip.left !== 0 || main.left !== 52 || main.right !== 820) {
        throw new Error(`strip ${JSON.stringify(strip)}, work area ${JSON.stringify(main)}`);
      }
      // The question and the fixture's failed set-up checks: whatever the full rail would count.
      const counts = () => page.evaluate(() => [document.querySelector('#railstrip [data-strip-place="inbox"] .scount')?.textContent || "",
        String(ibItems().length)]);
      if (!(await until(async () => { const [strip, inbox] = await counts(); return strip === inbox && strip !== "0"; }))) {
        throw new Error(`the strip's count and the Inbox's: ${JSON.stringify(await counts())}`);
      }
      const dots = await page.locator("#railstrip [data-strip-box]").evaluateAll(els => els.map(e => e.dataset.stripBox));
      if (JSON.stringify(dots) !== JSON.stringify(open)) throw new Error(`the dots are ${JSON.stringify(dots)}`);
      // The strip shows the gauges the rail does: the high ones, or all of them once asked for.
      await page.evaluate(() => { NX.gaugesAll = true; renderGauges(); renderRail(); });
      const gauges = await page.locator("#railstrip .sgauge").allInnerTexts();
      if (gauges.length !== 3 || !gauges.every(g => /^(\d{1,3}%|–)$/.test(g))) throw new Error(`the gauges read ${JSON.stringify(gauges)}`);
      await hitAll(page, ['#railstrip [data-strip-place="inbox"]', '#railstrip [data-strip-place="fleet"]', '#railstrip [data-strip-place="memories"]', '#railstrip [data-strip-place="settings"]',
        ...open.map(n => `#railstrip [data-strip-box="${n}"]`)]);
    });
    // What would make it fail: the strip's buttons not wired to the places and boxes they stand for.
    await check("the strip's dots open their box, and its Inbox opens the Inbox", async () => {
      await page.locator(`#railstrip [data-strip-box="${BOXES[0]}"]`).click();
      if (!(await until(() => page.evaluate(n => NX.place === "box" && NX.box === n, BOXES[0])))) throw new Error("the dot did not open its box");
      await page.locator('#railstrip [data-strip-place="inbox"]').click();
      if (!(await until(() => page.evaluate(() => NX.place === "inbox")))) throw new Error("the strip's Inbox did not open the Inbox");
      await page.evaluate(n => go("box", n), EXTRA[EXTRA.length - 1]);
    });
    // What would make it fail: the strip left to wrap, "+N" not added or miscounted, or the open tab
    // hidden behind it because it came last.
    await check("the tab strip is one row of what fits, the open box among it, and +N for the rest", async () => {
      const last = `#tabs .tab[data-tab="${EXTRA[EXTRA.length - 1]}"]`;
      if (!(await until(async () => (await hittable(page, last)) === "yes"))) throw new Error(`the open box's tab: ${await hittable(page, last)}`);
      const strip = await rect(page, "#tabs");
      if (strip.height > 40) throw new Error(`the strip is ${strip.height}px tall: it wrapped`);
      const shown = await page.locator("#tabs .tab:not([hidden])").evaluateAll(els => els.map(e => e.dataset.tab));
      const more = await page.locator("#tabmore").innerText().catch(() => "");
      if (shown.length >= open.length || more !== `+${open.length - shown.length}`) throw new Error(`shown ${JSON.stringify(shown)}, more "${more}"`);
      await hitAll(page, ["#tabmore", "#tabs .tabadd", ...shown.map(n => `#tabs .tab[data-tab="${n}"]`)]);
      if ((await sideways(page)) > 0) throw new Error("the page scrolls sideways");
    });
    // What would make it fail: "+N" not wired to anything that reaches the hidden boxes.
    await check("+N opens the palette, which reaches the boxes it stands for", async () => {
      await page.locator("#tabmore").click();
      if (!(await until(() => page.locator("#pal.open").isVisible()))) throw new Error("the palette did not open");
      await page.keyboard.press("Escape");
    });
    await check("the page raised no errors at 820", () => {
      page.seen.sayBlips();
      if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
    });
    await page.close();
  }

  // ---------- a laptop and a desktop: 1280, 1600 ----------
  for (const [w, h] of [[1280, 800], [1600, 1000]]) {
    console.log(`\nat ${w}px`);
    const page = await cockpit(w, h);
    // Every box here reads as running, the long-named one too (SKEIN-2010): its rail line once
    // widened the rail to 355px at 1280, which narrowed the work area until the strip wrapped.
    await check(`every box reads as running (${w})`, async () => {
      const states = await page.evaluate(n => n.map(b => [b, (NX.boxes.find(x => x.name === b) || {}).state]), BOXES);
      if (states.some(([, s]) => !s || s === "stale" || s === "unknown")) throw new Error(`the boxes read ${JSON.stringify(states)}`);
    });
    await check(`the rail keeps its 236px, the long name cut short with an ellipsis and whole in its title (${w})`, async () => {
      const rail = await rect(page, "#rail");
      if (rail.width !== 236) throw new Error(`the rail is ${rail.width}px wide`);
      const row = `#railbody .rbox[data-box="${BOXES[1]}"]`;
      const cut = await page.evaluate(sel => {
        const bn = document.querySelector(`${sel} .bn`);
        return bn && { cut: bn.scrollWidth > bn.clientWidth, ellipsis: getComputedStyle(bn).textOverflow, title: bn.closest(".rbox").title };
      }, row);
      if (!cut || !cut.cut || cut.ellipsis !== "ellipsis") throw new Error(`its name in the rail: ${JSON.stringify(cut)}`);
      if (!cut.title.startsWith(BOXES[1])) throw new Error(`its title is ${JSON.stringify(cut.title)}`);
      await hitAll(page, [row]);
    });
    await check(`the rail is beside the work area, and the tab strip is one row with every tab on screen (${w})`, async () => {
      const rail = await rect(page, "#rail"), main = await rect(page, "#main"), strip = await rect(page, "#tabs");
      if (rail.right !== main.left || main.right !== w) throw new Error(`rail ${JSON.stringify(rail)}, work area ${JSON.stringify(main)}`);
      if (strip.height > 40) throw new Error(`the strip is ${strip.height}px tall: it wrapped`);
      await hitAll(page, [...tabs, ...tabs.map(t => `${t} .tx`), "#tabs .tabadd"]);
    });
    await check(`a box's header has Attach, Restart and Settings on screen, in one row (${w})`, async () => {
      await hitAll(page, ["#boxattachbtn", "#boxrestartbtn", "#boxsetbtn"]);
      const tops = await Promise.all(["#boxattachbtn", "#boxrestartbtn", "#boxsetbtn"].map(async s => (await rect(page, s)).top));
      if (new Set(tops).size !== 1) throw new Error(`the buttons' tops are ${tops}`);
    });
    await check(`its settings have Stop and Delete on screen without a scroll, beside the box (${w})`, async () => {
      await openSettings(page);
      await hitAll(page, ["#bsstop", "#bsdel", "#boxrestartbtn"]);
      const set = await rect(page, "#boxset"), panes = await rect(page, ".bpanes");
      if (set.left < panes.right) throw new Error(`the settings (${set.left}) cover the box (to ${panes.right})`);
      await closeSettings(page);
    });
    await check(`the page does not scroll either way (${w})`, async () => {
      const r = await page.evaluate(() => [document.documentElement.scrollWidth - innerWidth, document.documentElement.scrollHeight - innerHeight]);
      if (r[0] > 0 || r[1] > 0) throw new Error(`it scrolls ${r[0]}px sideways and ${r[1]}px down`);
    });
    await page.evaluate(() => go("inbox"));
    await check(`the Inbox item is beside the list, not over it (${w})`, async () => {
      await page.locator("#inboxdetail .opt").first().waitFor();
      const how = await page.evaluate(() => getComputedStyle(document.getElementById("inboxdetail")).position);
      if (how === "absolute") throw new Error("the item is a panel over the list in a wide window");
      const list = await rect(page, ".ilist"), d = await rect(page, "#inboxdetail");
      if (d.left < list.right) throw new Error(`the item (${d.left}) overlaps the list (to ${list.right})`);
      await hitAll(page, ["#inboxlist .qrow", "#inboxdetail .opt"]);
    });
    if (w === 1280) await placesAt(page, w);
    await check(`the page raised no errors at ${w}`, () => {
      page.seen.sayBlips();
      if (page.seen.errors.length) throw new Error(page.seen.errors.slice(0, 5).join(" | "));
    });
    await page.close();
  }
} catch (e) {
  await check("the suite ran to the end", () => { throw e; });
}

const failed = report({ log });
if (failed.length) console.log(`fixture kept for inspection: ${root}`);
await closeBrowser(browser);
for (const srv of listeners) srv.close();
const leftRunning = stopThenRemove([root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

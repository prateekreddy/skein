// Does /next cover the last thing a terminal said — and does a terminal whose connection dropped
// come back by itself?
//
// The first half is SKEIN-672, carried from the current cockpit. A command behind a terminal that
// cannot start prints the shell's `sh: 1: skein: not found` on the PTY and exits 127, and one moment
// later `ws.onclose` marks the pane `.dead`. The old stylesheet then dropped a `position:absolute;
// inset:0` card over the whole pane, so the reader was left with "session not connected" over the
// one line explaining why. The server tells the two closes apart (`CLOSE_NOTHING_TO_RECONNECT`,
// 4001, for a command that ran to completion or a refusal; any other code is the connection gone),
// and the page covers only the second.
//
// The second half is SKEIN-1730 (docs/designs/cockpit-swap.md Q2): a dropped terminal is no longer
// left waiting for a click. Its card says it is reconnecting and when the next try goes, offers no
// button while it is trying, and the pane comes back by itself once skein is there again. A command
// that finished is NOT tried again: there is nothing to reconnect to.
//
// **What is asserted is what a person can see, not what the DOM holds.** The card is always in the
// DOM; `document.elementFromPoint` says which element the reader's eye lands on at the pixels the
// error is drawn on, and the terminal's own buffer supplies what is written there.
//
// # The two terminals
//
// One server, two placed boxes, and `$SKEIN_ATTACH_CMD` switching on the box's name: one prints an
// error and exits 127, the other prints a line and sleeps. /next only ever attaches (it has no
// launch), so the old suite's check that skein recorded a launch which never ran went with the old
// page. The connection under the sleeping one is dropped for real, by killing the server, which is
// the only way to produce the 1006 a browser reports for a socket that simply died; a second server
// is then started on the same port, as a restarted skein would be.
//
// # How each check was made to fail
//
// Each broken alone in cockpit/src/reconnect.mjs or src/web/next/next.css, the page and server
// rebuilt, the suite run; the checks named went red:
//
// - `termAfterClose` returning "drop" for every code: "the pane a finished command leaves is not
//   covered", "the server said the command is over", "a finished command is not tried again" and
//   "and the finished command beside it is still uncovered and still alone".
// - `termNext("child-ended")` given the backoff: "a finished command is not tried again" and the
//   last check.
// - `termNext("drop")` given no backoff: "the dropped pane comes back by itself, with no click" and
//   "the card says it is reconnecting and when".
// - the card's `z-index` taken out of src/web/next/next.css: "a connection that dropped is covered
//   by the card", at the middle of the pane. This one was found rather than planted: /next's card
//   had no z-index, so xterm, appended after it, was drawn over it and the card never showed.
//
//   node tests/ui/panecover.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { ledger, seeing, settler } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const ENDS = "panecover-ends";
const LIVES = "panecover-lives";
const FLEET = "skein-panecover-fleet";

// See the note in smoke.mjs: written by the fixture rather than read back after startup, so no test
// races the server minting one.
const API_TOKEN = "t".repeat(64);

// `>&2` because that is where a shell writes `not found`, and on a PTY both descriptors are the same
// terminal — so this arrives exactly as the real one does.
const SAID_BY_THE_SHELL = "sh: 1: skein: not found";
const SAID_BY_THE_ATTACH = "attached to the box";

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "skein-panecover-ui");
  const home = path.join(root, "home");
  fs.mkdirSync(path.join(home, "places"), { recursive: true });
  fs.mkdirSync(path.join(root, "fleet"), { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
  // Placed, so `absent_box_reason` lets the attach through (an unplaced box is refused `wait-box`,
  // which is recovery.mjs's subject). Unstamped, so `ensure_box_session` leaves a LIVE session alone
  // ("unprovable") — and ENDS is given one below, because without it `ensure_box_session` fails
  // ("no checkout") and an attach that then exits non-zero is a session that could not be restored,
  // closed as `not-restored` and retried (SKEIN-1821), not the finished command this suite is about.
  for (const name of [ENDS, LIVES]) {
    fs.writeFileSync(path.join(home, "places", `${name}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  }
  // The stand-in for sbx: the terminal route asks the fleet for the box's directory on its way past,
  // and without a stub on `$PATH` that question reaches whatever `sbx` this machine has.
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  const sbx = path.join(bin, "sbx");
  writeExecutable(sbx, "#!/usr/bin/env bash\ncase \"$1\" in\n  ls) echo '[]'; exit 0 ;;\nesac\nexit 0\n");
  return { root, home, bin, sbx };
}

// One attach that ends and one that does not, chosen by the box's name, which `terminal_session`
// substitutes shell-quoted for `{name}`.
const ATTACH_CMD =
  `case {name} in ` +
  `(${ENDS}) printf '${SAID_BY_THE_SHELL}\\r\\n' >&2; exit 127 ;; ` +
  `(*) printf '${SAID_BY_THE_ATTACH}\\r\\n'; exec sleep 300 ;; ` +
  `esac`;

const { check, results, report } = ledger();

const fx = makeFixture();
const env = {
  SKEIN_HOME: fx.home,
  SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
  SKEIN_REGISTRY: path.join(fx.root, "sandboxes.json"),
  SKEIN_LS_CMD: `${fx.sbx} ls --json`,
  SKEIN_ATTACH_CMD: ATTACH_CMD,
  PATH: `${fx.bin}:${process.env.PATH}`,
};
const door = await openDoor();
const port = door.port;
// ENDS's session, as far as skein can tell: something answering on its socket (`box_sock`), which is
// all `fleet_liveness` and `box_progress` ask of an unanchored box.
fs.mkdirSync(path.join(fx.root, "fleet", ENDS), { recursive: true });
const session = net.createServer(c => c.destroy());
await new Promise((ok, fail) => session.listen(path.join(fx.root, "fleet", ENDS, "session.sock"), ok).on("error", fail));
const first = await startServer({ door, token: API_TOKEN, env });
let second = null;

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
const mustSee = seeing(page);
const settle = settler(page, 500);
page.setDefaultTimeout(5000);
const noise = [];
page.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));
page.on("response", r => { if (r.status() >= 500) noise.push(`[${r.status()}] ${r.url()}`); });
// Every terminal socket the page opens, by box: "tried again" is a connection, not a page counter.
const sockets = { [ENDS]: 0, [LIVES]: 0 };
page.on("websocket", w => {
  for (const name of Object.keys(sockets)) if (w.url().includes(`/${name}/terminal`)) sockets[name]++;
});

await page.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await page.waitForFunction(() => typeof openBox === "function" && typeof terms !== "undefined");
// Every click anywhere on the page, counted in the capture phase: "with no click" is a claim about
// the page, and a suite that merely refrains from clicking asserts something about itself.
await page.evaluate(() => {
  window.__clicks = 0;
  document.addEventListener("click", () => { window.__clicks++; }, true);
  document.addEventListener("pointerdown", () => { window.__clicks++; }, true);
});

/** What the reader of this box's Agent terminal has in front of them. */
const probe = box => page.evaluate(b => {
  const s = terms.get(b);
  if (!s) return { missing: true };
  const r = s.host.getBoundingClientRect();
  const disco = s.host.querySelector(".disco");
  const box2 = disco ? disco.getBoundingClientRect() : null;
  const at = (x, y) => {
    const el = document.elementFromPoint(x, y);
    if (!el) return "nothing";
    return el.closest(".disco") ? "the reconnect card" : `${el.tagName.toLowerCase()}.${el.className || "-"}`;
  };
  const buf = s.term.buffer.active;
  const lines = [];
  for (let i = 0; i < buf.length; i++) lines.push(buf.getLine(i)?.translateToString(true) ?? "");
  return {
    dead: !!s.dead,
    ended: !!s.ended,
    after: s.after || "",
    live: !s.dead && s.ws.readyState === 1,
    onTopOfTheFirstLine: at(r.left + 20, r.top + 12),
    onTopOfTheMiddle: at(r.left + r.width / 2, r.top + r.height / 2),
    display: disco ? getComputedStyle(disco).display : "no card in the pane at all",
    area: box2 ? Math.round(box2.width * box2.height) : 0,
    card: disco ? [...disco.querySelectorAll(".t, .b")].map(e => e.textContent.trim()).join(" ") : "",
    button: !!disco?.querySelector(".disco-go"),
    headLine: document.getElementById("boxtermsaid")?.textContent || "",
    said: lines.join("\n").replace(/\n+/g, "\n").trim(),
    clicks: window.__clicks,
  };
}, box);

const until = (fn, arg, timeout = 15000) => page.waitForFunction(fn, arg, { timeout });
const dead = box => until(b => !!terms.get(b)?.dead, box);
const says = (box, what, timeout = 15000) => until(([b, w]) => {
  const s = terms.get(b);
  if (!s) return false;
  const buf = s.term.buffer.active;
  for (let i = 0; i < buf.length; i++) if ((buf.getLine(i)?.translateToString(true) ?? "").includes(w)) return true;
  return false;
}, [box, what], timeout);

try {
  // ---------- a command that ran to completion ----------
  console.log("\nan attach whose command fails");
  await page.evaluate(b => openBox(b), ENDS);
  await dead(ENDS);
  await settle();
  const ended = await probe(ENDS);

  await check("the shell's own error is still in the pane after the command ends", () => {
    if (!ended.said.includes(SAID_BY_THE_SHELL)) throw new Error(`the terminal holds ${JSON.stringify(ended.said.slice(0, 200))}`);
  });

  // THE defect. Not "the card is absent from the DOM" — it is in the DOM either way — but "nothing
  // is drawn between the reader and the line that explains the failure".
  await check("the pane a finished command leaves is not covered", () => {
    if (ended.onTopOfTheFirstLine === "the reconnect card" || ended.onTopOfTheMiddle === "the reconnect card") {
      throw new Error(`the error is behind the card ("${ended.card}") — first line: ${ended.onTopOfTheFirstLine}, middle: ${ended.onTopOfTheMiddle}`);
    }
    if (ended.display !== "none" || ended.area !== 0) throw new Error(`the card is laid out over the pane: display ${ended.display}, ${ended.area}px²`);
  });

  await check("the server said the command is over, and the page read that and nothing else", () => {
    if (!ended.dead) throw new Error("the terminal is not marked closed at all");
    if (ended.after !== "child-ended") throw new Error(`the page read the close as ${JSON.stringify(ended.after)}`);
  });

  // The first automatic try of anything goes at 3s; wait past it and count the sockets.
  const quietUntil = await page.evaluate(() => Date.now() + 4500);
  await until(t => Date.now() > t, quietUntil, 10000);
  const stillEnded = await probe(ENDS);
  await check("a finished command is not tried again, and the page asks nothing of the reader", () => {
    if (sockets[ENDS] !== 1) throw new Error(`${sockets[ENDS]} terminal sockets went to ${ENDS}, not 1`);
    if (stillEnded.headLine) throw new Error(`the header says "${stillEnded.headLine}"`);
    if (stillEnded.button) throw new Error("the pane offers a Try again");
  });

  // ---------- an attach whose connection drops ----------
  console.log("\nan attach whose connection drops");
  await page.evaluate(b => openBox(b), LIVES);
  await says(LIVES, SAID_BY_THE_ATTACH);
  await settle();
  const alive = await probe(LIVES);

  // The control on the checks either side: a pane nobody has closed must be clear, or "nothing is
  // covering it" is a sentence about a page that never covers anything.
  await check("a live terminal is not covered either", () => {
    if (alive.dead) throw new Error("the terminal closed before the connection was cut");
    if (alive.display !== "none") throw new Error(`the card is up on a live terminal: display ${alive.display}`);
  });

  await check("no page errors and no 5xx while the terminals were opened", () => {
    if (noise.length) throw new Error(noise.slice(0, 5).join(" | "));
  });

  // A connection that really went away: the server killed under a child still running.
  first.srv.kill("SIGKILL");
  await dead(LIVES);
  await settle();
  const dropped = await probe(LIVES);

  await check("a connection that dropped is covered by the card", () => {
    if (dropped.ended) throw new Error(`a dropped connection was read as ${JSON.stringify(dropped.after)}`);
    if (dropped.display !== "flex") throw new Error(`the card is not displayed: ${dropped.display}`);
    if (dropped.area <= 0) throw new Error("the card has no box, so nothing is on screen");
    if (dropped.onTopOfTheMiddle !== "the reconnect card") throw new Error(`the middle of the pane is ${dropped.onTopOfTheMiddle}, not the card`);
  });

  await check("the card says it is reconnecting and when, and asks for nothing", async () => {
    await mustSee(".thost.on.dead:not(.ended) .disco", "the card on the dropped terminal");
    if (!/^terminal not connected Reconnecting by itself: next try in [1-3]s \(1 of 5\)\.$/.test(dropped.card)) {
      throw new Error(`the card reads "${dropped.card}"`);
    }
    if (dropped.button) throw new Error("a card that reconnects by itself also offers a button");
  });

  // skein comes back where the page expects it, as a restarted server would.
  second = await startServer({ door: await openDoor(port), token: API_TOKEN, env });
  let back = true;
  try {
    await until(b => { const s = terms.get(b); return !!s && !s.dead && s.ws.readyState === 1; }, LIVES, 30000);
  } catch { back = false; }
  await check("the dropped pane comes back by itself, with no click", async () => {
    if (!back) {
      const now = await probe(LIVES);
      throw new Error(`the terminal is still closed: ${JSON.stringify({ card: now.card, after: now.after, sockets: sockets[LIVES] })}`);
    }
    await says(LIVES, "── reconnected ──");
    const now = await probe(LIVES);
    if (now.clicks !== 0) throw new Error(`${now.clicks} clicks landed on the page`);
    if (now.display !== "none") throw new Error(`the card is still up on a live terminal: ${now.display}`);
  });

  // Both are open at once: come back to the finished command after the drop and its error is still
  // uncovered and still untried.
  await page.evaluate(b => go("box", b), ENDS);
  await settle();
  const later = await probe(ENDS);
  await check("and the finished command beside it is still uncovered and still alone", () => {
    if (later.display !== "none") throw new Error(`the card came up after the other pane dropped: ${later.display}`);
    if (!later.said.includes(SAID_BY_THE_SHELL)) throw new Error("the error left the pane");
    if (sockets[ENDS] !== 1) throw new Error(`${sockets[ENDS]} sockets went to ${ENDS}`);
  });
} catch (e) {
  // A suite that could not run is a failure, not a silence.
  await check("the panecover suite could run at all", () => { throw e; });
}

// ---------- report ----------
const shot = path.join(fx.root, "failure.png");
if (results.some(([ok]) => !ok)) await page.screenshot({ path: shot, fullPage: false });
const failed = report({ log: () => `${first.log()}\n---- the server started after the drop ----\n${second ? second.log() : "(never started)"}` });
if (failed.length) console.log(`screenshot: ${shot}\nfixture kept for inspection: ${fx.root}`);
await browser.close();
await new Promise(done => session.close(done));
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
if (!failed.length && process.env.SKEIN_KEEP) console.log(`fixture kept (SKEIN_KEEP): ${fx.root}`);
process.exit(failed.length || leftRunning.length ? 1 : 0);

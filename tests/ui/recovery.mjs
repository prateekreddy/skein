// When skein refuses a terminal on /next, can the person get out — without being told to press
// anything?
//
// Carried from the current cockpit to /next by SKEIN-1730. What did not come with it is the strip
// under a pane that is waiting for a slot or for its box (the owner's
// answer): the server's own sentence in the terminal says it reopens on its
// own, and the pane then does. So the two checks that read that strip ("a pane that is watching says
// what for, and offers no button", and the box refusal's "waiting for the box") are now "and the
// page adds nothing to it": no line, no button. skein's own failure (`retry`) is said in the box's
// header instead of a strip under the pane, in the same words.
//
// Three refusals, three different answers, and the point of this suite is that they are different
// (SKEIN-702). `terminal_session`, `login_session` and `pump_pty` used to write a sentence and
// RETURN, which drops the socket with no close code: the browser read 1006, decided the connection
// had gone away, and laid the 82%-opaque reconnect card over the one line that said why. So the
// person was shown "session not connected · click to reconnect" over "too many terminals open —
// close one and retry", and offered a reconnect to something that had never started.
//
// They now close with `CLOSE_NOTHING_TO_RECONNECT` (4001) and a reason whose first word says what
// the pane should do next:
//
//   - `wait-pty` — the server is the thing that releases a PTY permit, so it says so on the board's
//     stream (`Tick::PtyFreed`) and the pane reconnects itself. **No click.**
//   - `wait-box` — a box arriving is already a transition the board carries, so the pane waits for
//     that and reconnects itself. No click.
//   - `retry` — `pump_pty`'s own four failures in a box terminal (SKEIN-883). Nothing names the moment
//     they clear, so the pane tries again at 3s, 10s, 30s, 60s and 120s and then offers the button.
//     The login modal keeps `no-watch` for the same four, and the button.
//   - `not-restored` — `ensure_box_session` could not bring the box's session back and the attach
//     tried anyway failed (SKEIN-1821). It used to close as `child-ended`, which offers nothing, so a
//     reload was the only retry. Each try starts the session again, so it is tried on `retry`'s
//     backoff; a pane whose cause is fixed meanwhile comes back with no click.
//
// # What is asserted, and why it is pixels
//
// The defect was a sentence in the DOM under an opaque card, so the DOM is not the witness.
// `document.elementFromPoint` is, over **every written row of the terminal** rather than only the
// first — the two refusals it reads occupy two and six rows of the pane, and a cover that started
// below the first row would be the same defect one line down. `panecover.mjs` established the
// technique; this widens it to the whole of what was written. Measured, not assumed: with the close
// code taken away, this reports "2 of 2 written rows are behind something" and "6 of 6".
//
// # How each check is made to fail
//
// Named before it was written, then done, then restored from a copy checked with `md5sum`:
//
//   - "the pane comes back on its own when a terminal closes" — delete the `skein::stream::pty_freed()`
//     call in `PtySlot::drop` (src/bin/skein-server/terminal.rs). The slot still frees; nothing says so; the
//     pane waits for ever and this times out. (Done against the old page; not re-run on /next.)
//   - "the refusal is uncovered, every line of it" — send an ordinary close instead of 4001 from
//     `refuse`, so the page takes the dropped-connection branch and the card goes back up. (Done
//     against the old page; not re-run on /next.)
//   - "the pane comes back on its own…" and "the recovered pane is a working terminal…" — the
//     `pty-freed` listener in src/web/next/boot.js removed (SKEIN-1730, on /next).
//   - "a pane that is waiting adds nothing to the terminal's sentence" and the box refusal's "and
//     that refusal is uncovered too" — `termNext` answering `offer: true` for both waits
//     (cockpit/src/reconnect.mjs), so a waiting pane grows a line and a button.
//   - "the box arriving brings its pane back" — the `termsWaiting("wait-box")` call dropped from
//     `loadBoxes` (src/web/next/boot.js).
//
//   node tests/ui/recovery.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { ledger, settler } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

// The sandbox every placement in this fixture names, and the one the config declares. They have to
// be the same string or `place::placed_boxes` filters the record out and the box never reaches the
// board — which is the condition the `wait-box` half of this suite recovers on.
const FLEET = "skein-recovery-fleet";

// The box whose terminal is refused for the PTY cap, and the box that does not exist yet.
const CAPPED = "recovery-capped";
const GHOST = "recovery-ghost";
// The box the 24 holder sockets are opened against. One name, twenty-four sockets: the cap is on
// the server and counts sockets, not boxes.
const HOLDER = "recovery-holder";

const API_TOKEN = "r".repeat(64);

// `PTY_MAX` in src/bin/skein-server/terminal.rs. Spelled here rather than read from the thing under test —
// a constant taken out of the code cannot check the code — and asserted below by the fact that the
// (PTY_MAX + 1)th terminal is the one that is refused.
const PTY_MAX = 24;

// What the holders and the recovered attach run. The holders must outlive the suite's own timeouts;
// the attach must say something a reader can see, so "did it come back" is a sentence rather than
// an inference about a socket.
const HOLDING = "held by the recovery fixture";
const HOLD_CMD = `printf '${HOLDING}'; exec sleep 300`;
const ATTACHED = "attached by the recovery fixture";

// SKEIN-1821's boxes. Each is placed with no checkout, so `ensure_box_session` starts it, and the
// start is refused, as uncovered, because this fixture registers no repo; it does so for every placed
// box in this fixture. What differs is how the attach that follows ends: it is `$SKEIN_ATTACH_CMD`'s,
// so it is tried although the record is unstamped (SKEIN-2006). UNRESTORED's fails, printing its
// failure the way `tmux attach` does, until FIXED (a file the suite writes, standing for the person
// fixing the cause) exists; it then attaches.
// FINISHED's exits 0: an attach that had a session to enter after all, ending the ordinary way.
const UNRESTORED = "recovery-unrestored";
const SPENT = "recovery-unrestored-spent";
const FINISHED = "recovery-finished";
const NO_SESSION = "no sessions (from the recovery fixture)";

// SKEIN-2006's box: placed before skein checked anchors, in a fleet it has since been moved out of,
// so it has no checkout, no session and no directory under the fleet root, and its record has no
// `generation` and no `ns_start`. Unlike every other box here its name matches a registered repo,
// MOVED_REPO, whose remote does not exist, so the start opening it makes runs until its clone, and
// fails there.
const MOVED = "moved-box";
const MOVED_REPO = "moved";
// SKEIN-2011's box, in the shape of the owner's: a placement stamped with an anchor in an earlier
// boot (`generation` another boot's id, `ns_start` set), no session and no directory under the fleet
// root. Its liveness cannot be read, so the board says `unknown`, and Stop and Restart are disabled.
const EARLIER = "earlier-boot-box";

const { check, results, report } = ledger();

// **A terminal wraps, and a check that greps for a sentence must not fail on where the wrap fell.**
// These refusals are several lines of prose in a pane whose width the suite does not choose,
// so "close another terminal" arrives split across two buffer rows. xterm records which rows are
// continuations, so the wrap can be undone exactly rather than guessed at by joining everything.
const UNWRAP = () => {
  window.__unwrapped = buf => {
    const out = [];
    for (let i = 0; i < buf.length; i++) {
      const line = buf.getLine(i);
      const text = line?.translateToString(true) ?? "";
      if (line?.isWrapped && out.length) out[out.length - 1] += text;
      else out.push(text);
    }
    return out.map(l => l.replace(/\s+$/, "")).filter(l => l.trim()).join("\n");
  };
};


/** Everything under one fixture directory the caller has already made.
 *
 * **The `freshFixture` call is at the call site with a double-quoted literal in it, deliberately.**
 * `tests/ui/harness/leaks.mjs` derives the names it hunts for by reading `freshFixture(…, "…")` out
 * of these files, and it can only read a literal — a name built from a template would leave both of
 * this suite's fixtures invisible to the leak check, which is SKEIN-647's failure exactly. */
function makeFixture(root) {
  const home = path.join(root, "home");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(path.join(root, "fleet"), { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  // An empty directory: the second server below runs with it as the whole of its `$PATH`, so that
  // `$PATH` resolves nothing at all.
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  return { root, home, bin };
}

/** Write the placement record that makes `fleet::absent_box_reason` stop refusing a box.
 *
 * A placement record is the whole of what skein knows about a box in the fleet, so this is exactly
 * what `skein start` leaves behind and exactly what the refusal says is missing. `generation` and
 * `ns_start` are left unset on purpose: unstamped is "unprovable", and with no session and no
 * checkout `ensure_box_session` starts the box, which is refused at once because this fixture
 * registers no repo, rather than rebuilding a box this fixture does not have. */
function placeBox(home, name) {
  const dir = path.join(home, "places");
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(
    path.join(dir, `${name}.json`),
    JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }),
  );
}

const fx = makeFixture(freshFixture(fixtureRoot(), "skein-recovery-ui"));
placeBox(fx.home, CAPPED);   // the cap is what refuses this one, not its absence
placeBox(fx.home, HOLDER);
fs.writeFileSync(path.join(fx.home, "repos.json"), JSON.stringify([{
  id: MOVED_REPO, source: path.join(fx.root, "no-such-remote"), work: path.join(fx.root, "work", MOVED_REPO),
  store: path.join(fx.root, "no-such-store", MOVED_REPO), agent: "claude", check: "", plane_project: "",
  sync_connection: "", review_queue: false,
}]));

const door = await openDoor();
const port = door.port;
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    SKEIN_SHELL_CMD: HOLD_CMD,
    // `{name}` arrives single-quoted, which `case` matches as the bare word; outside the double
    // quotes, or its quotes would be part of the path.
    SKEIN_ATTACH_CMD: `case {name} in `
      + `${UNRESTORED}|${SPENT}) [ -e "${path.join(fx.root, "fixed")}"-{name} ] || { printf '${NO_SESSION}\\r\\n'; exit 1; } ;; `
      + `${FINISHED}) printf 'finished\\r\\n'; exit 0 ;; `
      + `${MOVED}) printf '${NO_SESSION}\\r\\n'; exit 1 ;; `
      + `esac; printf '${ATTACHED}\\r\\n'; exec sleep 300`,
  },
});
for (const b of [UNRESTORED, SPENT, FINISHED, MOVED]) placeBox(fx.home, b);
fs.writeFileSync(path.join(fx.home, "places", `${EARLIER}.json`), JSON.stringify({
  sandbox: FLEET, ns_pid: 672741, home: "/home/agent", tree: `/boxes/${EARLIER}/tree`, sock: `/boxes/${EARLIER}/session.sock`,
  generation: "00000000-0000-4000-8000-000000000000", ns_start: 13141997,
}));
/** The person fixing what stopped `box`'s session: from here its attach succeeds. */
const fixCause = box => fs.writeFileSync(`${path.join(fx.root, "fixed")}-${box}`, "");

// The second server exists for one reason: `pump_pty`'s spawn failure is only reachable when the
// program behind the terminal cannot be started, and every seam this fixture has (`$SKEIN_SHELL_CMD`,
// `$SKEIN_ATTACH_CMD`) is handed to `sh`. So this one runs with a `$PATH` holding nothing but an empty
// directory of its own: `sh` does not resolve, `spawn_command` fails with ENOENT, and the pane meets the one
// class of refusal skein cannot watch its way out of.
const fx2 = makeFixture(freshFixture(fixtureRoot(), "skein-recovery-nosh"));
const door2 = await openDoor();
const port2 = door2.port;
const { log: log2 } = await startServer({
  door: door2,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: fx2.home,
    SKEIN_FLEET_ROOT: path.join(fx2.root, "fleet"),
    // Through `sh`, so every try the pane makes on its own meets the same spawn failure (SKEIN-883).
    SKEIN_ATTACH_CMD: HOLD_CMD,
    PATH: fx2.bin,
  },
});
// Placed, so a reconnect gets past `absent_box_reason` to the spawn — without it every automatic try
// would be refused as `wait-box` and the backoff below would be measuring the wrong refusal.
placeBox(fx2.home, "recovery-nospawn");

const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
const settle = settler(page, 400);
page.setDefaultTimeout(8000);
const noise = [];
page.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));
page.on("response", r => { if (r.status() >= 500) noise.push(`[${r.status()}] ${r.url()}`); });

await page.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await page.waitForFunction(() => typeof openBox === "function" && typeof terms !== "undefined");

// **Every click anywhere on this page, counted in the capture phase.** "No click was needed" is the
// claim this whole suite exists to make, and a suite that merely refrains from clicking is asserting
// something about itself. This counts the page's own: a recovery implemented by synthesising a press
// on the Try-again button — which is exactly the shortcut that looks identical from the outside —
// registers here and fails the checks below while leaving "the pane comes back" green.
await page.evaluate(UNWRAP);
await page.evaluate(() => {
  window.__clicks = 0;
  document.addEventListener("click", () => { window.__clicks++; }, true);
  document.addEventListener("pointerdown", () => { window.__clicks++; }, true);
});
const clicksSoFar = () => page.evaluate(() => window.__clicks);

/** Open a box and its Agent terminal, as the rail does. */
const open = box => page.evaluate(b => openBox(b), box);

/** What the reader of this pane has in front of them.
 *
 * `on` is the element their eye lands on at the pixels of **each written row**, which is the whole
 * assertion: these refusals are several lines long, and a cover that starts below the first one is
 * the same defect one line down. */
const probe = box => page.evaluate(b => {
  const s = terms.get(b);
  if (!s) return { missing: true };
  const at = (x, y) => {
    const el = document.elementFromPoint(x, y);
    if (!el) return "nothing";
    if (el.closest(".disco")) return "the reconnect overlay";
    return `${el.tagName.toLowerCase()}.${el.className || "-"}`;
  };
  const buf = s.term.buffer.active;
  const lines = [];
  for (let i = 0; i < buf.length; i++) lines.push(buf.getLine(i)?.translateToString(true) ?? "");
  const er = s.term.element.getBoundingClientRect();
  const rowH = er.height / s.term.rows;
  const written = [];
  for (let i = 0; i < s.term.rows && i < lines.length; i++) {
    if (!lines[i].trim()) continue;
    written.push({ text: lines[i].trim().slice(0, 70), on: at(er.left + 24, er.top + rowH * i + rowH / 2) });
  }
  const disco = s.host.querySelector(".disco");
  const line = document.getElementById("boxtermsaid");
  return {
    dead: !!s.dead,
    ended: !!s.ended,
    waitFor: s.after || "",
    written,
    // The one thing this page can put between a reader and the terminal. Everything else at those
    // pixels is one of xterm's own layers, which IS the sentence being drawn.
    covered: written.filter(w => w.on === "the reconnect overlay"),
    offscreen: written.filter(w => w.on === "nothing"),
    discoDisplay: disco ? getComputedStyle(disco).display : "no overlay in the pane at all",
    discoArea: disco ? Math.round(disco.getBoundingClientRect().width * disco.getBoundingClientRect().height) : 0,
    // What the page adds about this terminal: the header's line, and any Try again anywhere.
    strip: line ? line.textContent.replace(/\s+/g, " ").trim() : "",
    button: !!(document.getElementById("boxtermretry") || disco?.querySelector(".disco-go")),
    said: window.__unwrapped(buf),
  };
}, box);

const dead = box => page.waitForFunction(
  b => !!terms.get(b)?.dead, box, { timeout: 20000 });
const alive = (box, ms) => page.waitForFunction(
  b => { const s = terms.get(b); return !!s && !s.dead && s.ws.readyState === 1; },
  box, { timeout: ms });
const says = (box, what, ms = 20000) => page.waitForFunction(
  ([b, w]) => {
    const s = terms.get(b);
    if (!s) return false;
    const buf = s.term.buffer.active;
    for (let i = 0; i < buf.length; i++) {
      if ((buf.getLine(i)?.translateToString(true) ?? "").includes(w)) return true;
    }
    return false;
  }, [box, what], { timeout: ms });

/** Hold `n` terminal permits with raw sockets the page owns but `terms` does not know about.
 *
 * Raw, because the cap counts SOCKETS and these must not be panes: a pane per permit would be
 * twenty-four xterms fighting the one this suite is about for the viewport. They are opened from
 * inside the page so its cookie and key are the page's. */
const holdPermits = n => page.evaluate(([box, count, holding]) => {
  window.__holders = [];
  const proto = location.protocol === "https:" ? "wss" : "ws";
  const opened = [];
  for (let i = 0; i < count; i++) {
    const ws = new WebSocket(keyed(`${proto}://${location.host}/api/boxes/${encodeURIComponent(box)}/terminal?shell=1`));
    ws.binaryType = "arraybuffer";
    window.__holders.push(ws);
    // Held once its program is running: a slot is taken after the box was looked at, not on opening.
    opened.push(new Promise(done => {
      let said = "";
      ws.onmessage = ({ data }) => {
        said += typeof data === "string" ? data : new TextDecoder().decode(data);
        if (said.includes(holding)) done(true);
      };
      ws.onclose = ws.onerror = () => done(false);
    }));
  }
  return Promise.all(opened).then(r => r.filter(Boolean).length);
}, [HOLDER, n, HOLDING]);

/** Let one holder go, which is a person closing a terminal to free a slot. */
const releaseOne = () => page.evaluate(() => { window.__holders.pop().close(); });

try {
  // ---------- 1. refused for the cap: waits, says what for, and comes back by itself ----------
  console.log(`\na terminal refused because all ${PTY_MAX} are open`);
  const held = await holdPermits(PTY_MAX);
  await check(`all ${PTY_MAX} terminal slots are actually held before the refusal is asked for`, () => {
    // The control the rest of this section rests on. Without it a refusal that never happened and a
    // refusal that happened for another reason look identical from here.
    if (held !== PTY_MAX) throw new Error(`only ${held} of ${PTY_MAX} holder sockets opened`);
  });
  await open(CAPPED);
  await dead(CAPPED);
  await settle();
  const capped = await probe(CAPPED);

  await check("the refusal says what happened, names the limit, and says the pane comes back", () => {
    if (!/too many terminals open/.test(capped.said)) throw new Error(`the pane holds ${JSON.stringify(capped.said.slice(0, 240))}`);
    if (!capped.said.includes(`${PTY_MAX} at once is the limit`)) throw new Error(`the refusal does not name the limit: ${JSON.stringify(capped.said.slice(0, 240))}`);
    if (!/reopens on its own/.test(capped.said)) throw new Error(`the refusal does not say it recovers: ${JSON.stringify(capped.said.slice(0, 240))}`);
  });

  // THE defect, and it is measured in pixels rather than in the DOM: the overlay is in the DOM
  // either way, and a sentence under an opaque card is exactly the bug.
  await check("the refusal is uncovered, every line of it", () => {
    if (!capped.written.length) throw new Error("the pane has nothing written in it at all");
    if (capped.offscreen.length) throw new Error(`${capped.offscreen.length} written rows are not on screen at all, so nothing here was measured`);
    if (capped.covered.length) {
      throw new Error(`${capped.covered.length} of ${capped.written.length} written rows are behind something: `
        + capped.covered.map(w => `"${w.text}" → ${w.on}`).join(" | "));
    }
    if (capped.discoDisplay !== "none" || capped.discoArea !== 0) {
      throw new Error(`the reconnect panel is laid out over the pane: display ${capped.discoDisplay}, ${capped.discoArea}px²`);
    }
  });

  await check("the server said there is nothing to reconnect to, and said to wait for a slot", () => {
    if (!capped.ended) throw new Error("the close carried no 4001, so the page cannot tell a refusal from a dropped connection");
    if (capped.waitFor !== "wait-pty") throw new Error(`the close reason's first word is ${JSON.stringify(capped.waitFor)}`);
  });

  await check("a pane that is waiting adds nothing to the terminal's sentence: no line, no button", () => {
    if (capped.strip) throw new Error(`the header says "${capped.strip}"`);
    if (capped.button) throw new Error("a pane that reconnects itself is also asking to be clicked");
  });

  // ---------- and the recovery itself ----------
  console.log("\nand a terminal closing while it waits");
  await releaseOne();
  let recovered = true;
  try { await alive(CAPPED, 20000); } catch { recovered = false; }
  await check("the pane comes back on its own when a terminal closes", async () => {
    if (!recovered) {
      const now = await probe(CAPPED);
      throw new Error(`the pane is still closed ${JSON.stringify({ waitFor: now.waitFor, strip: now.strip })}`);
    }
    await says(CAPPED, ATTACHED);
  });

  const clicked = await clicksSoFar();
  await check("and nobody had to click anything to make it", () => {
    if (clicked !== 0) throw new Error(`${clicked} clicks landed on the page before the pane came back`);
  });

  const back = await probe(CAPPED);
  await check("the recovered pane is a working terminal, with its own history above it", () => {
    if (back.dead) throw new Error("the pane reconnected and closed again");
    if (back.strip) throw new Error(`the header still says "${back.strip}" over a live pane`);
    if (!/too many terminals open/.test(back.said)) throw new Error("the refusal that explains the gap was thrown away on the way back");
    if (!back.said.includes(ATTACHED)) throw new Error(`the recovered pane never attached: ${JSON.stringify(back.said.slice(-240))}`);
  });

  // ---------- 2. refused because the box is not there ----------
  //
  // Every remaining holder goes first. The cap is checked BEFORE the box is looked up, so a suite
  // that left 23 sockets open would get the cap's refusal here and read it as the box's — which is
  // exactly what the first run of this suite did.
  console.log("\na terminal for a box that does not exist");
  await page.evaluate(() => { while (window.__holders.length) window.__holders.pop().close(); });
  await settle();
  await open(GHOST);
  await dead(GHOST);
  await settle();
  const ghost = await probe(GHOST);

  await check("the refusal says what would place the box and that skein is watching for it", () => {
    if (!/does not exist/.test(ghost.said)) throw new Error(`the pane holds ${JSON.stringify(ghost.said.slice(0, 240))}`);
    if (!ghost.said.includes("Starting it again is what would place it.")) throw new Error("the refusal lost what fixes it");
    if (!/watching the board/.test(ghost.said)) throw new Error(`the refusal does not say it recovers: ${JSON.stringify(ghost.said.slice(0, 300))}`);
  });

  await check("and that refusal is uncovered too, every line of it", () => {
    if (!ghost.written.length) throw new Error("the pane has nothing written in it at all");
    if (ghost.offscreen.length) throw new Error(`${ghost.offscreen.length} written rows are not on screen at all, so nothing here was measured`);
    if (ghost.covered.length) {
      throw new Error(`${ghost.covered.length} of ${ghost.written.length} written rows are behind something: `
        + ghost.covered.map(w => `"${w.text}" → ${w.on}`).join(" | "));
    }
    if (ghost.waitFor !== "wait-box") throw new Error(`the close reason's first word is ${JSON.stringify(ghost.waitFor)}`);
    if (ghost.button) throw new Error("a pane that reconnects itself is also asking to be clicked");
    if (ghost.strip) throw new Error(`the header says "${ghost.strip}"`);
  });

  // The box arrives: a placement record is the whole of what skein knows about a box in the fleet,
  // so writing one is what `skein start` leaves behind, and it is what puts the row on the board.
  placeBox(fx.home, GHOST);
  let cameBack = true;
  try { await alive(GHOST, 25000); } catch { cameBack = false; }
  await check("the box arriving brings its pane back, with no click", async () => {
    if (!cameBack) {
      const now = await probe(GHOST);
      throw new Error(`the pane is still closed ${JSON.stringify({ waitFor: now.waitFor, strip: now.strip })}`);
    }
    await says(GHOST, ATTACHED);
    const n = await clicksSoFar();
    if (n !== 0) throw new Error(`${n} clicks landed on the page`);
  });

  // ---------- 3. skein's own failure: tried again on a bounded backoff, then the button ----------
  //
  // SKEIN-883. `pump_pty`'s four failures close a box terminal with `retry`, and the pane tries
  // again by itself at 3s, 10s, 30s, 60s and 120s, then stops and offers the button. The clock is
  // Playwright's, so four minutes of backoff run in a few seconds and each try can be caught arriving
  // no earlier than its delay. The sockets are counted off the wire rather than read from the page,
  // so "it tried" is a connection the server saw and not a counter the code under test keeps.
  //
  // How each is made to fail: `TERM_RETRY_MS` given `[3000, 3000, 3000, 3000, 3000]` fails "no
  // earlier than its delay" at the second try; `termNext` letting it run past the fifth
  // (`tries >= 6`) fails "and stops after the fifth"; the server closing with `no-watch` again fails
  // the first check below.
  console.log("\na terminal skein itself could not open");
  const page2 = await browser.newPage({ viewport: { width: 1200, height: 800 } });
  page2.setDefaultTimeout(8000);
  await page2.clock.install();
  const tries = [];
  // And what the first one was told, off the wire: xterm parses what it is given on a timer, and the
  // page's timers are held still below, so its buffer is not the witness here.
  const told = [];
  page2.on("websocket", w => {
    if (!w.url().includes("/recovery-nospawn/terminal")) return;
    tries.push(w.url());
    if (tries.length === 1) w.on("framereceived", f => { if (typeof f.payload === "string") told.push(f.payload); });
  });
  await page2.goto(`http://127.0.0.1:${port2}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page2.waitForFunction(() => typeof openBox === "function" && typeof terms !== "undefined");
  await page2.evaluate(UNWRAP);
  // From here the page's clock only moves when this says so, so every delay below is measured
  // exactly. Node-side waits only: a paused clock stops the page's own animation frames, which is
  // what `waitForFunction` polls on. The target is seconds ahead because `pauseAt` refuses a time
  // already past, and on a loaded machine the round trip can outlast a shorter lead.
  await page2.clock.pauseAt(await page2.evaluate(() => Date.now() + 5000));
  const nap = ms => new Promise(r => setTimeout(r, ms));
  const settled = async k => {
    for (const end = Date.now() + 20000; Date.now() < end; await nap(50)) {
      if (tries.length === k && await page2.evaluate(() => !!terms.get("recovery-nospawn")?.dead)) return true;
    }
    return false;
  };
  await page2.evaluate(() => openBox("recovery-nospawn"));
  if (!await settled(1)) throw new Error("the terminal skein could not open never came back refused");
  // What the box's header says of its terminal: the title and the sentence, without the button.
  const pane = () => page2.evaluate(() => {
    const s = terms.get("recovery-nospawn");
    const buf = s.term.buffer.active;
    const line = document.getElementById("boxtermsaid");
    const disco = s.host.querySelector(".disco");
    return {
      waitFor: s.after || "",
      dead: !!s.dead,
      said: window.__unwrapped(buf),
      strip: line ? [...line.children].filter(e => e.tagName !== "BUTTON")
        .map(e => e.textContent).filter(Boolean).join(" / ") : "",
      stripShown: !!line,
      button: !!line?.querySelector("#boxtermretry"),
      discoDisplay: disco ? getComputedStyle(disco).display : "no overlay in the pane at all",
    };
  });
  const broke = await pane();

  await check("skein's own failure says it is skein's, that the pane tries again, and names what can be checked", () => {
    const said = told.join("");
    if (!/could not start the program behind this terminal/.test(said)) {
      throw new Error(`the socket said ${JSON.stringify(said.slice(0, 300))}`);
    }
    if (!/not anything you did — nothing in your box is wrong\. This pane tries again by itself for a few minutes\. If it keeps failing, the program named in the error is missing from where skein is running\./.test(said))
      throw new Error(`the sentence is not the approved one: ${JSON.stringify(said.slice(0, 400))}`);
  });

  await check("a pane skein could not open says it is trying again, and offers no button", () => {
    if (broke.waitFor !== "retry") throw new Error(`the close reason's first word is ${JSON.stringify(broke.waitFor)}`);
    if (!broke.stripShown) throw new Error("the pane says nothing about what happens next");
    if (broke.button) throw new Error(`a pane that tries again on its own is also asking to be clicked: "${broke.strip}"`);
    const want = "skein could not open this terminal — trying again / It retries on its own: next try in 3s (1 of 5). Nothing in your box is wrong.";
    if (broke.strip !== want) throw new Error(`the strip reads "${broke.strip}"`);
    if (broke.discoDisplay !== "none") throw new Error(`the reconnect panel is up as well: ${broke.discoDisplay}`);
  });

  const schedule = [3000, 10000, 30000, 60000, 120000];
  await check("each automatic try comes no earlier than its delay: 3s, 10s, 30s, 60s, 120s", async () => {
    for (const [i, wait] of schedule.entries()) {
      const k = i + 1;
      // What is left of the wait, on a clock that has not moved since the refusal landed — so it IS
      // the delay this try was scheduled with.
      const left = await page2.evaluate(() => terms.get("recovery-nospawn").retryAt - Date.now());
      if (left !== wait) throw new Error(`try ${k} was scheduled ${left}ms out, not ${wait}ms`);
      const now = await pane();
      const told = `It retries on its own: next try in ${wait / 1000}s (${k} of 5). Nothing in your box is wrong.`;
      if (!now.strip.endsWith(told)) throw new Error(`before try ${k} the strip reads "${now.strip}"`);
      await page2.clock.runFor(left - 1);
      await nap(300);
      if (tries.length !== k) throw new Error(`try ${k} went out before its ${wait}ms were up (${tries.length} sockets)`);
      await page2.clock.runFor(2);
      if (!await settled(k + 1)) throw new Error(`try ${k} never went out, or never came back refused (${tries.length} sockets)`);
    }
  });

  await check("and stops after the fifth, handing over to the button", async () => {
    const done = await pane();
    const want = "skein could not open this terminal / It tried 5 times over 4 minutes. Press Try again once the cause above is fixed.";
    if (done.strip !== want) throw new Error(`the strip reads "${done.strip}"`);
    if (!done.button) throw new Error("no control once the tries are spent");
    await page2.clock.runFor(10 * 60 * 1000);
    await nap(300);
    if (tries.length !== 6) throw new Error(`${tries.length - 6} more tries went out after the fifth`);
  });

  // SKEIN-2084. Fails on the word written as a try is made, before its socket has opened.
  await check("a pane whose every try was refused never says it reconnected", async () => {
    const { said } = await pane();
    if (!/could not start the program behind this terminal/.test(said)) throw new Error(`the pane holds ${JSON.stringify(said.slice(0, 300))}`);
    if (/reconnected/.test(said)) throw new Error(`it says so ${said.match(/reconnected/g).length} times`);
  });

  await check("no page errors and no 5xx while any of that happened", () => {
    if (noise.length) throw new Error(noise.slice(0, 5).join(" | "));
  });
  await page2.close();

  // ---------- 4. a session that could not be restored: tried again, and comes back once fixed ----------
  //
  // SKEIN-1821. On the first server, whose placed boxes all fail `ensure_box_session` for want of a
  // checkout. The clock is Playwright's again, and the sockets are counted off the wire.
  //
  // How each is made to fail: `after_child` answering `child-ended` whatever `restored` is
  // (src/bin/skein-server/terminal.rs) fails "closes as not-restored"; `termNext` leaving
  // `not-restored` off the backoff (cockpit/src/reconnect.mjs) fails "says it is trying again" and
  // "comes back by itself"; box.js resetting the tries on the attach's own failure bytes, as it did
  // on any binary frame, fails "the second try is scheduled 10s out" and "stops after the fifth".
  console.log("\na terminal whose box's session could not be restored");
  const page3 = await browser.newPage({ viewport: { width: 1200, height: 800 } });
  page3.setDefaultTimeout(8000);
  page3.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));
  page3.on("response", r => { if (r.status() >= 500) noise.push(`[${r.status()}] ${r.url()}`); });
  await page3.clock.install();
  const sockets = { [UNRESTORED]: [], [SPENT]: [], [FINISHED]: [] };
  const heard = { [UNRESTORED]: [] };
  page3.on("websocket", w => {
    const box = Object.keys(sockets).find(b => w.url().includes(`/${b}/terminal`));
    if (!box) return;
    sockets[box].push(w.url());
    if (box === UNRESTORED && sockets[box].length === 1) {
      w.on("framereceived", f => { if (typeof f.payload === "string") heard[UNRESTORED].push(f.payload); });
    }
  });
  await page3.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page3.waitForFunction(() => typeof openBox === "function" && typeof terms !== "undefined");
  await page3.evaluate(() => {
    window.__clicks = 0;
    document.addEventListener("click", () => { window.__clicks++; }, true);
    document.addEventListener("pointerdown", () => { window.__clicks++; }, true);
  });
  await page3.clock.pauseAt(await page3.evaluate(() => Date.now() + 5000));
  const nap3 = ms => new Promise(r => setTimeout(r, ms));
  // `k` sockets for `box`, and its pane `dead` (or live) — polled from node, the page's clock being held.
  const reached = async (box, k, dead = true) => {
    for (const end = Date.now() + 20000; Date.now() < end; await nap3(50)) {
      if (sockets[box].length !== k) continue;
      const s = await page3.evaluate(b => {
        const t = terms.get(b);
        return t ? { dead: !!t.dead, open: t.ws.readyState === 1 } : null;
      }, box);
      if (s && (dead ? s.dead : !s.dead && s.open)) return true;
    }
    return false;
  };
  const paneOf3 = box => page3.evaluate(b => {
    const s = terms.get(b);
    const line = document.getElementById("boxtermsaid");
    const disco = s.host.querySelector(".disco");
    return {
      after: s.after || "",
      dead: !!s.dead,
      left: s.retryAt - Date.now(),
      strip: line ? [...line.children].filter(e => e.tagName !== "BUTTON")
        .map(e => e.textContent).filter(Boolean).join(" / ") : "",
      button: !!line?.querySelector("#boxtermretry"),
      discoDisplay: disco ? getComputedStyle(disco).display : "no overlay in the pane at all",
    };
  }, box);

  await page3.evaluate(b => openBox(b), UNRESTORED);
  if (!await reached(UNRESTORED, 1)) throw new Error("the terminal whose session could not be restored never closed");
  const first = await paneOf3(UNRESTORED);

  await check("the terminal says the session could not be started and that the pane tries again, not to reload", () => {
    const said = heard[UNRESTORED].join("");
    if (!said.includes(`could not start ${UNRESTORED}'s session again`)) throw new Error(`the socket said ${JSON.stringify(said.slice(0, 300))}`);
    if (!/this pane tries again by itself for a few minutes and then offers Try again/.test(said)) throw new Error(`the sentence does not say the pane retries: ${JSON.stringify(said.slice(0, 400))}`);
    if (/reload/.test(said)) throw new Error(`the sentence still sends them to a reload: ${JSON.stringify(said.slice(0, 400))}`);
  });

  await check("a failed attach after a session that could not be restored closes as not-restored, not child-ended", () => {
    if (first.after !== "not-restored") throw new Error(`the close reason's first word is ${JSON.stringify(first.after)}`);
  });

  await check("and the pane says it is trying again, with no button and no cover", () => {
    const want = "skein could not start this box's session — trying again / Each try starts it again: next try in 3s (1 of 5). Fix what the terminal says and it opens.";
    if (first.strip !== want) throw new Error(`the strip reads "${first.strip}"`);
    if (first.button) throw new Error("a pane that tries again on its own is also asking to be clicked");
    if (first.discoDisplay !== "none") throw new Error(`the reconnect panel is up as well: ${first.discoDisplay}`);
    if (first.left !== 3000) throw new Error(`the first try was scheduled ${first.left}ms out`);
  });

  await page3.clock.runFor(3000);
  if (!await reached(UNRESTORED, 2)) throw new Error(`the first try never went out, or never came back refused (${sockets[UNRESTORED].length} sockets)`);
  const second = await paneOf3(UNRESTORED);
  await check("the attach's own failure does not count as the terminal live: the second try is scheduled 10s out", () => {
    if (second.after !== "not-restored") throw new Error(`the second close is ${JSON.stringify(second.after)}`);
    if (second.left !== 10000) throw new Error(`the second try was scheduled ${second.left}ms out, not 10000ms`);
  });

  // The person fixes what the terminal said. Nothing on the page is touched.
  fixCause(UNRESTORED);
  await page3.clock.runFor(10000);
  await check("once the cause is fixed the pane comes back by itself, with no click", async () => {
    if (!await reached(UNRESTORED, 3, false)) {
      throw new Error(`the pane is not live after the next try (${sockets[UNRESTORED].length} sockets): ${JSON.stringify(await paneOf3(UNRESTORED))}`);
    }
    await nap3(500);
    const now = await paneOf3(UNRESTORED);
    if (now.dead) throw new Error(`the pane came back and closed again: ${JSON.stringify(now)}, ${sockets[UNRESTORED].length} sockets`);
    if (now.strip) throw new Error(`the header still says "${now.strip}" over a live pane`);
    const n = await page3.evaluate(() => window.__clicks);
    if (n !== 0) throw new Error(`${n} clicks landed on the page`);
  });

  // A cause nobody fixes: five tries, then the button, and nothing after it.
  await page3.evaluate(b => openBox(b), SPENT);
  if (!await reached(SPENT, 1)) throw new Error("the second unrestorable terminal never closed");
  await check("a session never restored is tried five times, then offers Try again, and stops", async () => {
    for (const [i, wait] of schedule.entries()) {
      const now = await paneOf3(SPENT);
      if (now.left !== wait) throw new Error(`try ${i + 1} was scheduled ${now.left}ms out, not ${wait}ms`);
      await page3.clock.runFor(wait);
      if (!await reached(SPENT, i + 2)) throw new Error(`try ${i + 1} never went out, or never came back refused (${sockets[SPENT].length} sockets)`);
    }
    const done = await paneOf3(SPENT);
    const want = "skein could not start this box's session / It tried 5 times over 4 minutes. Press Try again once what the terminal says is fixed.";
    if (done.strip !== want) throw new Error(`the strip reads "${done.strip}"`);
    if (!done.button) throw new Error("no control once the tries are spent");
    await page3.clock.runFor(10 * 60 * 1000);
    await nap3(300);
    if (sockets[SPENT].length !== 6) throw new Error(`${sockets[SPENT].length - 6} more tries went out after the fifth`);
    // Its attach printed its own failure each time, which is not a terminal connected again (SKEIN-2084).
    const said = await page3.evaluate(b => termText(terms.get(b)), SPENT);
    if (!said.includes(NO_SESSION) || said.includes("reconnected")) throw new Error(`the pane holds ${JSON.stringify(said.slice(-300))}`);
  });

  await check("and the button, once the cause is fixed, opens it", async () => {
    fixCause(SPENT);
    await page3.click("#boxtermretry");
    if (!await reached(SPENT, 7, false)) throw new Error(`Try again did not bring the pane back (${sockets[SPENT].length} sockets)`);
    // An open socket is not yet a pane that stayed open: the attach runs after the socket opens.
    await nap3(500);
    const now = await paneOf3(SPENT);
    if (now.dead) throw new Error(`the pane opened and closed again: ${JSON.stringify(now)}`);
  });

  // A command that finished keeps its old behaviour: closed as `child-ended`, left alone.
  await page3.evaluate(b => openBox(b), FINISHED);
  if (!await reached(FINISHED, 1)) throw new Error("the attach that exits 0 never closed");
  await check("an attach that exits 0 after all still closes as child-ended: no line, no button, no retry", async () => {
    const done = await paneOf3(FINISHED);
    if (done.after !== "child-ended") throw new Error(`the close reason's first word is ${JSON.stringify(done.after)}`);
    if (done.strip) throw new Error(`the header says "${done.strip}"`);
    if (done.button) throw new Error("a finished command is offered Try again");
    await page3.clock.runFor(10 * 60 * 1000);
    await nap3(300);
    if (sockets[FINISHED].length !== 1) throw new Error(`a finished command was tried again ${sockets[FINISHED].length - 1} times`);
  });
  await check("no page errors and no 5xx on the page that drove it", () => {
    if (noise.length) throw new Error(noise.slice(0, 5).join(" | "));
  });
  await page3.close();

  // ---------- 5. a box placed before anchors, moved out of its fleet: its Agent tab starts it ----------
  //
  // SKEIN-2006. The refusal such a box's address meets names a step, and the step has to be a control
  // the page offers. Stop is not one here: the box is not running, so Settings disables it, which is
  // what a person found on two boxes. The Agent tab is, and opening it starts the box.
  //
  // How each is made to fail: `ensure_box_session` refusing a box with no checkout ("a start of it
  // builds one") fails "starts it"; a start that is never made leaves no failed start on its row.
  console.log("\na box placed before skein checked anchors, with no checkout");
  const page4 = await browser.newPage({ viewport: { width: 1200, height: 800 } });
  page4.setDefaultTimeout(8000);
  page4.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));
  const movedSaid = [];
  page4.on("websocket", w => {
    if (!w.url().includes(`/${MOVED}/terminal`)) return;
    w.on("framereceived", f => { movedSaid.push(typeof f.payload === "string" ? f.payload : f.payload.toString()); });
  });
  await page4.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page4.waitForFunction(() => typeof openBox === "function" && typeof terms !== "undefined");
  // Its page first, on a tab that opens no terminal, so the box is not started before the check.
  await page4.evaluate(b => { boxPanes[b] = "files"; openBox(b); }, MOVED);
  await check("the box reads as not running, so Stop is not the step: Settings disables it", async () => {
    await page4.locator("#boxsetbtn").click();
    await page4.locator("#bsstop").waitFor();
    if (!(await page4.locator("#bsstop").isDisabled())) throw new Error("Stop is enabled on a box that is not running");
  });
  await check("its Agent tab is enabled, and opening it starts the box", async () => {
    const agent = page4.locator(`#boxtabs .btab[data-pane="agent"]`);
    if (await agent.isDisabled()) throw new Error("the Agent tab is disabled");
    await agent.click();
    const started = `${MOVED} has no checkout in ${FLEET}, so it is being started from ${MOVED_REPO}`;
    for (const end = Date.now() + 60000; Date.now() < end && !movedSaid.join("").includes("could not start"); ) await nap3(200);
    const said = movedSaid.join("");
    if (!said.includes(started)) throw new Error(`the terminal did not say the box is being started: ${JSON.stringify(said.slice(0, 600))}`);
    if (!said.includes(`${MOVED_REPO}' does not exist`) && !said.includes("no-such-remote")) throw new Error(`the start's own failure did not come back: ${JSON.stringify(said.slice(0, 900))}`);
    if (said.includes("a start of it builds one")) throw new Error(`the box was refused rather than started: ${JSON.stringify(said.slice(0, 600))}`);
  });
  await check("and the start it made is on the box's row, as a start that failed and the step it stopped at", async () => {
    const rows = await page4.evaluate(async () => (await fetch("/api/boxes")).json());
    const row = rows.find(b => b.name === MOVED);
    if (!row) throw new Error("the box has no row");
    if (!(row.state === "failed" && row.start && row.start.step)) throw new Error(`the row's start is ${JSON.stringify(row.start)} (state ${row.state})`);
  });
  await page4.close();

  // ---------- 6. a box placed in an earlier boot: why Stop and Restart are disabled ----------
  //
  // SKEIN-2011. Both were disabled on the owner's box and nothing on the page said why. They are
  // right to be (nothing says it runs, SKEIN-2095), so each says that beside it, and names the
  // step that works instead. What would make it fail: `#boxrestartwhy` not drawn, the reason only in
  // a tooltip, or the board reading this record as running. Made to fail by box.js not drawing
  // `#boxrestartwhy`: the header read only "unknown" beside the buttons, as the owner's did.
  console.log("\na box placed in an earlier boot, with no session");
  const page5 = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  page5.setDefaultTimeout(8000);
  page5.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));
  await page5.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page5.waitForFunction(() => typeof openBox === "function" && typeof terms !== "undefined");
  // On its Files tab, so no terminal opens and starts it before the page is read.
  await page5.evaluate(b => { boxPanes[b] = "files"; openBox(b); }, EARLIER);
  const why = "skein cannot tell whether it is running, so Restart is held back. Opening its Agent or Shell tab starts it, or reconnects to it if it is up after all.";
  await check("its header says beside the disabled Restart why, and that its Agent tab starts it", async () => {
    await page5.locator("#boxrestartbtn").waitFor();
    const row = await page5.evaluate(async b => (await (await fetch("/api/boxes")).json()).find(x => x.name === b), EARLIER);
    if (!row || row.state !== "unknown") throw new Error(`the board reads it ${JSON.stringify(row && row.state)}`);
    if (await page5.locator("#boxrestartbtn").isEnabled()) throw new Error("Restart is enabled");
    const line = page5.locator("#boxrestartwhy");
    if (!(await line.count()) || !(await line.isVisible())) throw new Error(`nothing beside Restart: ${JSON.stringify(await page5.locator("#boxhead").innerText())}`);
    if ((await line.innerText()) !== why) throw new Error(`beside Restart: ${JSON.stringify(await line.innerText())}`);
  });
  await check("its Settings say beside the disabled Stop why, and that its Agent tab starts it", async () => {
    await page5.locator("#boxsetbtn").click();
    await page5.locator("#bsstop").waitFor();
    if (await page5.locator("#bsstop").isEnabled()) throw new Error("Stop is enabled");
    const said = await page5.locator("#bsstopwhen").innerText();
    if (said !== why.replace("so Restart is", "so Stop is")) throw new Error(`beside Stop: ${JSON.stringify(said)}`);
  });
  await page5.close();

  // ---- what a pane waits for, said at an awkward moment (SKEIN-2149) ----
  //
  // The board and a freed slot are each said once. The events and the terminal's socket are the
  // suite's own here, so each arrives exactly when the check says, with nothing after it that would
  // reopen the pane anyway.
  const page6 = await browser.newPage({ viewport: { width: 1400, height: 900 } });
  page6.setDefaultTimeout(8000);
  await page6.addInitScript(() => {
    window.EventSource = class extends EventTarget {
      constructor() { super(); window.__events = this; setTimeout(() => this.onopen?.(), 0); }
      close() {}
    };
    window.__say = (event, body) => window.__events.dispatchEvent(new MessageEvent(event, { data: JSON.stringify({ event, ...body }) }));
    window.__row = (name, state) => window.__say("changed", { boxes: [{ name, repo: "moved", state }] });
  });
  // The sockets of the box under test alone: an earlier check's pane may still ask for its own.
  let askedBy = [], asking = "";
  await page6.routeWebSocket(/\/api\/boxes\/[^/]+\/terminal/, ws => { if (ws.url().includes(`/boxes/${asking}/`)) askedBy.push(ws); });
  await page6.goto(`http://127.0.0.1:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  await page6.waitForFunction(() => typeof openBox === "function" && !!window.__events);
  await page6.evaluate(() => __say("snapshot", { boxes: [] }));
  const socket = async (n, ms = 6000) => {
    for (const end = Date.now() + ms; askedBy.length < n && Date.now() < end;) await page6.waitForTimeout(50);
    if (askedBy.length < n) throw new Error(`the pane has asked ${askedBy.length} times and does not ask again`);
    return askedBy[n - 1];
  };
  // Its close is on the page, or the pane has asked again already.
  const refused = async (n, why) => {
    (await socket(n)).close({ code: 4001, reason: why });
    const closed = () => page6.evaluate(b => terms.get(b)?.dead === true, asking);
    for (const end = Date.now() + 6000; askedBy.length === n && !(await closed()) && Date.now() < end;) await page6.waitForTimeout(20);
  };
  const waiting = async box => {
    askedBy = [];
    asking = box;
    await page6.evaluate(b => openBox(b), box);
    await page6.waitForFunction(b => terms.get(b)?.ws.readyState === 1, box);
  };

  // What would make it fail: the board's word dropped when it comes within 3s of the last try.
  await check("a box that arrives within 3s of the pane's last try brings it back", async () => {
    await waiting("late-floor");
    await refused(1, "wait-box");
    await page6.evaluate(() => __row("late-floor", "waiting"));
    await refused(2, "wait-box");
    await page6.evaluate(() => { __row("late-floor", "starting"); __row("late-floor", "waiting"); });
    await socket(3);
  });
  // What would make it fail: the board's word lost when it comes before the refused socket's close.
  await check("a box that arrives while the pane is being refused brings it back", async () => {
    await waiting("late-close");
    await page6.evaluate(() => __row("late-close", "waiting"));
    await refused(1, "wait-box");
    await socket(2);
  });
  // What would make it fail: a refusal the board has said nothing new about asked again and again.
  await check("a pane refused for a box the board says nothing new of asks once", async () => {
    await page6.evaluate(() => __row("late-same", "waiting"));
    await waiting("late-same");
    await refused(1, "wait-box");
    await page6.waitForTimeout(3500);
    if (askedBy.length !== 1) throw new Error(`it asked ${askedBy.length} times`);
  });
  // What would make it fail: as the first two, for the slot in place of the box.
  await check("a slot freed while the pane is being refused, or within 3s of its last try, brings it back", async () => {
    await waiting("late-slot");
    await page6.evaluate(() => __say("pty-freed"));
    await refused(1, "wait-pty");
    await refused(2, "wait-pty");
    await page6.evaluate(() => __say("pty-freed"));
    await socket(3);
  });
  // What would make it fail: nothing asked again after the stream was away, or fell behind. A server
  // started again has every slot free and says so to nobody.
  await check("a pane waiting for a slot asks again when the page's events were away or fell behind", async () => {
    await waiting("late-lost");
    await refused(1, "wait-pty");
    await page6.evaluate(() => window.__events.onerror());
    await refused(2, "wait-pty");
    await page6.waitForTimeout(3100);
    await page6.evaluate(() => __say("behind"));
    await socket(3);
  });
  await page6.close();

} catch (e) {
  // A suite that could not run is a failure, not a silence.
  await check("the recovery suite could run at all", () => { throw e; });
}

const shot = path.join(fx.root, "failure.png");
if (results.some(([ok]) => !ok)) await page.screenshot({ path: shot, fullPage: false });
const failed = report({ log: () => `${log()}\n---- the second server, whose PATH resolves no sh ----\n${log2()}` });
if (failed.length) console.log(`screenshot: ${shot}\nfixtures kept for inspection: ${fx.root} ${fx2.root}`);
await browser.close();
const leftRunning = stopThenRemove([fx.root, fx2.root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
if (!failed.length && process.env.SKEIN_KEEP) console.log(`fixtures kept (SKEIN_KEEP): ${fx.root} ${fx2.root}`);
process.exit(failed.length || leftRunning.length ? 1 : 0);

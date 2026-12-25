// Does an attached file reach the AGENT, or only the box?
//
// Those are two different journeys. An owner attached the same screenshot five times on
// 2026-08-25; all five uploads worked — `/tmp/skein-drop-mt8c64ue-0` and four siblings, 76628 bytes
// each — and the agent in that box received nothing at all: no `[Image #N]`, no path, no text. The
// cockpit said "attached →" every time (SKEIN-267).
//
// So the half that breaks is the HANDOVER: `attachFiles` (src/web/next/box-attach.js) uploads the
// file, then writes the in-box path into the box's terminal as a bracketed paste over the session
// WebSocket. next-box.mjs holds the three ways in against a faked upload; this holds the journey
// end to end: the real page's Attach button, a real `skein-server`, a real upload into a real
// namespace, the real terminal WebSocket and a real PTY, and then what the PTY actually received.
// The PTY is a `cat` in raw mode, so what lands in its file is exactly what a provider's TUI would
// have been handed.
//
// It also drives the second defect the same reproduction found (SKEIN-269): an upload that has not
// progressed used to look exactly like one that is working — one "uploading…" and then nothing, for
// as long as it took. Here a box really does stop confirming, and the page says so while it waits.
//
// The terminal socket passes through Playwright's `routeWebSocket` to the real server, so the test
// can end one the way skein ends a terminal with nothing to reconnect to (4001), which the page does
// not retry by itself.
//
//   node tests/ui/attach.mjs
import { chromium } from "playwright";
import { createServer } from "node:net";
import fs from "node:fs";
import path from "node:path";
import { boxlikeNamespace, fixtureRoot, freshFixture, harness, openDoor } from "./lift.mjs";
import { erring } from "./harness/browser.mjs";
import { processes, sighting } from "./harness/leaks.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const BOX = "attach-box";
// The page's name for the box's agent terminal (`attachSid`, box-attach.js).
const t = harness();
// What the server is told to treat as "nothing has moved" — `SKEIN_UPLOAD_STALL_MS`, whose default
// is a minute. See `upload_stall` (src/bin/skein-server/upload.rs).
const STALL_MS = 5000;

// Where the fixture's stalling box has to be planted, READ OUT of the pin rather than written down
// here.
//
// The crossing's shell is exec'd INSIDE the box's namespace by `nsenter`, which resolves it from the
// environment `nsenter` carries — and since SKEIN-832 that environment's PATH is `FLEET_PATH` and
// nothing else. So a stub the box is meant to run has to sit in one of `FLEET_PATH`'s directories,
// and this reads that list out of the const that defines it.
//
// Deriving it rather than naming one is the whole lesson of SKEIN-859: the previous stub was planted
// at a path of the fixture's own choosing and was reachable only through a leak, so when the leak
// closed the fixture went on running and quietly stopped faking anything.
//
// It throws rather than guessing, for the reason `harness/leaks.mjs` refuses to run when it derives
// no names: a fixture that cannot find the directory it must plant in has to say so, because the
// alternative is a suite that passes while testing nothing.
function fleetPathDirs() {
  const src = new URL("../../src/place/crossing.rs", import.meta.url);
  const rs = fs.readFileSync(src, "utf8");
  const found = /const FLEET_PATH: &str = "([^"]+)"/.exec(rs);
  if (!found) {
    throw new Error(`no FLEET_PATH const in ${src.pathname}: the pin this fixture plants against has `
      + `moved or been renamed, and until fleetPathDirs() is pointed at it again nothing here can `
      + `stub the crossing's shell`);
  }
  const dirs = found[1].split(":").filter(d => {
    try { return fs.statSync(d).isDirectory(); } catch { return false; }
  });
  if (!dirs.length) {
    throw new Error(`none of FLEET_PATH's directories exists on this machine (${found[1]}), so the `
      + `shell the crossing runs cannot be stubbed`);
  }
  return dirs;
}

// A fleet just real enough for an upload to have somewhere to land and a terminal to have something
// to attach to: a placement record (what makes a name one of skein's boxes), and a **real namespace
// to cross into**.
//
// The `sbx` stub used to be the box. Skein's every crossing went through `sbx exec`, so a script on
// `$PATH` could run the payload and skip the namespace entirely. There is no hop (SKEIN-576) and
// that stub is simply never invoked — `Place` builds `bash -c <anchor check> … exec nsenter …` and
// runs it here — so a fixture that kept it would be watching a fake while the real crossing failed
// at the guard. bwrap supplies the namespace, exactly as `place`'s own crossing test does, with
// `--dev-bind / /` so the box sees the same filesystem: an upload then lands where the assertions
// read it, which is the whole point of the suite. The stub stayed for the `sbx ls` listing until
// that went too (SKEIN-1513).
async function fixture() {
  const root = freshFixture(fixtureRoot(), "skein-attach");
  const ws = path.join(root, "workspace");
  const home = path.join(root, "home");
  fs.mkdirSync(ws, { recursive: true });
  fs.mkdirSync(path.join(home, "places"), { recursive: true });
  fs.mkdirSync(path.join(root, "boxhome"), { recursive: true });
  fs.mkdirSync(path.join(root, "fleet", BOX), { recursive: true });
  // The box's registry entry, in its own reports under the fleet root (SKEIN-1948). Its checkout is
  // its placement record's (SKEIN-1954).
  fs.mkdirSync(path.join(root, "fleet", ".skein", "reports", BOX), { recursive: true });
  fs.writeFileSync(path.join(root, "fleet", ".skein", "reports", BOX, "registry.json"),
    JSON.stringify({ branch: "main", lastSeen: new Date().toISOString() }));
  fs.writeFileSync(path.join(home, "config.json"), "{}");

  // **The one case the box has to fake, and it is faked INSIDE the box.**
  //
  // `nsenter` execs the crossing's shell — `Place::shell`'s `bash -lc` — inside the namespace, so a
  // `bash` on the search path it resolves from is the shell the crossing runs, and only within the
  // namespace, because this directory is bound over one of `FLEET_PATH`'s for this box alone. It
  // sees the whole script, which `cat` cannot: the destination is a redirect rather than an
  // argument, so `cat` is handed no name it could recognise the stalling case by.
  //
  // **Bound over a FLEET_PATH directory, and not over any directory of the fixture's own choosing**
  // (SKEIN-859). The stub used to be reached by putting the fixture's `bin` first on the SERVER's
  // PATH, which worked only for as long as `nsenter` carried the server's PATH across the hop —
  // the leak `Place::path_pin` exists to close. On the day it closed, this stub stopped being
  // reachable and the "stalling" box silently became an ordinary box that writes the file and
  // confirms it. The two stall checks then failed as though skein were reporting an undelivered
  // file as delivered. It was not: the upload really did arrive, at the path the toast named, with
  // every byte. A fixture reached through a leak tests the leak, and passes until it is fixed.
  //
  // The target's own contents are symlinked in first, so standing over it takes nothing away from
  // the box no matter which directory the derivation picks.
  //
  // `exec sleep`, never a bash that waits on one: the scenario is a box that has taken the bytes
  // and will not confirm, and skein kills the process it spawned — a wrapper shell would die and
  // leave the sleeper behind, which is a different and worse thing to be testing. Everything else
  // runs for real (SKEIN-269).
  //
  // **And it does take the bytes**: the real shell runs the write first, so the file is at the drop
  // path, whole, before the stand-in stops answering (SKEIN-319). That is the box this case is
  // about — everything arrived and nothing was confirmed — and the only one in which a partial
  // left behind could be seen. Matched on the write (`cat > `) and not on the name alone, because
  // the cleanup skein runs afterwards names the same file and has to run for real too.
  const boxbin = path.join(root, "boxbin");
  fs.mkdirSync(boxbin);
  const stallDir = fleetPathDirs()[0];
  for (const e of fs.readdirSync(stallDir)) {
    fs.symlinkSync(path.join(stallDir, e), path.join(boxbin, e));
  }
  const stub = path.join(boxbin, "bash");
  // Unlinked before it is written, because the mirror above may have just put a SYMLINK TO THE REAL
  // `bash` at this name, and `writeFileSync` follows a symlink — which would overwrite the host's
  // shell instead of shadowing it.
  fs.rmSync(stub, { force: true });
  // Every crossing this box runs, recorded. `sleep 60` leaves no trace of its own, so without this
  // a stub that has stopped being reachable is indistinguishable from a box that answered quickly —
  // which is precisely how SKEIN-859 stayed unreadable for three lanes.
  const stalls = path.join(root, "crossings.log");
  // **And which fixture the stalling box belongs to, EXPORTED, because the `exec` below strips
  // every other name off it** (SKEIN-994). After `exec sleep 60` the stand-in's argv is two words
  // and the `$*` that held the crossing is gone, so the only thing that can still say whose it is
  // is the environment. Today one reaches it by inheritance — the crossing carries `$SKEIN_HOME`
  // and `$SKEIN_FLEET_ROOT` down from this suite's server, measured on the running stand-in — and
  // inheritance through `nsenter` is the run's to lose, not this fixture's to rely on: the tmux
  // measured for SKEIN-990 carried no `$CARGO_MANIFEST_DIR` at all, because what started it handed
  // it a curated environment. The same argument as `SKEIN_TEST_WORKTREE` in `lift.mjs`, one
  // variable over: state the tie rather than borrow it, so the leak check can put this process in
  // its fixture's cohort whatever the crossing decides to carry.
  //
  // `export` and not an interpolation: the path is then in the environment `exec` keeps, rather
  // than in an argument list it replaces (SKEIN-861).
  writeExecutable(stub, `#!/bin/sh
export SKEIN_TEST_FIXTURE='${root}'
printf '%s\n' "$*" >> ${stalls}
case "$*" in *"cat > "*skein-stall*) /usr/bin/bash "$@"; exec sleep 60 ;; esac
exec /usr/bin/bash "$@"
`);

  const box = await boxlikeNamespace(root, { from: boxbin, to: stallDir });

  // Stamped, because an unstamped record is not a placed box any more — it is a box whose address
  // skein refuses to use, and a fixture that left this off would be testing the refusal.
  fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({
    sandbox: "skein-fleet", ns_pid: box.ns_pid,
    home: path.join(root, "boxhome"), tree: ws,
    sock: path.join(root, "fleet", BOX, "session.sock"),
    generation: box.generation, ns_start: box.ns_start,
  }));
  return { root, ws, home, stalls, stub, boxlike: box.child };
}

// Wait for the PTY's recording to stop growing, so a check reads all of a paste rather than the
// front of one. Bounded: a handover that never arrives has to fail the check, not hang the suite.
async function settled(rec, ms = 1200) {
  let last = -1;
  for (let i = 0; i < ms / 100; i++) {
    await new Promise(r => setTimeout(r, 100));
    const now = fs.statSync(rec).size;
    if (now > 0 && now === last) break;
    last = now;
  }
  return fs.readFileSync(rec, "latin1");
}

// Would a second lane asking for this exact port be given it? Answered by trying to take it, which
// is the only answer that does not depend on timing. Node sets `SO_REUSEADDR` on a listener by
// default, and on Linux that skips the TIME_WAIT wait without letting two live listeners share a
// port — measured, not assumed: with a `skein-server` holding an inherited socket, this returns
// `EADDRINUSE`.
const whoeverAsksNext = wanted => new Promise(res => {
  const rival = createServer();
  rival.once("error", e => res(e.code));
  rival.listen(wanted, "127.0.0.1", () => rival.close(() => res("bound")));
});

const fx = await fixture();
const rec = path.join(fx.root, "pty-input.bin");
fs.writeFileSync(rec, "");
const door = await openDoor();
const port = door.port;
const whileTheSuiteHoldsIt = await whoeverAsksNext(port);
// A door opened and let go of with nobody behind it. It is the control on the two probes either
// side of the handover: without a port that really is free, a probe that answered `EADDRINUSE` to
// everything — a typo in the port, a rival that never listens — would pass them both.
const spare = await openDoor();
spare.close();
const whenNobodyHoldsIt = await whoeverAsksNext(spare.port);
const base = `http://127.0.0.1:${port}`;
// No `token`: this fixture runs with `SKEIN_NO_API_AUTH`, so the readiness poll carries no bearer
// either. 150 attempts rather than 100 because this suite's server starts a tmux session as it
// comes up.
const { log } = await startServer({
  door,
  tries: 150,
  env: {
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    // No credential, so the server clock's check below can ask the upload route from node, which
    // has no cookie; the page's own credential is smoke.mjs's, where it is real.
    SKEIN_NO_API_AUTH: "1",
    // The fake PTY. `stty raw -echo` first, so the tty's line discipline neither buffers the paste
    // until a newline (there is no newline — an attach deliberately does not press Enter) nor
    // echoes it back; then everything typed at the terminal is appended to a file we can read.
    // READY is how the test knows `stty` has already run, rather than racing it.
    SKEIN_ATTACH_CMD: `stty raw -echo; printf READY; cat >> ${rec}`,
    // The deadline under test, shortened so driving it costs five seconds instead of a minute.
    // Longer than `ATTACH_SLOW_MS`, deliberately: the page's "still uploading…" has to fire while
    // the request is genuinely outstanding, which is the only condition it exists for.
    SKEIN_UPLOAD_STALL_MS: String(STALL_MS),
  },
});
const onceTheServerHasIt = await whoeverAsksNext(port);
const dropped = new Set();   // the batch dirs this run made in the real /tmp, to take away again

try {
  // 0. Not about attaching — about the harness every server-driving suite here runs on. `openDoor`
  //    (lift.mjs) replaced a helper that bound :0, read the number the kernel chose and CLOSED,
  //    leaving the port free for a second lane to be handed while this one was still starting its
  //    server. `lanes()` in `tests/browser_suites.rs` runs the suites several at a time, so that
  //    gap was a real collision (SKEIN-443). The property being asserted is not "collisions got
  //    rarer": it is that the port is bound CONTINUOUSLY, by this process and then by the server,
  //    so there is no instant at which it could be given away.
  t.check(
    "the port a suite's server is given is never free for a second lane to be handed",
    { whileTheSuiteHoldsIt, onceTheServerHasIt, whenNobodyHoldsIt },
    { whileTheSuiteHoldsIt: "EADDRINUSE", onceTheServerHasIt: "EADDRINUSE", whenNobodyHoldsIt: "bound" },
  );

  // The page, and every terminal socket it opens, passed through to the real server. `hold`, when
  // set, keeps the next one from reaching the server until it settles.
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(8000);
  page.seen = erring(page, { say: (kind, what) => `${kind}: ${what}` });
  const sockets = [];
  let hold = null;
  await page.routeWebSocket(/\/api\/boxes\/[^/]+\/terminal/, async ws => {
    sockets.push(ws);
    const waitFor = hold;
    if (waitFor) await waitFor;
    ws.connectToServer();
  });
  // Every sentence the page puts on the box's attach line, in order, as it puts them.
  await page.addInitScript(() => {
    window.__said = [];
    new MutationObserver(() => {
      const el = document.getElementById("boxattach");
      const text = el && !el.hidden ? el.textContent : "";
      if (text && text !== window.__said.at(-1)) window.__said.push(text);
    }).observe(document, { subtree: true, childList: true, characterData: true, attributes: true });
  });
  const said = () => page.evaluate(() => window.__said.slice());
  const until = async (f, ms = 10000) => {
    for (const end = Date.now() + ms; Date.now() < end;) { if (await f()) return true; await page.waitForTimeout(100); }
    return !!(await f());
  };
  // What the agent's terminal shows (box.js's `terms`).
  const screen = () => page.evaluate(box => {
    const s = terms.get(box);
    if (!s) return "";
    const buf = s.term.buffer.active, out = [];
    for (let i = 0; i < buf.length; i++) out.push(buf.getLine(i).translateToString(true));
    return out.join("\n");
  }, BOX);
  const attach = async name => {
    const chooser = page.waitForEvent("filechooser");
    await page.locator("#boxattachbtn").click();
    await (await chooser).setFiles({ name, mimeType: "image/png", buffer: Buffer.from(bytes) });
  };
  const pathIn = text => (text.match(/\/tmp\/skein-drop-[^\s]+/) || [""])[0];
  const keep = p => { if (p) dropped.add(p.split("/").slice(0, 3).join("/")); };
  const bytes = new Uint8Array(1024).fill(7);

  await page.goto(`${base}/`, { waitUntil: "domcontentloaded" });
  if (!(await until(() => page.evaluate(box => NX.boxes.some(b => b.name === box), BOX)))) throw new Error("the box is not on the page's board");
  await page.keyboard.press("Control+k");
  if (!(await until(() => page.locator("#pal.open").isVisible()))) throw new Error("the palette did not open");
  await page.keyboard.type(BOX);
  await page.keyboard.press("Enter");
  if (!(await until(async () => (await screen()).includes("READY")))) throw new Error(`the agent's terminal never said READY; it shows ${JSON.stringify(await screen())}; the page is at ${JSON.stringify(await page.evaluate(() => [NX.place, NX.box, NX.boxes.map(b => b.name), [...terms.keys()]]))}, ${sockets.length} terminal sockets`);

  await attach("shot.png");
  if (!(await until(async () => (await said()).some(m => m.startsWith("attached → "))))) throw new Error(`the page said ${JSON.stringify(await said())}`);
  const arrived = await settled(rec);
  const attached = (await said()).find(m => m.startsWith("attached → ")) || "";
  const inBox = pathIn(attached);
  keep(inBox);

  // 1. The half that was never broken, pinned so a change to the upload cannot quietly move the
  //    file out from under a path the agent has already been given.
  t.check(
    "the upload puts the file in the box at the path the cockpit reports",
    { named: !!inBox, exists: fs.existsSync(inBox), size: fs.existsSync(inBox) ? fs.statSync(inBox).size : 0 },
    { named: true, exists: true, size: 1024 },
  );

  // 2. The whole of SKEIN-267: did the path actually reach the PTY? Asked as three facts, so a
  //    failure says WHICH part went — an opening marker that stopped arriving and a path that arrived
  //    under another name are different bugs.
  const open = "\x1b[200~", close = "\x1b[201~";
  const between = arrived.slice(arrived.indexOf(open) + open.length, arrived.indexOf(close));
  t.check(
    "a live terminal receives the attached path, wrapped in paste markers",
    { opens: arrived.startsWith(open), path: between, closes: arrived.includes(close) },
    { opens: true, path: inBox, closes: true },
  );

  // 3. The separating space is a keystroke AFTER the closing marker. Inside the paste it becomes part
  //    of the pasted text, and a provider matching "this paste is a path" stops recognising it.
  t.check(
    "the separating space follows the paste instead of being inside it",
    { insideThePaste: between.endsWith(" "), afterTheMarker: arrived.endsWith(close + " ") },
    { insideThePaste: false, afterTheMarker: true },
  );

  // 4. An attach hands the agent a path; it does not decide that the reader is finished typing. A
  //    stray `\r` would submit whatever else is in the composer.
  t.check(
    "an attach never presses Enter on the reader's behalf",
    { submits: arrived.includes("\r"), newline: arrived.includes("\n") },
    { submits: false, newline: false },
  );

  // 5-6. The reported bug. The terminal ends as skein ends one with nothing to reconnect to, so the
  //    page leaves it dead; the attach reconnects it, and the new socket is held from the server
  //    until the upload has answered. Until it reaches the server nothing has reached the PTY, and
  //    the page must not say "attached →"; once it does, the handover it waited with arrives.
  fs.writeFileSync(rec, "");
  sockets.at(-1).close({ code: 4001, reason: "the test ended it" });
  if (!(await until(() => page.evaluate(box => !!terms.get(box)?.dead, BOX)))) throw new Error("the terminal did not end");
  let release;
  hold = new Promise(res => { release = res; });
  const before = (await said()).length;
  const socketsBefore = sockets.length;
  await attach("shot.png");
  const waiting = async () => (await said()).slice(before).find(m => m.includes("it is in the box at /tmp/skein-drop-")) || "";
  await until(async () => !!(await waiting()));
  const stranded = await waiting();
  const strandedPath = pathIn(stranded);
  keep(strandedPath);
  t.check(
    "a terminal that has dropped is never reported as having received the attachment",
    { claimsAttached: (await said()).slice(before).some(m => m.startsWith("attached → ")), saysWhereItIs: !!strandedPath,
      reconnected: sockets.length > socketsBefore, reachedThePty: (await settled(rec, 600)).length > 0 },
    { claimsAttached: false, saysWhereItIs: true, reconnected: true, reachedThePty: false },
  );
  hold = null;
  release();
  await until(async () => (await said()).slice(before).some(m => m.startsWith("attached → ")));
  t.check(
    "a reconnected terminal receives the handover the dropped one could not take",
    { reachedThePty: (await settled(rec)).endsWith(`\x1b[200~${strandedPath}\x1b[201~ `),
      nowClaimsAttached: (await said()).at(-1) === `attached → ${strandedPath}` },
    { reachedThePty: true, nowClaimsAttached: true },
  );

  // ---- SKEIN-269: a slow upload says so, and the server says what it spent ----------------------

  // 8. The server answers with its own clock beside the path. Without it the browser can measure
  //    only click-to-answer, which counts time the request spent queued in the browser BEFORE it was
  //    sent, so a browser-side delay and a box-side one would give the same number (the sentence it
  //    makes is `attachWaitWord`'s, cockpit/test/attach.test.mjs).
  const timed = await (async () => {
    const r = await fetch(`${base}/api/boxes/${BOX}/upload`, {
      method: "POST", headers: { "Content-Type": "image/png", "X-Skein-Drop": "timed-1",
                                 "X-Skein-Name": "clocked.png" }, body: bytes });
    return r.json();
  })();
  keep(timed.path);
  t.check(
    "an upload answers with the server's own clock, phase by phase",
    { path: !!timed.path, phases: timed.ms ? Object.keys(timed.ms).sort().join(",") : "none",
      totalIsANumber: typeof (timed.ms || {}).total === "number",
      totalCoversItsPhases: !!timed.ms && timed.ms.total >= timed.ms.chose + timed.ms.body + timed.ms.verdict },
    { path: true, phases: "body,chose,total,verdict", totalIsANumber: true, totalCoversItsPhases: true },
  );

  // 10-13. A box that takes the bytes and never confirms, attached to from the page, and asserted
  //     four ways. The crossing skein spawns, `nsenter` into the box, is refused inside the stall
  //     budget, and the page said it was still going meanwhile.
  //
  //     Where the stalled write put its file, read from the crossing the stub recorded: it is the
  //     path `drop_dest` chose, quoted as skein quoted it.
  const stalledPath = () => {
    const log = fs.existsSync(fx.stalls) ? fs.readFileSync(fx.stalls, "utf8") : "";
    return (log.match(/cat > '?(\/tmp\/skein-drop-[^'\s]+\/skein-stall\.png)/) || [])[1] || "";
  };
  const stalledFile = () => {
    const at = stalledPath();
    return { named: !!at, exists: !!at && fs.existsSync(at), size: at && fs.existsSync(at) ? fs.statSync(at).size : 0 };
  };
  const partial = { during: null, after: null };
  // Watched WHILE the upload is outstanding, because that is the only window the stand-in exists
  // in: skein kills the process it spawned the moment the stall budget runs out. Asked through
  // `sighting`, which answers which SURFACE the name was on and never hands back any of the
  // environment it read.
  const standInSeen = (async () => {
    // What the stub SAYS, read back out of the stub this fixture wrote rather than named here, for
    // the reason `fleetPathDirs` derives `FLEET_PATH`: a name written in two places is a name that
    // is right in one of them. Asked for as a whole assignment, so the answer is about the variable
    // the stub exported and not the `$SKEIN_HOME` the crossing carries down from the server.
    const said = /^export ([A-Za-z_][A-Za-z0-9_]*)=/m.exec(fs.readFileSync(fx.stub, "utf8"));
    const stated = said ? `${said[1]}=${fx.root}` : null;
    const until = Date.now() + STALL_MS * 3;
    let last = "<no `sleep 60` was ever seen>";
    while (Date.now() < until) {
      for (const p of processes()) {
        if (p.args !== "sleep 60") continue;
        const where = sighting(p, fx.root);
        if (where) {
          // The stand-in exists only once the write has run, so this is when the partial is there
          // to be seen: the presence check 13's absence is measured against.
          partial.during = stalledFile();
          return { argv: p.args, where,
            stated: stated ? sighting(p, stated) : "the stub exports no variable at all" };
        }
        last = "a `sleep 60` naming no fixture on either surface";
      }
      // No gap between sweeps: one pass over every readable environment is 100ms to over a second
      // under load (harness/leaks.mjs), and the window is the five-second stall budget.
      await new Promise(setImmediate);
    }
    return { argv: last, where: null, stated: null };
  })();
  const stallFrom = (await said()).length;
  const began = Date.now();
  await attach("skein-stall.png");
  const refusalOf = async () => (await said()).slice(stallFrom).find(m => m.startsWith("attach failed:")) || "";
  await until(async () => !!(await refusalOf()), STALL_MS * 3);
  const stalledFor = Date.now() - began;
  const standIn = await standInSeen;
  const refusal = await refusalOf();
  const stallSaid = (await said()).slice(stallFrom);
  partial.after = stalledFile();
  keep(stalledPath());

  // 10. The fixture's own integrity, asserted instead of assumed (SKEIN-859): the checks below are
  //     about a box that will NOT confirm, and worth nothing if the stub was never the program the
  //     crossing ran. The presence this absence is measured against is check 1, in this same run.
  const crossings = fs.existsSync(fx.stalls) ? fs.readFileSync(fx.stalls, "utf8") : "";
  t.check(
    "the box that stalls is the program the crossing ran, not a stub the pin left unreachable",
    { ranTheStub: crossings.length > 0, sawTheStalledWrite: /skein-stall/.test(crossings) },
    { ranTheStub: true, sawTheStalledWrite: true },
  );

  // 10b. And the stand-in that box leaves says WHOSE it is (SKEIN-994). After `exec sleep 60` its
  //     argv is two words, so the environment is the only surface left; the fixture IS named on it;
  //     and by the assignment the stub itself exported. Delete that `export` from the stub and this
  //     reads `stated: "the stub exports no variable at all"`.
  t.check(
    "the stalling box's stand-in says which fixture it belongs to, though exec took its argv",
    standIn,
    { argv: "sleep 60", where: "environment", stated: "environment" },
  );

  // 11. The refusal itself: a word, and inside the budget.
  t.check(
    "a box that stops confirming is refused within the stall budget, not waited out",
    { gaveUpWithin: stalledFor < STALL_MS * 3, saysNothingMoved: /did not finish within/.test(refusal),
      namesTheBudget: refusal.includes(`${STALL_MS / 1000}s`), stillClaimedSuccess: stallSaid.some(m => m.startsWith("attached → ")) },
    { gaveUpWithin: true, saysNothingMoved: true, namesTheBudget: true, stillClaimedSuccess: false },
  );

  // 12. While it was outstanding the page said so, instead of leaving one "uploading…" on screen: a
  //     reader with nothing moving in front of them presses the thing again.
  t.check(
    "an upload that has not answered says it is still going, and that clicking again will not help",
    { saidStillGoing: stallSaid.some(m => m.startsWith("still uploading skein-stall.png")),
      namesTheBox: stallSaid.some(m => m.includes(`no answer from ${BOX} yet`)),
      talksTheReaderDown: stallSaid.some(m => m.includes("attaching it again will not make this one faster")) },
    { saidStillGoing: true, namesTheBox: true, talksTheReaderDown: true },
  );

  // 13. And what it leaves in the box (SKEIN-319): every byte reached the drop path and the box never
  //     confirmed, so the reader was told the attach failed, and the file at that path must go.
  //     Take the `discard_partial` out of `stream_upload`'s `finish` arm and `after` reads
  //     `{ named: true, exists: true, size: 1024 }`.
  t.check(
    "a write the box never confirms leaves nothing at the drop path once it is refused",
    partial,
    { during: { named: true, exists: true, size: 1024 }, after: { named: true, exists: false, size: 0 } },
  );

  page.seen.sayBlips();
  t.check("the page raised no errors", page.seen.errors.slice(0, 5), []);
  await page.unrouteAll({ behavior: "ignoreErrors" });
  await browser.close();
} catch (e) {
  // A suite that could not run is a failure, not a silence — `t.done()` exits 0 on an empty ledger,
  // so the failure has to be recorded in the ledger rather than beside it.
  console.error(`\nserver said:\n${log()}`);
  t.check("the attach suite could run at all", String(e.message || e), "it ran");
} finally {
  fx.boxlike.kill("SIGKILL");
  // After everything this suite started has stopped, not beside a bare `srv.kill()` (SKEIN-1123).
  stopThenRemove([fx.root], { record: (name, left) => t.check(name, left, []) });
  // `drop_dest` writes to /tmp/skein-drop-<batch> — the box's /tmp, which on this machine is this
  // machine's. Take away exactly what this run made, named from the path the server returned.
  for (const dir of dropped) if (dir.startsWith("/tmp/skein-drop-")) fs.rmSync(dir, { recursive: true, force: true });
}

t.done();

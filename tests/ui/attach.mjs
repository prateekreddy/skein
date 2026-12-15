// Does an attached file reach the AGENT, or only the box?
//
// Those are two different journeys and only the first one had a test. An owner attached the same
// screenshot five times on 2026-08-25; all five uploads worked — `/tmp/skein-drop-mt8c64ue-0` and
// four siblings, 76628 bytes each — and the agent in that box received nothing at all: no
// `[Image #N]`, no path, no text. The image was found by looking on disk. The cockpit said
// "attached →" every time (SKEIN-267).
//
// So the half that breaks is the HANDOVER: `attachFiles` (src/web/next/box-attach.js, served in
// src/web/next.html since SKEIN-1721 moved it to /next) uploads the file, then
// writes the in-box path into the box's terminal as a bracketed paste over the session WebSocket.
// Nothing anywhere proved those bytes arrive, and the toast that says they did is written after a
// `send()` whose outcome nobody reads.
//
// This runs the page's own `attachFiles` — lifted, not re-implemented — against a real
// `skein-server`, a real upload, a real terminal WebSocket and a real PTY, and then reads what the
// PTY actually received. The PTY is a `cat` in raw mode, so what lands in that file is exactly what
// a provider's TUI would have been handed.
//
// It also drives the second defect the same reproduction found (SKEIN-269): an upload that has not
// progressed used to look exactly like one that is working — one "uploading…" toast and then
// nothing, for as long as it took — and neither end of the wire was measured, so which end held it
// could only be guessed at. Both are checked here against a box that really does stop reading.
//
//   node tests/ui/attach.mjs
//
// Needs node and nothing else — no chromium — so it runs in a box, where the attach path is used.
import { createServer } from "node:net";
import fs from "node:fs";
import path from "node:path";
import { boxlikeNamespace, fixtureRoot, freshFixture, grab, harness, nextPage, openDoor } from "./lift.mjs";
import { attachHandover, attachWaitWord } from "../../cockpit/src/attach.mjs";
import { processes, sighting } from "./harness/leaks.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const BOX = "attach-box";
// The page's name for the box's agent terminal (`attachSid`, box-attach.js).
const SID = `agent:${BOX}`;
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
// read it, which is the whole point of the suite.
//
// The stub survives for one job it can still do: `SKEIN_LS_CMD` is its own seam and still runs it.
async function fixture() {
  const root = freshFixture(fixtureRoot(), "skein-attach");
  const ws = path.join(root, "workspace");
  const home = path.join(root, "home");
  fs.mkdirSync(ws, { recursive: true });
  fs.mkdirSync(path.join(home, "places"), { recursive: true });
  fs.mkdirSync(path.join(root, "boxhome"), { recursive: true });
  fs.mkdirSync(path.join(root, "fleet", BOX), { recursive: true });
  fs.writeFileSync(path.join(root, "sandboxes.json"), "{}");
  // The box's registry entry, in its own reports under the fleet root (SKEIN-1948). Its checkout is
  // its placement record's (SKEIN-1954).
  fs.mkdirSync(path.join(root, "fleet", ".skein", "reports", BOX), { recursive: true });
  fs.writeFileSync(path.join(root, "fleet", ".skein", "reports", BOX, "registry.json"),
    JSON.stringify({ branch: "main", lastSeen: new Date().toISOString() }));
  fs.writeFileSync(path.join(home, "config.json"), "{}");
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  const sbx = path.join(bin, "sbx");
  writeExecutable(sbx, `#!/usr/bin/env bash
case "$1" in
  ls) echo '[{"name":"${BOX}","status":"running","agent":"claude","workspace":"${ws}"}]'; exit 0 ;;
esac
exit 0
`);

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
  return { root, ws, home, sbx, stalls, stub, boxlike: box.child };
}

// The page's world, cut down to exactly what `attachFiles` touches: the functions are lifted from
// the built /next page, and what they reach outside themselves is passed in. Its terminals are
// `attachTermOf(sid)`, so a real WebSocket in `sessions` is a real terminal; what it says is
// `attachSay`. The two leaf functions are the bundle's, imported from the module they are built from.
function pageWorld(base, sid, sessions) {
  const said = [], copied = [];
  const body = `
    let attachSeq = 0;
    // The queue is the PAGE's, keyed by sid — a handover parked on a session object goes into the
    // bin with it when the terminal reconnects (SKEIN-267), so the world has to hold the real one.
    const attachWaiting = new Map();
    ${grab("concatBytes", nextPage)}
    ${grab("flushAttach", nextPage)}
    ${grab("ATTACH_SLOW_MS", nextPage)}
    ${grab("uploadOne", nextPage)}
    ${grab("attachFiles", nextPage)}
    return { attachFiles, flushAttach, attachWaiting, ATTACH_SLOW_MS };
  `;
  const made = new Function("attachSay", "attachTerminal", "attachTermOf", "attachCopy", "attachWaitWord", "attachHandover",
    "fetch", "TextEncoder", body)(
    (_box, m) => said.push(m),
    () => sid,
    s => sessions.get(s),
    text => { copied.push(text); },
    attachWaitWord,
    attachHandover,
    // The page's fetch is same-origin and relative; node's has no origin to be same as.
    (url, opt) => fetch(base + url, opt),
    TextEncoder,
  );
  return { attachFiles: made.attachFiles, flushAttach: made.flushAttach,
           attachWaiting: made.attachWaiting, attachDelayWord: (w, s) => attachWaitWord(w, s, made.ATTACH_SLOW_MS),
           slowMs: made.ATTACH_SLOW_MS, said, copied };
}

// A terminal the way the page opens one, resolved when the PTY behind it is in raw mode.
function openTerminal(port) {
  const ws = new WebSocket(`ws://127.0.0.1:${port}/api/boxes/${BOX}/terminal?agent=claude`);
  ws.binaryType = "arraybuffer";
  let seen = "";
  const ready = new Promise((res, rej) => {
    const timer = setTimeout(() => rej(new Error(`the PTY never said READY; it said ${JSON.stringify(seen)}`)), 15000);
    ws.addEventListener("message", e => {
      seen += typeof e.data === "string" ? e.data : new TextDecoder().decode(new Uint8Array(e.data));
      if (seen.includes("READY")) { clearTimeout(timer); res(); }
    });
  });
  const open = new Promise(res => ws.addEventListener("open", res));
  return { ws, opened: open.then(() => ready) };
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
    SKEIN_REGISTRY: path.join(fx.root, "sandboxes.json"),
    SKEIN_LS_CMD: `${fx.sbx} ls --json`,
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    // The one deviation from what a browser does. A browser authenticates with the `HttpOnly`
    // cookie it got from `?t=`, and node's WebSocket can set neither a cookie nor a header — so a
    // suite that insisted on the real credential could not open a terminal at all. The auth path
    // itself is covered by `smoke.mjs`, in a browser, where it is real.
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

  const term = openTerminal(port);
  await term.opened;
  const sessions = new Map([[SID, { ws: term.ws, box: BOX, kind: "agent" }]]);
  const w = pageWorld(base, SID, sessions);

  const bytes = new Uint8Array(1024).fill(7);
  await w.attachFiles(BOX, [{ rel: "shot.png", file: new File([bytes], "shot.png", { type: "image/png" }) }], 1);
  const arrived = await settled(rec);

  // What the page told the reader, and where it says the file is. Both halves matter: the path in
  // the toast is the only thing a reader can hand to an agent by mouth when the rest fails.
  const attached = w.said.find(m => m.includes("/tmp/skein-drop-")) || "";
  const inBox = (attached.match(/\/tmp\/skein-drop-[^\s]+/) || [""])[0];
  if (inBox) dropped.add(inBox.split("/").slice(0, 3).join("/"));

  // 1. The half that was never broken, pinned so a change to the upload cannot quietly move the
  //    file out from under a path the agent has already been given.
  t.check(
    "the upload puts the file in the box at the path the cockpit reports",
    { named: !!inBox, exists: fs.existsSync(inBox), size: fs.existsSync(inBox) ? fs.statSync(inBox).size : 0 },
    { named: true, exists: true, size: 1024 },
  );

  // 2. The half nothing checked, and the whole of SKEIN-267: did the path actually reach the PTY?
  //    Asked as three facts rather than as one byte-for-byte comparison, so a failure says WHICH part
  //    went — an opening marker that stopped arriving and a path that arrived under another name are
  //    different bugs, and a single `got !== want` would report them identically.
  const open = "\x1b[200~", close = "\x1b[201~";
  const between = arrived.slice(arrived.indexOf(open) + open.length, arrived.indexOf(close));
  t.check(
    "a live terminal receives the attached path, wrapped in paste markers",
    { opens: arrived.startsWith(open), path: between, closes: arrived.includes(close) },
    { opens: true, path: inBox, closes: true },
  );

  // 3. The separating space is a keystroke AFTER the closing marker. Inside the paste it becomes part
  //    of the pasted text, and a provider matching "this paste is a path" stops recognising it — a
  //    move of one character that no check on the path itself would notice.
  t.check(
    "the separating space follows the paste instead of being inside it",
    { insideThePaste: between.endsWith(" "), afterTheMarker: arrived.endsWith(close + " ") },
    { insideThePaste: false, afterTheMarker: true },
  );

  // 4. An attach hands the agent a path; it does not decide that the reader is finished typing. A
  //    stray `\r` here would submit whatever else is in the composer, which is somebody else's turn.
  t.check(
    "an attach never presses Enter on the reader's behalf",
    { submits: arrived.includes("\r"), newline: arrived.includes("\n") },
    { submits: false, newline: false },
  );

  // 5. The reported bug, as a check. A terminal whose socket has gone is not a terminal, and the one
  //    thing the reader must not be told is that the file was attached.
  fs.writeFileSync(rec, "");
  const gone = openTerminal(port);
  await gone.opened;
  gone.ws.close();
  await new Promise(r => setTimeout(r, 300));
  const dead = new Map([[SID, { ws: gone.ws, box: BOX, kind: "agent", dead: true }]]);
  const w2 = pageWorld(base, SID, dead);
  await w2.attachFiles(BOX, [{ rel: "shot.png", file: new File([bytes], "shot.png", { type: "image/png" }) }], 1);
  const stranded = w2.said[w2.said.length - 1];
  const strandedPath = (stranded.match(/\/tmp\/skein-drop-[^\s]+/) || [""])[0];
  if (strandedPath) dropped.add(strandedPath.split("/").slice(0, 3).join("/"));
  t.check(
    "a terminal that has dropped is never reported as having received the attachment",
    { claimsAttached: /attached →/.test(stranded), saysWhereItIs: stranded.includes(strandedPath),
      stillHeld: w2.attachWaiting.has(SID), reachedThePty: (await settled(rec, 600)).length > 0 },
    { claimsAttached: false, saysWhereItIs: true, stillHeld: true, reachedThePty: false },
  );

  // 6. And it is not lost: the payload waits by sid, so the socket a reconnect opens still gets it —
  //    and "attached →" is said then, when it has become true, rather than before.
  fs.writeFileSync(rec, "");
  const back = openTerminal(port);
  await back.opened;
  dead.set(SID, { ws: back.ws, box: BOX, kind: "agent" });
  w2.flushAttach(SID);
  t.check(
    "a reconnected terminal receives the handover the dropped one could not take",
    { reachedThePty: await settled(rec), nowClaimsAttached: /attached →/.test(w2.said[w2.said.length - 1]) },
    { reachedThePty: `\x1b[200~${strandedPath}\x1b[201~ `, nowClaimsAttached: true },
  );
  back.ws.close();

  // 7. With no terminal at all there is nothing to deliver to, and the clipboard is not an answer on
  //    a phone or a second machine. The sentence has to carry the path.
  const w3 = pageWorld(base, SID, new Map());
  await w3.attachFiles(BOX, [{ rel: "shot.png", file: new File([bytes], "shot.png", { type: "image/png" }) }], 1);
  const orphan = w3.said[w3.said.length - 1];
  const orphanPath = (orphan.match(/\/tmp\/skein-drop-[^\s]+/) || [""])[0];
  if (orphanPath) dropped.add(orphanPath.split("/").slice(0, 3).join("/"));
  t.check(
    "with no terminal open the toast still says where in the box the file is",
    { namesThePath: !!orphanPath && orphan.includes(orphanPath), alsoCopied: w3.copied.length },
    { namesThePath: true, alsoCopied: 1 },
  );

  // ---- SKEIN-269: a slow upload says so, and the two clocks say which end was slow -------------

  // 8. The server answers with its own clock beside the path. Without it the browser can measure
  //    only click-to-answer, which counts time the request spent queued in the browser BEFORE it was
  //    sent — so a browser-side delay and a box-side one produce the identical number, and the
  //    original report could do nothing with five drop directories but list two suspects.
  const w4 = pageWorld(base, SID, new Map());
  const timed = await (async () => {
    const r = await fetch(`${base}/api/boxes/${BOX}/upload`, {
      method: "POST", headers: { "Content-Type": "image/png", "X-Skein-Drop": "timed-1",
                                 "X-Skein-Name": "clocked.png" }, body: bytes });
    return r.json();
  })();
  if (timed.path) dropped.add(timed.path.split("/").slice(0, 3).join("/"));
  t.check(
    "an upload answers with the server's own clock, phase by phase",
    { ok: timed.ok, phases: timed.ms ? Object.keys(timed.ms).sort().join(",") : "none",
      totalIsANumber: typeof (timed.ms || {}).total === "number",
      totalCoversItsPhases: !!timed.ms && timed.ms.total >= timed.ms.chose + timed.ms.body + timed.ms.verdict },
    { ok: true, phases: "body,chose,total,verdict", totalIsANumber: true, totalCoversItsPhases: true },
  );

  // 9. And the comparison the pair exists for, checked on the owner's own numbers: 07:21:08.870Z
  //    clicked, 07:29:39.957 written — 511s of waiting. Which end held it is a different answer
  //    depending only on what the server says it spent, and that is the whole discriminator.
  t.check(
    "the two clocks name which end of the wire held the upload",
    { browserQueue: w4.attachDelayWord(511087, 1600),
      theBox: w4.attachDelayWord(511087, 509000),
      olderSkeinWithNoClock: w4.attachDelayWord(511087, -1),
      quickEnoughToSayNothing: w4.attachDelayWord(120, 90) },
    { browserQueue: " — 511.1s, of which the box took 1.6s: the rest went before the request left this browser",
      theBox: " — 511.1s, and 509.0s of it was the box",
      olderSkeinWithNoClock: " — 511.1s, and this skein does not say where it went",
      quickEnoughToSayNothing: "" },
  );

  // 10-12. The host half of the done-when, driven once and asserted three ways: a box that takes
  //     the bytes and never confirms is refused with a word, inside the stall budget. This path —
  //     the crossing skein spawns, `nsenter` into the box — had NO deadline at all, so the request
  //     sat for as long as the process lived and the reader saw "uploading…" for all of it. (It was
  //     `sbx exec -i` when this was written; there has been no `sbx` hop since SKEIN-576.)
  const w5 = pageWorld(base, SID, new Map());
  const began = Date.now();
  // Where the stalled write put its file, read from the crossing the stub recorded rather than
  // rebuilt from the page's batch id: it is the path `drop_dest` chose, quoted as skein quoted it.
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
  // in: skein kills the process it spawned the moment the stall budget runs out, so by the checks
  // below there is nothing left to ask. Asked through `sighting`, which answers which SURFACE the
  // name was on and never hands back any of the environment it read.
  const standInSeen = (async () => {
    // What the stub SAYS, read back out of the stub this fixture wrote rather than named here —
    // the derivation `fleetPathDirs` makes of `FLEET_PATH`, for its reason: a name written in two
    // places is a name that is right in one of them. It is asked for as a whole assignment, so the
    // answer is about the variable the stub exported and not about the `$SKEIN_HOME` the crossing
    // happens to carry down from the server today, which names the same directory.
    const said = /^export ([A-Za-z_][A-Za-z0-9_]*)=/m.exec(fs.readFileSync(fx.stub, "utf8"));
    const stated = said ? `${said[1]}=${fx.root}` : null;
    const until = Date.now() + STALL_MS * 3;
    let last = "<no `sleep 60` was ever seen>";
    while (Date.now() < until) {
      for (const p of processes()) {
        if (p.args !== "sleep 60") continue;
        const where = sighting(p, fx.root);
        if (where) {
          // The stand-in only exists once the write has run, so this is the moment the partial is
          // there to be seen: the presence check 13's absence is measured against.
          partial.during = stalledFile();
          return { argv: p.args, where,
            stated: stated ? sighting(p, stated) : "the stub exports no variable at all" };
        }
        last = "a `sleep 60` naming no fixture on either surface";
      }
      // No gap between sweeps, and the sweep itself is the pace. The window this looks into is the
      // stall budget — five seconds — while one pass over every readable environment on the box is
      // 100-300ms quiet and over a second under the load of a whole `cargo test` (measured, see
      // `harness/leaks.mjs`), so a sleep here would spend a third of the attempts there are to
      // have. The loop returns the moment it finds the process, which is what it costs in practice.
      await new Promise(setImmediate);
    }
    return { argv: last, where: null, stated: null };
  })();
  await w5.attachFiles(BOX, [{ rel: "skein-stall.png", file: new File([bytes], "skein-stall.png", { type: "image/png" }) }], 1);
  const stalledFor = Date.now() - began;
  const standIn = await standInSeen;
  const refusal = w5.said.find(m => m.startsWith("attach failed:")) || "";
  partial.after = stalledFile();
  if (stalledPath()) dropped.add(stalledPath().split("/").slice(0, 3).join("/"));

  // 10. The fixture's own integrity, asserted instead of assumed — and the check whose absence let
  //     SKEIN-859 read as a product defect. The two checks below are about a box that will NOT
  //     confirm, and they are worth nothing if the box they drove confirmed normally because the
  //     stub was never the program the crossing ran. There is no way to tell those apart from the
  //     outcome: a stub that is gone and a box that is quick both end in a successful write.
  //     So the stub records every crossing, and this asserts the stalling one is among them.
  //
  //     The presence this absence is measured against is check 1, in this same run: an upload to
  //     this same box, through this same crossing, IS accepted and IS at the path the toast names.
  //     Refusal here means the box did not confirm, not that uploads fail.
  const crossings = fs.existsSync(fx.stalls) ? fs.readFileSync(fx.stalls, "utf8") : "";
  t.check(
    "the box that stalls is the program the crossing ran, not a stub the pin left unreachable",
    { ranTheStub: crossings.length > 0, sawTheStalledWrite: /skein-stall/.test(crossings) },
    { ranTheStub: true, sawTheStalledWrite: true },
  );

  // 10b. And the stand-in that box leaves says WHOSE it is (SKEIN-994). After `exec sleep 60` its
  //     arguments are two words and the crossing that held the fixture name is gone, so a leak
  //     check meeting it has only "a test process whose parent has died" to go on — which is what
  //     a healthy stand-in of a suite that is still running looks like too (SKEIN-990), and what
  //     `fixturesRunning` needs a fixture name to tell apart.
  //
  //     Three facts in one answer, and the third is the one this file owns. The argv really is
  //     bare, so the environment is the only surface left; the fixture IS named on it; and it is
  //     named by the assignment the stub itself exported, rather than only by the `$SKEIN_HOME`
  //     the crossing carries down from this suite's server — which names the same directory today
  //     and is the run's to lose, not this fixture's to rely on. Delete that `export` from the stub
  //     above and this reads `stated: "the stub exports no variable at all"`.
  t.check(
    "the stalling box's stand-in says which fixture it belongs to, though exec took its argv",
    standIn,
    { argv: "sleep 60", where: "environment", stated: "environment" },
  );

  // 11. The refusal itself: a word, and inside the budget.
  t.check(
    "a box that stops confirming is refused within the stall budget, not waited out",
    { gaveUpWithin: stalledFor < STALL_MS * 3, saysNothingMoved: /did not finish within/.test(refusal),
      namesTheBudget: refusal.includes(`${STALL_MS / 1000}s`), stillClaimedSuccess: /attached →/.test(w5.said.join(" ")) },
    { gaveUpWithin: true, saysNothingMoved: true, namesTheBudget: true, stillClaimedSuccess: false },
  );

  // 12. And while it was outstanding the page said so, repeatedly, instead of leaving one
  //     "uploading…" on screen. This is the sentence whose absence turned one attach into five: a
  //     reader with nothing moving in front of them presses the thing again.
  t.check(
    "an upload that has not answered says it is still going, and that clicking again will not help",
    { saidStillGoing: w5.said.some(m => m.startsWith("still uploading skein-stall.png")),
      namesTheBox: w5.said.some(m => m.includes(`no answer from ${BOX} yet`)),
      talksTheReaderDown: w5.said.some(m => m.includes("attaching it again will not make this one faster")) },
    { saidStillGoing: true, namesTheBox: true, talksTheReaderDown: true },
  );

  // 13. And what it leaves in the box (SKEIN-319). Every byte reached the drop path and the box
  //     never confirmed, so the reader was told the attach failed — and the file at that path must
  //     go, as it does when the body itself fails, or an agent can be pointed at it and open a file
  //     nobody vouched for. `during` is the presence, seen while the box was still not answering;
  //     `after` is the refusal's. Take the `discard_partial` out of `stream_upload`'s `finish` arm
  //     and `after` reads `{ named: true, exists: true, size: 1024 }`.
  t.check(
    "a write the box never confirms leaves nothing at the drop path once it is refused",
    partial,
    { during: { named: true, exists: true, size: 1024 }, after: { named: true, exists: false, size: 0 } },
  );

  term.ws.close();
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

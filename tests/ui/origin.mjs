// Does /next say so when it is open at an address skein refuses its terminals to (SKEIN-1822)?
//
// `from_the_cockpit` (src/bin/skein-server/door.rs) takes a change or a WebSocket only from the
// cockpit's own page: its `Origin` is the address the request was sent to, and that is loopback, the
// tailnet, or in `$SKEIN_ALLOWED_ORIGINS`. For a WebSocket the server upgrades in
// order to refuse, says why in one text frame and closes with 4003, and the page says so in the
// box's header, names the setting and the host to put in it, and offers Try again rather than
// trying by itself: the setting is read when skein-server starts, which the page cannot see.
//
// # The second origin
//
// One server, bound to loopback as always. Chromium is told that `elsewhere.test` resolves to
// 127.0.0.1 (`--host-resolver-rules`), so the same server serves the same page at an address that is
// not loopback, not the tailnet and not in the setting: a browser there sends
// `Origin: http://elsewhere.test:<port>`, exactly as one behind an unlisted proxy does. The control
// is the same box opened from http://127.0.0.1:<port> first, which attaches; without it "refused" is
// a sentence about a box that never attaches anywhere.
//
// The third page is another local server's: the same host as the cockpit on another port, which the
// browser gives the cockpit's cookie. It is handed the page's key too, which no browser would give
// it, so that where it is served from is all there is to refuse. It asks for a terminal and is
// refused; the same page's changes are `a_change_is_taken_from_the_cockpits_own_page_and_no_other` (tests/server/door.rs).
//
// # How each check was made to fail
//
// Each broken alone, the page and server rebuilt, the suite run; the checks named went red:
//
// - `termAfterClose` without its 4003 branch (cockpit/src/reconnect.mjs): "the page read the
//   refusal as this page's origin, not as a dropped connection", "it is not tried again by itself".
// - `refuse_page` answering a socket 403 too: "the server's own sentence is in the terminal", and
//   the page reads a drop again.
// - `gate` without its call to `from_the_cockpit`: "a change pressed here is refused", and "a
//   page on another port is refused a terminal".
// - `termOriginSays` without the setting's name: "the box's header says the address is refused,
//   names the setting and this page's host, and offers Try again".
//
//   node tests/ui/origin.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { ledger, seeing, settler } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";

const BOX = "origin-box";
const FLEET = "skein-origin-fleet";
const ELSEWHERE = "elsewhere.test";
const API_TOKEN = "t".repeat(64);
const SAID_BY_THE_ATTACH = "attached to the box";

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "skein-origin-ui");
  const home = path.join(root, "home");
  fs.mkdirSync(path.join(home, "places"), { recursive: true });
  fs.mkdirSync(path.join(root, "fleet"), { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({ fleet_sandbox: FLEET }));
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  // Placed, so `absent_box_reason` lets the control's attach through; unstamped, so
  // `ensure_box_session` leaves it alone (as in panecover.mjs).
  fs.writeFileSync(path.join(home, "places", `${BOX}.json`), JSON.stringify({ sandbox: FLEET, ns_pid: 0, home: "", tree: "" }));
  return { root, home, attaches: path.join(root, "attaches") };
}

const { check, results, report } = ledger();

const fx = makeFixture();
// Every attach that ran leaves a line, so "nothing ran on the refused socket" is counted on disk.
const ATTACH_CMD = `echo x >> '${fx.attaches}'; printf '${SAID_BY_THE_ATTACH}\\r\\n'; exec sleep 300`;
const attaches = () => (fs.existsSync(fx.attaches) ? fs.readFileSync(fx.attaches, "utf8").split("\n").filter(Boolean).length : 0);
const env = {
  SKEIN_HOME: fx.home,
  SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
  SKEIN_ATTACH_CMD: ATTACH_CMD,
};
// Not the operator's: a setting inherited from whoever runs this would decide the case under test.
delete process.env.SKEIN_ALLOWED_ORIGINS;
const door = await openDoor();
const port = door.port;
const server = await startServer({ door, token: API_TOKEN, env });

// And with no proxy in its environment: a box's `$HTTP_PROXY` resolves names itself, knows nothing
// of this mapping, and answered 502 for it. `--no-proxy-server` and `--proxy-bypass-list` did not
// stop that; a launch environment without the variables did (measured on a box, 2026-12-14). This
// page talks to nothing but the local server, so nothing here needs a proxy.
const noProxy = Object.fromEntries(Object.entries(process.env).filter(([k]) => !/_proxy$/i.test(k)));
const browser = await chromium.launch({ args: [`--host-resolver-rules=MAP ${ELSEWHERE} 127.0.0.1`], env: noProxy });
const noise = [];
const sockets = { "127.0.0.1": 0, [ELSEWHERE]: 0 };

async function openAt(host) {
  const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
  page.setDefaultTimeout(5000);
  page.on("pageerror", e => noise.push(`[pageerror ${host}] ${e.message}`));
  page.on("response", r => { if (r.status() >= 500) noise.push(`[${r.status()}] ${r.url()}`); });
  page.on("websocket", w => { if (w.url().includes(`/${BOX}/terminal`)) sockets[host]++; });
  await page.goto(`http://${host}:${port}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
  try {
    await page.waitForFunction(() => typeof openBox === "function" && typeof terms !== "undefined", null, { timeout: 15000 });
  } catch (e) {
    const body = await page.evaluate(() => document.body?.innerText?.slice(0, 300) || "").catch(() => "");
    throw new Error(`the page at ${host} never became the cockpit: at ${page.url()}, reading ${JSON.stringify(body)}; ${noise.join(" | ")}`);
  }
  return page;
}

const probe = page => page.evaluate(b => {
  const s = terms.get(b);
  if (!s) return { missing: true };
  const buf = s.term.buffer.active;
  // A row the terminal wrapped continues the one before it, so it is joined with nothing between.
  let text = "";
  for (let i = 0; i < buf.length; i++) {
    const line = buf.getLine(i);
    text += (line?.isWrapped ? "" : " ") + (line?.translateToString(true) ?? "");
  }
  const disco = s.host.querySelector(".disco");
  return {
    dead: !!s.dead,
    ended: !!s.ended,
    after: s.after || "",
    live: !s.dead && s.ws.readyState === 1,
    display: disco ? getComputedStyle(disco).display : "no card",
    headLine: document.getElementById("boxtermsaid")?.textContent || "",
    button: !!document.getElementById("boxtermretry"),
    said: text.replace(/\s+/g, " ").trim(),
  };
}, BOX);
const until = (page, fn, arg, timeout = 15000) => page.waitForFunction(fn, arg, { timeout });

// A small change with an answer to read, made from whichever page runs it.
const renameTo = async name => {
  const r = await fetch("/api/fleet/machine", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ name }) });
  return { status: r.status, said: await r.text() };
};
// The server replaces its files while this reads them. One that went after it was listed is under
// another name now, so the listing is taken again rather than that file passed over.
const onDisk = word => {
  for (let tries = 1; ; tries++) {
    try {
      return fs.readdirSync(fx.root, { recursive: true, withFileTypes: true })
        .some(f => f.isFile() && fs.readFileSync(path.join(f.parentPath, f.name), "utf8").includes(word));
    } catch (e) {
      if (e.code !== "ENOENT" || tries === 50) throw e;
    }
  }
};

let other = null;
let control = null;
let elsewhere = null;
try {
  // ---------- the control: the cockpit at its own address ----------
  console.log("\nthe box opened from 127.0.0.1");
  control = await openAt("127.0.0.1");
  await control.evaluate(b => openBox(b), BOX);
  await until(control, b => { const s = terms.get(b); return !!s && !s.dead && s.ws.readyState === 1; }, BOX);
  await settler(control, 500)();
  const own = await probe(control);
  await check("from the cockpit's own address the box's terminal attaches", () => {
    if (!own.live) throw new Error(`the terminal is not live: ${JSON.stringify(own)}`);
    if (attaches() !== 1) throw new Error(`${attaches()} attaches ran, not 1`);
  });
  const taken = await control.evaluate(renameTo, "from-the-cockpit");
  await check("from the cockpit's own address a change is taken", () => {
    if (taken.status !== 200) throw new Error(`answered ${taken.status}: ${taken.said}`);
    if (!onDisk("from-the-cockpit")) throw new Error("the change is nowhere in the fixture");
  });

  // ---------- a page another local server serves, in the same browser ----------
  console.log("\na page on another port of 127.0.0.1");
  other = http.createServer((_, res) => res.setHeader("content-type", "text/html").end("<title>other</title>"));
  await new Promise(up => other.listen(0, "127.0.0.1", up));
  const key = await control.evaluate(() => pageKey());
  await control.goto(`http://127.0.0.1:${other.address().port}/`);
  const tried = await control.evaluate(({ at, key }) => {
    return new Promise(done => {
      const ws = new WebSocket(`ws://${at}/api/boxes/origin-box/terminal?shell=1&k=${key}`);
      let said = "";
      ws.onmessage = e => { said += typeof e.data === "string" ? e.data : "(terminal bytes)"; };
      ws.onclose = e => done({ code: e.code, said });
    });
  }, { at: `127.0.0.1:${port}`, key });
  await check("a page on another port is refused a terminal, and nothing ran", () => {
    if (tried.code !== 4003) throw new Error(`closed ${tried.code}: ${tried.said}`);
    if (tried.said.includes("terminal bytes")) throw new Error("the terminal's bytes reached it");
    if (attaches() !== 1) throw new Error(`${attaches()} attaches have run`);
  });
  await control.close();
  control = null;

  // ---------- the same page at an address skein does not serve ----------
  console.log(`\nthe box opened from ${ELSEWHERE}`);
  elsewhere = await openAt(ELSEWHERE);
  const mustSee = seeing(elsewhere);
  await elsewhere.evaluate(b => openBox(b), BOX);
  await until(elsewhere, b => !!terms.get(b)?.dead, BOX);
  await settler(elsewhere, 500)();
  const refused = await probe(elsewhere);

  await check("the page read the refusal as this page's origin, not as a dropped connection", () => {
    if (refused.after !== "origin") throw new Error(`the page read the close as ${JSON.stringify(refused.after)}`);
    if (!refused.ended) throw new Error("the pane is not marked as closed on purpose");
    if (refused.display !== "none") throw new Error(`the reconnect card is up: display ${refused.display}`);
  });

  await check("the server's own sentence is in the terminal, naming the page's origin and the setting", () => {
    for (const w of [`skein: this page is open at http://${ELSEWHERE}:${port},`, `add ${ELSEWHERE}:${port} to SKEIN_ALLOWED_ORIGINS`, "restart skein-server"]) {
      if (!refused.said.includes(w)) throw new Error(`the terminal does not say ${JSON.stringify(w)}: ${JSON.stringify(refused.said.slice(0, 400))}`);
    }
  });

  await check("the box's header says the address is refused, names the setting and this page's host, and offers Try again", async () => {
    await mustSee("#boxtermsaid", "the header line about the closed terminal");
    for (const w of ["skein does not serve this page's address", `open at http://${ELSEWHERE}:${port}`, `add ${ELSEWHERE}:${port} to SKEIN_ALLOWED_ORIGINS`]) {
      if (!refused.headLine.includes(w)) throw new Error(`the header does not say ${JSON.stringify(w)}: "${refused.headLine}"`);
    }
    if (/reachable/.test(refused.headLine)) throw new Error(`the header blames reachability: "${refused.headLine}"`);
    if (!refused.button) throw new Error("no Try again in the header");
    await mustSee("#boxtermretry", "the Try again button");
  });

  await check("nothing ran on the refused socket", () => {
    if (attaches() !== 1) throw new Error(`${attaches()} attaches have run, so the refused socket started one`);
  });

  const pressed = await elsewhere.evaluate(renameTo, "from-elsewhere");
  await elsewhere.evaluate(renameTo, "from-elsewhere");
  await check("a change pressed here is refused, and the page says once what to do", async () => {
    if (pressed.status !== 403) throw new Error(`answered ${pressed.status}: ${pressed.said}`);
    if (onDisk("from-elsewhere")) throw new Error("the change was made");
    await mustSee("#notices .notice", "the notice about this page's address");
    const shown = await elsewhere.locator("#notices .notice .ntext").allTextContents();
    if (shown.length !== 1) throw new Error(`${shown.length} notices, not 1`);
    for (const w of [`open at http://${ELSEWHERE}:${port},`, `add ${ELSEWHERE}:${port} to SKEIN_ALLOWED_ORIGINS`]) {
      if (!shown[0].includes(w)) throw new Error(`the notice does not say ${JSON.stringify(w)}: "${shown[0]}"`);
    }
  });

  // The first automatic try of a drop goes at 3s; wait past it and count the sockets.
  const quietUntil = await elsewhere.evaluate(() => Date.now() + 4500);
  await until(elsewhere, t => Date.now() > t, quietUntil, 10000);
  await check("it is not tried again by itself", () => {
    if (sockets[ELSEWHERE] !== 1) throw new Error(`${sockets[ELSEWHERE]} terminal sockets went out, not 1`);
  });

  // Try again is a real try, and is refused the same way while the setting is unchanged.
  await elsewhere.click("#boxtermretry");
  await until(elsewhere, b => !!terms.get(b)?.dead && document.getElementById("boxtermretry") !== null, BOX);
  const again = await probe(elsewhere);
  await check("Try again asks once more and is told the same", () => {
    if (sockets[ELSEWHERE] !== 2) throw new Error(`${sockets[ELSEWHERE]} terminal sockets went out, not 2`);
    if (again.after !== "origin") throw new Error(`the second close was read as ${JSON.stringify(again.after)}`);
    if (attaches() !== 1) throw new Error(`${attaches()} attaches have run`);
  });

  await check("no page errors and no 5xx", () => {
    if (noise.length) throw new Error(noise.slice(0, 5).join(" | "));
  });
} catch (e) {
  await check("the origin suite could run at all", () => { throw e; });
}

// ---------- report ----------
const shot = path.join(fx.root, "failure.png");
const shown = elsewhere || control;
if (results.some(([ok]) => !ok) && shown) await shown.screenshot({ path: shot, fullPage: false }).catch(() => {});
const failed = report({ log: () => server.log() });
if (failed.length) console.log(`screenshot: ${shot}\nfixture kept for inspection: ${fx.root}`);
await browser.close();
if (other) other.close();
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

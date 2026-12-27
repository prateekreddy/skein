// Does a popup behave like a popup at /next, with a box terminal open behind it?
//
// The owner reported both halves in one sentence (SKEIN-1246): "clicking outside popups doesn't
// close it. Also pasting in text fields on popups like settings just pastes it outside." That was
// the current cockpit, whose clipboard handler moved the focus to the terminal on every paste chord
// and whose popups closed on a release alone. /next has neither handler: a paste or a copy is the
// browser's own, except that a copy from inside a terminal hands over what the terminal offered
// (OSC 52, `box.js`'s copy listener), and a pasted FILE is attached to the box on screen
// (`box-attach.js`). This suite holds /next to the same claims, so a handler added later that takes
// a chord from a field, or a dialog that closes on a drag out of it, goes red here.
//
// # Paste and copy
//
// Asserted on the mechanism, not on a lifted function: real keypresses from Playwright's keyboard,
// the real clipboard (Chromium pastes natively on Ctrl+Shift+V headless, which was measured before
// the first version of this file was written), and the bytes on the terminal's socket, which
// `routeWebSocket` stands in for as it does in `termkeys.mjs`. The one exception is the terminal's
// own copy: a keypress in xterm is xterm's (Ctrl+C is the agent's interrupt), so that check
// dispatches the copy event itself and reads what the page put on it.
//
// # A click outside
//
// /next's popups are the palette (`#pal`), Add a repo (`#addrepo`), the mailbox reader
// (`#mailbox`), a repo's Remove (`#rprmbox`), Delete the copy here once it has moved (`#rpmvbox`) and
// the agent's sign-in (`#loginterm`). Each but the
// sign-in closes on a click on its backdrop. The sign-in is left out on purpose: a stray click
// would end a login in progress.
//
// # One dialog layer
//
// What a popup does as a dialog is said once, in src/web/next/dialog.js (SKEIN-1773): a click
// outside closes it only when the press and the release are both on the backdrop, with the primary
// button; Escape closes the one on top; the page's keys ("/" for the rail filter) stand still while
// one is open; the focus goes in, stays in on Tab, survives a redraw and comes back on close; and
// the card is a named modal dialog. Each claim is checked below for every popup it applies to.
//
// # What went with the current cockpit
//
// Settings is a place on /next, not a popup, and saves each field as it is left: the unsaved-changes
// notice (SKEIN-1260), Enter on Cancel or a summary (SKEIN-1267), a popup over Settings, and a close
// before its loads answer (SKEIN-1306) have nothing to hold. Forget on a repo's write token
// (SKEIN-1259) is Remove on GitHub identities, which `next-identities.mjs` drives; the stored-token
// row (SKEIN-1269) went with that pane. A Plane connection's Forget waits on Settings → Work
// tracking at /next. The request popups' fields (SKEIN-1261) are the Inbox's now, whose grants and
// package answers are fixed choices, so only a typed answer is left to keep, checked below. The
// away digest, New box's dialog, the hover card and the mailbox's send were dropped by the review;
// what the mailbox reader shows is `next-mailbox.mjs`'s.
//
// # How each check is made to fail
//
// Each break below was planted, the page rebuilt, and the suite run; the check named went red:
//
// - box.js's copy listener without its `.thost` guard: "Ctrl+C on a selection in Add a repo's field
//   copies the field, not the terminal's offer".
// - a capture keydown listener that focuses the terminal on Ctrl+Shift+V (the current cockpit's
//   handler, put back): "Ctrl+Shift+V in Add a repo's field pastes into the field and sends
//   nothing to the terminal" and "Ctrl+Shift+V in the rail filter pastes into the filter".
// - mailbox.js closing on any click (its close-button test made `true`): "#mailbox stays open on a
//   click inside it".
// - dialog.js (SKEIN-1773), one break at a time or several at once where their checks are apart:
//   a close on the release alone ("… a press inside it is released on the backdrop"), a close on
//   the press ("… a press on the backdrop is released inside it"), the button left unasked ("… a
//   right- or middle-button click"), `dlgOpen` asking the palette only ("/" checks), no
//   `dlgFocusIn` ("the focus goes into it"), no `dlgKeepFocus` ("keeps the focus … across a
//   redraw"), the opener's focus record dropped at open (the same check, on #rprmbox), no Tab
//   handling ("Tab and Shift+Tab stay inside it"), no focus return ("the focus comes back"), and no
//   aria-modal ("a named modal dialog").
// - dialog.js without its `rpmvbox` row: every check of #rpmvbox but Escape's and the first click's.
// - inbox.js redrawing the item under a reply being written (the `writing` return removed): "a
//   typed answer survives a refresh of the Inbox that brings a new question".
// - the stub of the repo page's kinds read removed (SKEIN-1855): "nothing the popups asked for made
//   the server clone a repository".
//
//   node tests/ui/popups.mjs
import { chromium } from "playwright";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { ledger } from "./harness/browser.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";
import { noCloneAsked, refuseClones } from "./harness/refusing-git.mjs";

const BOX = "popups-box";
// See the note in smoke.mjs: written by the fixture rather than read back after startup.
const API_TOKEN = "p".repeat(64);

function makeFixture() {
  const root = freshFixture(fixtureRoot(), "skein-popups-ui");
  const home = path.join(root, "home");
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(path.join(root, "fleet"), { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), "{}");
  fs.mkdirSync(path.join(home, "private"), { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(home, "private", "api-token"), API_TOKEN, { mode: 0o600 });
  // One repo, for its page's Remove dialog. `read_prs: false`, so nothing here goes looking for
  // its pull requests.
  fs.mkdirSync(path.join(root, "work"));
  fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([
    { id: "acme", source: "https://github.com/acme/thing.git", source_tree: path.join(root, "work"), read_prs: false,
      store: path.join(root, "store"), agent: "claude", plane_project: "", sync_connection: "" },
    // One that has moved to another machine, for its page's Delete the copy here.
    { id: "gone", source: "https://github.com/acme/gone.git", source_tree: path.join(root, "work-gone"), read_prs: false,
      store: path.join(root, "store-gone"), agent: "claude", plane_project: "", sync_connection: "", archived: true,
      moving: { to: { machine: "mac-studio" }, at: "2026-12-11T10:00:00Z", bundle: "0123456789abcdef".repeat(4), arrived: true } },
  ]));
  // The stand-in for sbx, so nothing the page asks reaches whatever `sbx` this machine has.
  const bin = path.join(root, "bin");
  fs.mkdirSync(bin);
  // A `gh` with no login, so this machine's own cannot answer for a token.
  writeExecutable(path.join(bin, "gh"), "#!/bin/sh\nexit 1\n");
  // A `git` that refuses to clone and writes down that it was asked (SKEIN-1855); the `clones` check
  // at the end says none was.
  const clones = refuseClones(bin, root);
  return { root, home, bin, clones };
}

const { check, report } = ledger();

const fx = makeFixture();
const door = await openDoor();
const origin = `http://127.0.0.1:${door.port}`;
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_HOME: fx.home,
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    PATH: `${fx.bin}:${process.env.PATH}`,
    GH_TOKEN: "",
    // Nowhere: nothing in this suite may ask GitHub anything.
    SKEIN_GITHUB_API: "http://127.0.0.1:9",
  },
});

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1400, height: 900 } });
await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin });
const page = await context.newPage();
page.setDefaultTimeout(5000);
const noise = [];
page.on("pageerror", e => noise.push(`[pageerror] ${e.message}`));

// Every key frame the page sends on the box's terminal socket. A text frame is a resize.
const sent = [];
await page.routeWebSocket(/\/api\/boxes\/[^/]+\/terminal/, ws => {
  ws.onMessage(m => { if (typeof m !== "string") sent.push(Buffer.from(m).toString("latin1")); });
});
// The sign-in terminal's socket, stood in for so opening it starts no login on the server. Its
// frames are recorded to see what reached it.
const loginFrames = [];
await page.routeWebSocket(/\/api\/login\/[^/]+\/terminal/, ws => {
  ws.onMessage(m => loginFrames.push(m));
});
// **No write to `/api/fleet/` reaches the server from here** (SKEIN-1290): a fixture server's fleet
// routes can reach a real fleet's queues, so every non-GET under it is answered by this stand-in,
// and so is every answer sent by a ref to the one reply path, `/api/queue/:ref` (SKEIN-1563).
await page.route(/\/api\/(fleet|queue)\//, r => r.request().method() === "GET" ? r.fallback() : r.fulfill({ json: {} }));
// **The repo page's kinds are answered here, so the server never mirrors the repo** (SKEIN-1855).
// `GET /api/repos/<id>/kinds` reads the repo's mirror and makes it first if there is none, which is
// a `git clone --mirror` of the record's `source`. Every open of the Remove popup below opens the
// repo page, so the server cloned github.com once per open, while the suite waited on the answer,
// and the last one could still be running when the teardown looked for leftovers (CI run
// 49360132727, red on exactly that and green on its rerun). Nothing here is about the kinds.
await page.route("**/api/repos/*/kinds", r => r.fulfill({ json: { chosen: null, detected: [], unread: null, known: [] } }));

await page.goto(`${origin}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
// The fleet has no box, so first run opens its walk once the boxes are read (firstrun.js); the box
// is opened after that, or the walk would take the place back from it.
await page.waitForFunction(() => typeof openBox === "function" && NX.boxesAt > 0 && FR.opened);

// A box's agent terminal, open and in front: the state the owner was in.
await page.evaluate(box => { setPane(box, "agent"); openBox(box); }, BOX);
await page.waitForFunction(box => terms.get(box)?.ws.readyState === 1, BOX);

const setClipboard = text => page.evaluate(t => navigator.clipboard.writeText(t), text);
const readClipboard = () => page.evaluate(() => navigator.clipboard.readText());
/** Whatever reached the socket in the next half second — long enough for a paste to arrive. */
const socketAfter = async () => { await page.waitForTimeout(500); return sent.join(""); };
const inTerminal = () => page.evaluate(box => terms.get(box).host.contains(document.activeElement), BOX);
const activeId = () => page.evaluate(() => document.activeElement?.id || document.activeElement?.tagName);
const closeEverything = () => page.evaluate(() => {
  if (pal.classList.contains("open")) closePalette();
  if (AR.open) closeAddRepo();
  if (MB.open) closeMailboxReader();
  if (RP.rm.open) closeRepoRemove();
  if (RP.move.open) closeRepoMoveBox();
  if (LG.open) closeLogin();
});

// ---------- paste and copy with a dialog open over the terminal ----------
console.log("\nAdd a repo open over a box terminal");

/** Add a repo on "Paste a URL", with the focus in its URL field, emptied. */
const focusDialogField = async () => {
  await closeEverything();
  await page.evaluate(() => openAddRepo("paste"));
  await page.locator("#arpaste").fill("");
  await page.locator("#arpaste").focus();
};

// Fails if something takes the paste chord from a field: a page handler that moves the focus to
// the terminal (the current cockpit's did), so the native paste lands in xterm, the field stays
// empty and the socket gets the text.
await check("Ctrl+Shift+V in Add a repo's field pastes into the field and sends nothing to the terminal", async () => {
  await focusDialogField();
  await setClipboard("https://github.com/skein-test-owner/pasted");
  sent.length = 0;
  await page.keyboard.press("Control+Shift+V");
  const got = await page.locator("#arpaste").inputValue();
  const wire = await socketAfter();
  const at = await activeId();
  if (got !== "https://github.com/skein-test-owner/pasted" || wire || at !== "arpaste") {
    throw new Error(`field ${JSON.stringify(got)}, socket ${JSON.stringify(wire)}, focus on ${at}`);
  }
});

// Cmd+V does not paste natively on Linux, so what is left to see is where it puts the focus.
await check("Cmd+V in Add a repo's field leaves the focus in the field", async () => {
  await focusDialogField();
  sent.length = 0;
  await page.keyboard.press("Meta+V");
  const at = await activeId();
  const wire = await socketAfter();
  if (at !== "arpaste" || wire) throw new Error(`focus on ${at}, socket ${JSON.stringify(wire)}`);
});

// The copy half. box.js answers a copy from inside a terminal with what the terminal offered (OSC
// 52), and must leave every other copy alone. Fails if its copy listener loses the `.thost` guard:
// the clipboard receives the terminal's offer instead of the selected text.
await check("Ctrl+C on a selection in Add a repo's field copies the field, not the terminal's offer", async () => {
  await focusDialogField();
  await page.locator("#arpaste").fill("https://github.com/owner/name");
  await page.locator("#arpaste").selectText();
  await page.evaluate(() => { nxClipboard = "skein-test-terminal-offer"; });
  await setClipboard("");
  await page.keyboard.press("Control+C");
  const clip = await readClipboard();
  await page.evaluate(() => { nxClipboard = ""; });
  if (clip !== "https://github.com/owner/name") throw new Error(`the clipboard holds ${JSON.stringify(clip)}`);
});

await closeEverything();

// ---------- the terminal's own copy and paste ----------
console.log("\nthe terminal itself, no popup open");

// End to end: the clipboard's text arrives on the box's socket. Fails if xterm's input stops
// reaching the socket (`term.onData` in box.js), or a page handler takes the chord first.
await check("Ctrl+Shift+V into the terminal sends the clipboard to the box", async () => {
  await page.evaluate(box => terms.get(box).term.focus(), BOX);
  await setClipboard("skein-test-to-the-box");
  sent.length = 0;
  await page.keyboard.press("Control+Shift+V");
  const wire = await socketAfter();
  if (!wire.includes("skein-test-to-the-box")) throw new Error(`socket had ${JSON.stringify(wire)}`);
});

// A copy from inside the terminal carries what the terminal offered, once, and sends the box
// nothing. Fails if box.js's copy listener stops answering a copy from a terminal (its guard
// inverted, or the listener gone): the event carries nothing.
await check("a copy from inside the terminal carries the terminal's offer, once, and sends the box nothing", async () => {
  sent.length = 0;
  const got = await page.evaluate(box => {
    nxClipboard = "skein-test-terminal-offer";
    const copy = () => {
      const e = new ClipboardEvent("copy", { clipboardData: new DataTransfer(), bubbles: true, cancelable: true });
      terms.get(box).host.querySelector("textarea").dispatchEvent(e);
      return { text: e.clipboardData.getData("text/plain"), taken: e.defaultPrevented };
    };
    return [copy(), copy()];
  }, BOX);
  const wire = await socketAfter();
  if (got[0].text !== "skein-test-terminal-offer" || !got[0].taken || got[1].text || wire) {
    throw new Error(`copies ${JSON.stringify(got)}, socket ${JSON.stringify(wire)}`);
  }
});

// A text field that is not in a popup: the rail's filter. The owner's report was about popups, but
// the cause was "any field". Fails the same way as the first check: a handler that takes the chord.
await check("Ctrl+Shift+V in the rail filter pastes into the filter, not the terminal", async () => {
  await page.locator("#rfilter").focus();
  await setClipboard("skein-test-filter");
  sent.length = 0;
  await page.keyboard.press("Control+Shift+V");
  const got = await page.locator("#rfilter").inputValue();
  const wire = await socketAfter();
  await page.locator("#rfilter").fill("");
  await page.locator("#rfilter").press("Escape");
  if (got !== "skein-test-filter" || wire) throw new Error(`filter ${JSON.stringify(got)}, socket ${JSON.stringify(wire)}`);
});

// ---------- a click outside ----------
console.log("\na click outside each popup");

// How each popup is opened, by the page's own opener, and how to tell it is open.
const POPUPS = [
  ["pal", () => openPalette()],
  ["addrepo", () => openAddRepo("paste")],
  ["mailbox", () => openMailboxReader()],
  // From its repo page's Remove, as a person opens it.
  ["rprmbox", async () => {
    openRepo("acme");
    for (let i = 0; i < 50 && !document.getElementById("rprm"); i++) await new Promise(r => setTimeout(r, 100));
    // Once the page has read the repo, as a person would see it before pressing Remove.
    await new Promise(r => setTimeout(r, 800));
    document.getElementById("rprm").click();
  }],
  // The same way, from the page of a repo that has moved.
  ["rpmvbox", async () => {
    openRepo("gone");
    for (let i = 0; i < 50 && !document.getElementById("rpmvdel"); i++) await new Promise(r => setTimeout(r, 100));
    await new Promise(r => setTimeout(r, 800));
    document.getElementById("rpmvdel").click();
  }],
];
const BACKDROP = { x: 6, y: 6 };
// Each popup's own redraw, which replaces its card with `innerHTML`. The palette redraws only its
// list, under a field that stays.
const REDRAW = {
  addrepo: "renderAddRepo()",
  mailbox: "renderMailbox()",
  rprmbox: "renderRepo()",
  rpmvbox: "RP.move.dsaid += '.', renderRepoMoveBox()",
};
const isOpen = id => page.evaluate(i => {
  const el = document.getElementById(i);
  return !!el && (i === "pal" ? el.classList.contains("open") : !el.hidden);
}, id);

const openPopup = async (id, opener) => {
  await closeEverything();
  await page.evaluate(`(${opener})()`);
  await page.waitForFunction(i => {
    const el = document.getElementById(i);
    return !!el && (i === "pal" ? el.classList.contains("open") : !el.hidden) && !!el.querySelector('[role="dialog"]');
  }, id);
  // The precondition, so a click that missed the backdrop cannot pass for one that hit it.
  const top = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.id, BACKDROP);
  if (top !== id) throw new Error(`the point meant to be #${id}'s backdrop is #${top}`);
};
/** The middle of the popup's first visible text field, or of its card when it has none. */
const insidePoint = id => page.evaluate(i => {
  const ov = document.getElementById(i);
  const seen = el => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; };
  const field = [...ov.querySelectorAll("input:not([type=checkbox]):not([type=hidden]), textarea, select")].find(seen);
  const r = (field || ov.querySelector('[role="dialog"]')).getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
}, id);

for (const [id, opener] of POPUPS) {
  // Fails if the popup's backdrop is not wired to close it.
  await check(`#${id} closes on a click on the backdrop`, async () => {
    await openPopup(id, opener);
    await page.mouse.click(BACKDROP.x, BACKDROP.y);
    if (await isOpen(id)) throw new Error("still open");
  });
  // Fails if the popup closes on any click, not only one on its backdrop.
  await check(`#${id} stays open on a click inside it`, async () => {
    await openPopup(id, opener);
    const p = await insidePoint(id);
    await page.mouse.click(p.x, p.y);
    if (!(await isOpen(id))) throw new Error("a click inside closed it");
  });
  // Fails if the popup closes on the release alone: a click's target is the nearest element holding
  // both the press and the release, which for a drag out of the card is the backdrop.
  await check(`#${id} stays open when a press inside it is released on the backdrop`, async () => {
    await openPopup(id, opener);
    const p = await insidePoint(id);
    await page.mouse.move(p.x, p.y);
    await page.mouse.down();
    await page.mouse.move(BACKDROP.x, BACKDROP.y, { steps: 4 });
    await page.mouse.up();
    if (!(await isOpen(id))) throw new Error("closed on a drag out of the dialog");
  });
  // The other direction of the same drag. Fails if the popup closes on the press alone.
  await check(`#${id} stays open when a press on the backdrop is released inside it`, async () => {
    await openPopup(id, opener);
    const p = await insidePoint(id);
    await page.mouse.move(BACKDROP.x, BACKDROP.y);
    await page.mouse.down();
    await page.mouse.move(p.x, p.y, { steps: 4 });
    await page.mouse.up();
    if (!(await isOpen(id))) throw new Error("closed on a press that ended inside");
  });
  // Only the primary button closes: a right-click opens a context menu, and a middle click is a
  // paste on Linux. Neither is "dismiss this".
  await check(`#${id} stays open on a right- or middle-button click on the backdrop`, async () => {
    for (const button of ["right", "middle"]) {
      await openPopup(id, opener);
      await page.mouse.click(BACKDROP.x, BACKDROP.y, { button });
      if (!(await isOpen(id))) throw new Error(`closed on a ${button}-button click`);
    }
  });
  // Fails if the popup stops closing on Escape.
  await check(`#${id} closes on Escape`, async () => {
    await openPopup(id, opener);
    await page.keyboard.press("Escape");
    await page.waitForFunction(i => {
      const el = document.getElementById(i);
      return !el || (i === "pal" ? !el.classList.contains("open") : el.hidden);
    }, id, { timeout: 2000 });
  });
  // The dialog layer the current cockpit had (SKEIN-1247, 1268): focus in, named modal card.
  await check(`#${id}: the focus goes into it when it opens`, async () => {
    await openPopup(id, opener);
    await page.waitForTimeout(200);
    const inside = await page.evaluate(i => {
      const a = document.activeElement;
      return !!a && a !== document.body && document.getElementById(i).contains(a);
    }, id);
    if (!inside) throw new Error(`the focus is on ${await activeId()}`);
  });
  // Fails if Tab walks out of the popup onto the page behind it (dialog.js's Tab handling removed).
  await check(`#${id}: Tab and Shift+Tab stay inside it`, async () => {
    await openPopup(id, opener);
    await page.waitForTimeout(100);
    for (const key of ["Tab", "Shift+Tab"]) {
      for (let i = 0; i < 12; i++) {
        await page.keyboard.press(key);
        const inside = await page.evaluate(i => document.getElementById(i).contains(document.activeElement), id);
        if (!inside) throw new Error(`${key} ${i + 1} moved the focus to ${await activeId()}`);
      }
    }
  });
  // Fails if closing leaves the focus on nothing, so the next key goes nowhere. The palette is the
  // exception by design: its close hands the focus to the terminal on screen (palette.js).
  if (id !== "pal") {
    await check(`#${id}: the focus comes back to where it was when it closes`, async () => {
      await closeEverything();
      await page.locator("#palbtn").focus();
      await openPopup(id, opener);
      await page.waitForTimeout(100);
      await page.keyboard.press("Escape");
      await page.waitForFunction(i => { const el = document.getElementById(i); return !el || el.hidden; }, id);
      const at = await activeId();
      if (at !== "palbtn") throw new Error(`the focus is on ${at}`);
    });
  }
  // Fails if a popup's redraw drops the focus (dialog.js's dlgKeepFocus removed). Remove's dialog
  // is redrawn whenever its repo page is (renderRepo, on every read of the boxes), and the mailbox
  // every five seconds; the page's own redraw is called here so the check does not wait on a poll.
  if (REDRAW[id]) {
    await check(`#${id} keeps the focus, and its caret, across a redraw`, async () => {
      await openPopup(id, opener);
      await page.waitForTimeout(100);
      const field = await page.evaluate(i => {
        const a = document.activeElement;
        return a && document.getElementById(i).contains(a) ? { id: a.id || a.tagName, text: a.tagName === "INPUT" } : null;
      }, id);
      if (!field) throw new Error(`nothing inside had the focus before the redraw: ${await activeId()}`);
      // First with nothing pressed since it opened: the focus is the one the opener or the layer put
      // there (Remove's opener focuses its name field itself, before the layer sees it open).
      await page.evaluate(REDRAW[id]);
      await page.waitForTimeout(100);
      const first = await page.evaluate(() => document.activeElement?.id || document.activeElement?.tagName);
      if (first !== field.id) throw new Error(`the focus was on ${field.id} and is on ${first} after a redraw straight after opening`);
      // Then in a text field typed into as a person would, the caret moved back one.
      if (field.text) { await page.keyboard.type("abc"); await page.keyboard.press("ArrowLeft"); }
      const caret = await page.evaluate(() => document.activeElement.selectionStart ?? null);
      await page.evaluate(REDRAW[id]);
      await page.waitForTimeout(100);
      const after = await page.evaluate(i => {
        const a = document.activeElement;
        return { inside: !!a && document.getElementById(i).contains(a), id: a?.id || a?.tagName, caret: a?.selectionStart ?? null };
      }, id);
      if (!after.inside || after.id !== field.id || after.caret !== caret) {
        throw new Error(`before the redraw the focus was on ${field.id} (caret ${caret}), after it on ${after.id} (caret ${after.caret})`);
      }
    });
  }
  await check(`#${id} is a named modal dialog`, async () => {
    await openPopup(id, opener);
    const card = await page.evaluate(i => {
      const d = document.getElementById(i).querySelector('[role="dialog"]');
      return d ? { modal: d.getAttribute("aria-modal"), name: d.getAttribute("aria-label") || "" } : null;
    }, id);
    if (!card || card.modal !== "true" || !card.name.trim()) throw new Error(`dialog ${JSON.stringify(card)}`);
  });
  // Fails if the page's keys are reached with a popup open: "/" focuses the rail filter behind the
  // dialog. The focus is on nothing, as after a click on the popup's text, so the key is no field's.
  await check(`#${id} open: "/" does not reach the rail filter behind it`, async () => {
    await openPopup(id, opener);
    await page.evaluate(() => document.activeElement?.blur?.());
    await page.keyboard.press("/");
    const at = await activeId();
    if (at === "rfilter") throw new Error("\"/\" focused the rail filter behind the popup");
    if (!(await isOpen(id))) throw new Error("the popup closed");
  });
}
await closeEverything();

// The control the "/" checks lean on: with nothing open, "/" focuses the rail filter. Fails if "/"
// is no longer the filter's key, which would make the checks above pass for nothing.
await check("with no popup open, \"/\" focuses the rail filter", async () => {
  await page.evaluate(() => document.activeElement?.blur?.());
  await page.keyboard.press("/");
  const at = await activeId();
  await page.locator("#rfilter").press("Escape");
  if (at !== "rfilter") throw new Error(`the focus went to ${at}`);
});

// Closing goes through the popup's own close, not a bare hide: the mailbox's close is the one with
// a visible side, the reader no longer open, so the event stream's `stale /api/mailbox` reads
// nothing for it (SKEIN-1523). Fails if the backdrop click hides it without `closeMailboxReader`.
await check("a click outside the mailbox closes it the way its × does, so nothing reads it after", async () => {
  await openPopup("mailbox", () => openMailboxReader());
  await page.mouse.click(BACKDROP.x, BACKDROP.y);
  const open = await page.evaluate(() => MB.open);
  if (open !== false) throw new Error(`the reader still says it is open: ${open}`);
});

// The exception. Fails if the sign-in is given a backdrop close like the others.
await check("the sign-in terminal does not close on a click outside, and does on its Close", async () => {
  await closeEverything();
  await page.evaluate(() => openLogin("claude"));
  await page.waitForFunction(() => !document.getElementById("loginterm").hidden && LG.open?.ws.readyState === 1);
  const top = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.id, BACKDROP);
  if (top !== "loginterm") throw new Error(`the point meant to be the backdrop is #${top}`);
  await page.mouse.click(BACKDROP.x, BACKDROP.y);
  await page.waitForTimeout(300);
  if (await page.evaluate(() => document.getElementById("loginterm").hidden)) throw new Error("a click outside closed the sign-in");
  await page.locator("#loginterm-close").click();
  await page.waitForFunction(() => document.getElementById("loginterm").hidden);
});

// Escape in the sign-in is the agent's (a TUI's cancel), not a close.
await check("Escape in the sign-in terminal goes to the terminal and leaves it open", async () => {
  await closeEverything();
  await page.evaluate(() => openLogin("claude"));
  await page.waitForFunction(() => LG.open?.ws.readyState === 1);
  loginFrames.length = 0;
  await page.evaluate(() => LG.open.term.focus());
  await page.keyboard.press("Escape");
  await page.waitForTimeout(300);
  const open = await page.evaluate(() => !document.getElementById("loginterm").hidden);
  const got = loginFrames.map(f => typeof f === "string" ? f : Buffer.from(f).toString("latin1")).join("");
  await page.locator("#loginterm-close").click();
  await page.waitForFunction(() => document.getElementById("loginterm").hidden);
  if (!open || !got.includes("\x1b")) throw new Error(`open ${open}, the terminal got ${JSON.stringify(got)}`);
});

// ---------- the Inbox keeps a typed answer when it refreshes (SKEIN-1261) ----------
console.log("\nthe Inbox, refreshed while an answer is being written");

// The queue and the questions are stubbed routes the test adds to, so the refresh happens when the
// test says. A question's answer is posted to the stand-in above, never the server.
const waiting = [{ source: "question", name: BOX, id: "q-1", ref: "q2rfx", headline: "Which port?", waiting_secs: 30 }];
const asks = [{ id: "q-1", box: BOX, question: "Which port?", asked: "2026-10-22T10:00:00Z", state: "waiting" }];
await page.route("**/api/queue", r => r.fulfill({ json: { waiting } }));
await page.route("**/api/fleet/asks", r => r.request().method() === "GET" ? r.fulfill({ json: asks }) : r.fallback());

// Fails if the Inbox redraws the item under somebody writing in it (`renderInboxDetail`'s
// `writing` return): the field comes back empty and unfocused. The new question is the other half
// — a refresh that drew nothing would pass the first and fail this one.
await check("a typed answer survives a refresh of the Inbox that brings a new question", async () => {
  await page.evaluate(() => { go("inbox"); loadQueue(); });
  // Chosen: what the Inbox had open before is no longer waiting, and the page selects nothing for it.
  await page.locator("#inboxlist .qrow", { hasText: "Which port?" }).click();
  const reply = page.locator("#inboxreply");
  await reply.waitFor();
  await reply.click();
  await page.keyboard.type("port 8080");
  waiting.push({ source: "question", name: BOX, id: "q-2", ref: "q3rfx", headline: "Keep the old fixtures?", waiting_secs: 5 });
  asks.push({ id: "q-2", box: BOX, question: "Keep the old fixtures?", options: ["Yes", "No"], asked: "2026-10-22T10:01:00Z", state: "waiting" });
  await page.evaluate(() => loadQueue());
  await page.waitForFunction(() => document.getElementById("inboxlist").textContent.includes("Keep the old fixtures?"));
  await page.waitForTimeout(300);
  const got = await reply.inputValue();
  const at = await activeId();
  if (got !== "port 8080" || at !== "inboxreply") throw new Error(`field ${JSON.stringify(got)}, focus on ${at}`);
  // And the caret where it was: typing on carries on at the end.
  await page.keyboard.type("!");
  if ((await reply.inputValue()) !== "port 8080!") throw new Error(`typing after the refresh gave ${JSON.stringify(await reply.inputValue())}`);
});
await page.unroute("**/api/queue");
await page.unroute("**/api/fleet/asks");

await check("no page errors while the popups were driven", () => {
  if (noise.length) throw new Error(noise.slice(0, 5).join(" | "));
});

// Fails if anything the page asked for made the server clone a repository: the kinds read above
// unstubbed, or another read that makes a mirror. Asked of the fixture's `git`, which is the git the
// server runs.
await check("nothing the popups asked for made the server clone a repository", () => noCloneAsked(fx.clones));

// ---------- report ----------
const failed = report({ log });
if (failed.length) console.log(`fixture kept for inspection: ${fx.root}`);
await browser.close();
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 || !!process.env.SKEIN_KEEP });
process.exit(failed.length || leftRunning.length ? 1 : 0);

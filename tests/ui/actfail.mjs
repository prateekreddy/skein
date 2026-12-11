// **An act GitHub refused is on screen, and stays there** (SKEIN-385).
//
// Measured under Playwright against a build of `d48a4ce`, on `acme/testbed#20` — a
// pull request that genuinely cannot merge. Press `merge`, accept the confirmation, and the server
// answers:
//
//     200 /api/repos/testbed/review/20/act
//     {"error":"GitHub said 405: Pull Request has merge conflicts","ok":false}
//
// The page then polled every 250ms for twenty seconds for any text mentioning the failure —
// `conflict`, `405`, `could not merge`, `failed`, `refused`. The only matches were the pull
// request's own title. From the reader's side, pressing merge did nothing at all.
//
// **The sabotage this is written against**, and the reason it is a browser suite rather than a
// lifted world: the act route is made to refuse EVERY press, and each assertion below names the
// element that must carry the reason. A test that only checks the request went out passes with the
// whole failure path deleted, which is the state it was written in — `undo.mjs` already asserts the
// refusal receipt against the lifted functions, and it passed throughout, because what broke is the
// paint, not the logic. Only a real DOM can tell those apart.
//
// The refusal is faked in the BROWSER (`page.route`), not in the GitHub stub, on purpose: what is
// under test is what the page does with `ok:false`, and every kind of refusal — a conflict, a
// protected base, a missing approval, a lost race — arrives in exactly this shape. Fixing the one
// GitHub answer this was reported with would leave the others silent.
//
//   node tests/ui/actfail.mjs

import { chromium } from "playwright";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fixtureRoot, freshFixture, openDoor } from "./lift.mjs";
import { erring, finding, ledger } from "./harness/browser.mjs";
import { queueGitHub } from "./harness/github.mjs";
import { startServer } from "./harness/server.mjs";
import { stopThenRemove } from "./harness/teardown.mjs";
import { writeExecutable } from "./harness/executable.mjs";

const API_TOKEN = "d".repeat(64);

// GitHub's own words for the case this was reported on, passed through by `crate::github` as
// `GitHub said {status}: {message}`. The test asserts on what the READER can see of it, never on
// this exact string being reproduced letter for letter — translating it into a sentence about
// conflicts is a separate, welcome change, and it must not break this suite.
const REFUSAL = "GitHub said 405: Pull Request has merge conflicts";

async function makeFixture() {
  const root = freshFixture(fixtureRoot(), "skein-actfail-ui");
  const bin = path.join(root, "bin");
  const home = path.join(root, "home");
  fs.mkdirSync(bin, { recursive: true });
  fs.mkdirSync(home, { recursive: true });
  fs.writeFileSync(path.join(root, "sandboxes.json"), JSON.stringify({}));
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({}));
  fs.writeFileSync(path.join(home, "api-token"), API_TOKEN, { mode: 0o600 });
  // `read_prs: false` — skein reads nothing here on its own. This suite is about what a PRESS
  // shows, and a background reading landing mid-assertion repaints the pane for its own reasons.
  // Two repos, which the module notes panel needed until it went (SKEIN-1607); the queue reads
  // both and nothing here depends on how many there are.
  fs.writeFileSync(path.join(home, "repos.json"), JSON.stringify([
    { id: "acme", source: "https://github.com/acme/thing.git",
      source_tree: path.join(root, "work"), read_prs: false,
      store: path.join(root, "store"), agent: "claude", plane_project: "", sync_connection: "" },
    { id: "bravo", source: "https://github.com/bravo/thing.git",
      source_tree: path.join(root, "work-bravo"), read_prs: false,
      store: path.join(root, "store-bravo"), agent: "claude", plane_project: "", sync_connection: "" },
  ]));

  // Three loose pull requests, all off `main` — not a stack. The receipt has a different home in a
  // stack (`revStackSteps` draws a step, not a `.revrow`), and that case has its own suite; this
  // one is about the open row's control strip and the collapsed line.
  //
  // **1 and 2 say nothing about `mergeable` at all, and that is the point** (SKEIN-415). That is
  // how GitHub answers for a while after every push, and how a queue an older skein remembered
  // arrives: unknown, which is never "no". They are the rows every check above presses merge on,
  // so if unknown were ever read as a conflict this suite would go quiet rather than fail. 3 is
  // the one GitHub has already refused.
  const prs = [1, 2, 3].map(number => ({
    number, title: `change number ${number}`, author: { login: "dana" },
    url: `https://github.com/acme/thing/pull/${number}`,
    headRefName: `feat-${number}`, headRefOid: `sha${number}`, baseRefName: "main",
    isDraft: false, updatedAt: "2026-08-20T00:00:00Z",
    latestReviews: { nodes: [] },
    commits: { nodes: [{ commit: { statusCheckRollup: null } }] },
    ...(number === 3 ? { mergeable: "CONFLICTING", mergeStateStatus: "DIRTY" } : {}),
  }));

  fs.mkdirSync(path.join(root, "work", ".github"), { recursive: true });
  fs.writeFileSync(path.join(root, "work", ".github", "CODEOWNERS"), "src/ @me\n");
  fs.mkdirSync(path.join(root, "work", "src"), { recursive: true });
  fs.writeFileSync(path.join(root, "work", "src", "parser.rs"), "const TIMEOUT: u64 = 5;\n");
  const wgit = (...a) => spawnSync("git", ["-C", path.join(root, "work"), ...a], { stdio: "ignore" });
  wgit("init", "-q", "-b", "main");
  wgit("add", "-A");
  wgit("-c", "user.email=a@b", "-c", "user.name=a", "commit", "-qm", "the tree the mirror carries");

  // The second repo, with its work under a different name from acme's. Not decoration: the panel's
  // rows are paths, and two repos that both have `src` would let a row of one pass for a row of the
  // other — which is the confusion under test, not a way to detect it.
  fs.mkdirSync(path.join(root, "work-bravo", "lib"), { recursive: true });
  fs.writeFileSync(path.join(root, "work-bravo", "lib", "engine.rs"), "const WORKERS: u8 = 2;\n");
  const bgit = (...a) => spawnSync("git", ["-C", path.join(root, "work-bravo"), ...a], { stdio: "ignore" });
  bgit("init", "-q", "-b", "main");
  bgit("add", "-A");
  bgit("-c", "user.email=a@b", "-c", "user.name=a", "commit", "-qm", "the other repo in the fleet");

  const github = await queueGitHub(prs);

  const sbx = path.join(bin, "sbx");
  writeExecutable(sbx, `#!/bin/sh\ncase "$1" in ls) echo '[]'; exit 0 ;; esac\nexit 0\n`);

  const claude = path.join(bin, "claude");
  writeExecutable(claude, `#!/bin/sh
printf 'KIND: fix\\nLINE: stops the parser crashing on empty input.\\nEXPAND: no\\nFLAGS: none\\nDETAIL:\\nnone\\nREVIEW:\\nOVERALL: nothing to flag\\n'
exit 0
`);
  return { root, bin, home, github, sbx, claude };
}

// ---------- harness ----------
const { check, results, report } = ledger();

// ---------- run ----------
const fx = await makeFixture();
const door = await openDoor();
const port = door.port;
const { log } = await startServer({
  door,
  token: API_TOKEN,
  env: {
    SKEIN_REGISTRY: path.join(fx.root, "sandboxes.json"),
    SKEIN_LS_CMD: `${fx.sbx} ls --json`,
    SKEIN_HOME: fx.home,
    // **Pinned, or this suite is pointed at the machine's own fleet** (SKEIN-530).
    // `util::fleet_root` — `src/util.rs`, and it has never been in `config` — refuses an unpinned
    // TEST process (SKEIN-690), which the server is whenever `cargo test` runs this suite through
    // `tests/browser_suites.rs`, since `$SKEIN_TEST` reaches it through the spawn; run by hand
    // with no marker it answers `/boxes` instead, a real fleet on any machine running skein.
    // Either way `SKEIN_HOME` is not enough on its own: it covers the store, while placement
    // records, gitgate requests and box sessions live under the fleet root.
    SKEIN_FLEET_ROOT: path.join(fx.root, "fleet"),
    SKEIN_GITHUB_API: fx.github.url,
    SKEIN_CLAUDE_BIN: fx.claude,
    PATH: `${fx.bin}:${process.env.PATH}`,
  },
});
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
page.setDefaultTimeout(10000);
// The locator form of `page.$` / `page.waitForSelector` — what a check keeps when it is going to
// read from or act on what it found. See `harness/browser.mjs::finding` (SKEIN-716).
const find = finding(page);
// The page's own errors, with the browser's own complaints about its transport kept apart and
// reported rather than failing this run — the distinction is structural, not a list of spellings;
// see `harness/browser.mjs::erring` (SKEIN-998, SKEIN-1010).
const { errors: noise, sayBlips } = erring(page);
// Merge asks first, and a dialog Playwright leaves alone is auto-dismissed — which would test the
// cancel path while reading like the merge path.
page.on("dialog", d => d.accept());

// **Every act that reaches GitHub refuses**, and the presses are counted so no assertion below can
// be satisfied by a button that did nothing. The answer is a 200 carrying `ok:false`, which is
// exactly what the server sends: an act GitHub refused is not an HTTP failure.
//
// `ask` and `draft` are the exception, and not an inconsistency: they go nowhere near GitHub — they
// are skein answering the reader — so there is no refusal to pose, and what SKEIN-416 is about is
// what the page does with the ANSWER. They are held back by `answerDelayMs` on purpose: an answer
// that arrives in the same frame as the press never meets the state under test, which is the reader
// having put their hands back in the composer while skein thinks.
//
// Strings no other part of this page produces, so "the answer is on screen" cannot be answered by
// the chip, the label, or the question the reader typed — the same rule `revdraft.mjs` states.
const ANSWERED = "DEEP-IN-THE-ANSWER-it-takes-the-lock-twice-on-the-error-path";
const DRAFTED = "DEEP-IN-THE-DRAFT-this-returns-before-the-unlock";
let answerDelayMs = 0;
const acts = [];
await page.route("**/api/repos/*/review/*/act", async route => {
  const sent = JSON.parse(route.request().postData() || "{}");
  acts.push(sent);
  if (sent.kind === "ask" || sent.kind === "draft") {
    if (answerDelayMs) await new Promise(r => setTimeout(r, answerDelayMs));
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ ok: true, text: sent.kind === "ask" ? ANSWERED : DRAFTED }),
    });
  }
  await route.fulfill({
    status: 200,
    contentType: "application/json",
    body: JSON.stringify({ ok: false, error: REFUSAL }),
  });
});

const settle = (ms = 400) => page.waitForTimeout(ms);
const base = `http://127.0.0.1:${port}`;

/// What a reader can see, anywhere on the page — the same question the report asked, asked the same
/// way. `innerText` rather than `textContent`, so an element that is in the markup and not on the
/// screen does not answer for one that is.
const onScreen = () => page.evaluate(() => document.body.innerText);
/// Does the reason a press failed appear ANYWHERE a reader would find it?
const saysWhy = async () => /405|conflict|refus|could not|did not go through/i.test(await onScreen());

await page.goto(`${base}/?t=${API_TOKEN}`, { waitUntil: "domcontentloaded" });
await settle(800);

// **Every answer the PAGE has read, with the URL it came from** (SKEIN-833).
//
// Three checks below assert that a late answer disturbed nothing, and an assertion like that is
// worth exactly what the proof that the answer arrived is worth. A fixed beat in front of one fails
// in the direction nobody notices: where a positive assertion behind a beat goes red on a slow box
// and gets re-run, a negative one goes GREEN, having observed nothing. The note check below is the
// plainest case — it held a write back 1500ms and then waited 2500ms for the answer to try to steal
// the caret, so on a box where that round trip costs more than 2500ms the answer landed after the
// reading, the caret was trivially where it had been, and the check reported §6 focus rule 2
// holding without ever having posed it.
//
// The routes' own records say when a request ARRIVED and when this process answered it. They cannot
// say when the page got to that answer — and for an answer the page is supposed to throw away there
// is nothing on screen that ever will. So the record is taken one microtask in front of the page's
// own handler: every reader here is `fetch(…).then(r => r.json()).then(use)`, and wrapping `json()`
// puts `use` behind the push below. `page.evaluate` runs at a task boundary, by which time every
// pending microtask has drained — so a URL visible from here is an answer the page has finished
// handling, whether handling it meant drawing something or deciding to discard it.
await page.evaluate(() => {
  window.__answered = [];
  const json = Response.prototype.json;
  Response.prototype.json = function () {
    const url = this.url;
    return json.call(this).then(v => { window.__answered.push(url); return v; });
  };
});
/// How many answers the page has read so far — the mark a check takes before the request it is about.
const answersRead = () => page.evaluate(() => window.__answered.length);
/// Wait until the page has READ an answer from a URL matching `re`, arriving after the `from`th.
///
/// It throws rather than answering false: "the answer never came" is the defect this whole item is
/// about, and a check that can reach its assertion without it must not reach it green.
const answerLands = async (re, from, what) => {
  await page.waitForFunction(([src, n]) => window.__answered.slice(n).some(u => new RegExp(src).test(u)),
    [re.source, from], { timeout: 25000 })
    .catch(async () => {
      // The last few, by path. This list runs to dozens on a pane that has been open for a section,
      // and a failure nobody can read to the end is a failure nobody acts on.
      const seen = await page.evaluate(n => window.__answered.slice(n).slice(-8)
        .map(u => new URL(u).pathname), from);
      throw new Error(`${what} never reached the page — the last answers it read were `
        + `${JSON.stringify(seen)}, so there was nothing here for this check to be disturbed by`);
    });
};

console.log("\nthe pane");
await check("the queue arrives", async () => {
  await page.click("#revbtn");
  await settle(600);
  await page.evaluate(() => openReview("acme"));
  await page.waitForFunction(() => !revLoading && revQueue && (revQueue.prs || []).length >= 2,
    null, { timeout: 30000 });
});

// Opened by calling the page's own `toggleRevRow` rather than by clicking the row's line: the line
// and what it draws are review.mjs's subject and are asserted there. What has to be real here is
// the row's control strip and what a press to it does.
//
// `toggleRevRow` TOGGLES, and most checks below inherit whatever row the one before them left open
// — so opening is spelled "fold everything, then open this", which also forces the fresh render a
// check that has just cleared `revPending` is asking for.
const openRow = async key => {
  // A group that draws a count until it is asked (SKEIN-302) has no rows in the DOM at all, and a
  // conflicted pull request lands in one — so the group is opened first, exactly as a reader would,
  // and only where it is actually folded (clicking an open one would close it).
  await page.evaluate(() => {
    for (const lane of document.querySelectorAll("#revpane .revlane")) {
      const h = lane.querySelector("h4.revfold");
      if (h && !lane.querySelector(".revrow")) h.click();
    }
  });
  await settle(300);
  await page.evaluate(k => { for (const o of [...revOpen]) toggleRevRow(o); toggleRevRow(k); }, key);
  await page.waitForSelector(`#revpane .revrow[data-rk="${key}"].open .revrowacts`, { timeout: 20000 })
    .catch(async () => {
      const where = await page.evaluate(() => [...document.querySelectorAll("#revpane .revlane")]
        .map(l => [l.dataset.lane, [...l.querySelectorAll(".revrow")].map(r => r.dataset.rk)]));
      throw new Error(`${key} never opened — the queue on screen is ${JSON.stringify(where)}`);
    });
};
await check("the row opens, and the merge control is in it", async () => {
  await openRow("acme#1");
  const acts = await page.$$eval("#revpane .revrow.open .revrowacts .revchip", els => els.map(e => e.textContent.trim()));
  if (!acts.includes("merge")) throw new Error(`no merge control on the open row: ${JSON.stringify(acts)}`);
});

console.log("\na merge GitHub refuses");
await check("pressing merge really sends the act", async () => {
  await page.click("#revpane .revrow.open .revrowacts .revchip:has-text('merge')");
  for (let i = 0; i < 40 && !acts.length; i++) await settle(100);
  if (!acts.length) throw new Error("the press sent nothing — nothing below is about the refusal");
  if (acts[acts.length - 1].kind !== "merge") throw new Error(`the press sent ${acts[acts.length - 1].kind}`);
});

// **The assertion the report is about.** A NAMED element — the receipt in the bar the merge was
// pressed from — carries the reason. Not "something on the page changed": the reader pressed a
// control, and the answer belongs in the control they pressed.
await check("the strip the merge was pressed from wears the refusal", async () => {
  const el = await find("#revpane .revrow.open .revrowacts .revreceipt.failed", { within: 10000 });
  if (!el) {
    throw new Error(`no .revreceipt.failed on the row's strip after a refused merge — the page says `
      + `${JSON.stringify((await page.$eval("#revpane .revrow.open .revrowacts", e => e.innerText).catch(() => "")).slice(0, 200))}`);
  }
  const said = (await el.innerText()).trim();
  if (!/405|conflict|refus/i.test(said)) throw new Error(`the receipt does not name the reason: ${JSON.stringify(said)}`);
});

await check("and a reader can see why, in words, anywhere on the page", async () => {
  if (!await saysWhy()) throw new Error(`the failure appears nowhere on screen: ${JSON.stringify((await onScreen()).slice(0, 400))}`);
});

// It STAYS. The measured failure had a twenty-second poll find nothing; the opposite defect — a
// receipt that flashes and clears — would read the same way to anyone not staring at the bar.
await check("the refusal is still there five seconds later, unpressed", async () => {
  await settle(5000);
  const el = await find("#revpane .revrow.open .revrowacts .revreceipt.failed");
  if (!el) throw new Error("the refusal cleared itself — a reader who looked away missed it entirely");
  const said = (await el.innerText()).trim();
  if (!/405|conflict|refus/i.test(said)) throw new Error(`the receipt lost the reason: ${JSON.stringify(said)}`);
});

await check("and it offers the two ways on: try again, and GitHub", async () => {
  const chips = await page.$$eval("#revpane .revrow.open .revrowacts .revchip", els => els.map(e => e.textContent.trim()));
  if (!chips.some(c => /try again/i.test(c))) throw new Error(`no way to retry the refused act: ${JSON.stringify(chips)}`);
  const link = await page.$("#revpane .revrow.open .revrowacts a[href*='/pull/1']");
  if (!link) throw new Error("no link to the pull request on GitHub, where the refusal can be understood");
});

await check("a refused merge never marks the row decided", async () => {
  const decided = await page.evaluate(() => [...revDecided]);
  if (decided.includes("acme#1")) throw new Error("a merge that never happened marked its row done");
});

console.log("\nfolding the row");
// The receipt lives where the press was, INSIDE the row's body — so a collapsed row used to look
// exactly like a row nothing had been asked of, and Esc took the only answer on screen away with
// it. The mark on the line is what survives that.
await check("the queue row carries the refusal after Esc", async () => {
  await page.keyboard.press("Escape");
  // The fold is what Esc does, so it is what the press is waited for (SKEIN-776's shape). A beat
  // that ran out first reports "esc did not fold the row" about a keypress still in flight.
  await page.waitForFunction(() => !document.querySelector("#revpane .revrow.open"),
    null, { timeout: 10000 }).catch(() => { throw new Error("esc did not fold the row"); });
  const el = await find('#revpane .revrow[data-rk="acme#1"] .revtag.refused', { within: 10000 });
  if (!el) throw new Error("the collapsed row shows no sign that the merge was refused");
  const said = (await el.innerText()).trim();
  if (!/merge/.test(said)) throw new Error(`the mark does not say which act was refused: ${JSON.stringify(said)}`);
  if (!/refus/i.test(said)) throw new Error(`the mark does not say it was refused: ${JSON.stringify(said)}`);
  // And the whole answer is one click away, where the press was — the mark is a way in, not a
  // replacement for the sentence.
  await page.click('#revpane .revrow[data-rk="acme#1"] .revline');
  // `find` asks once by default, so the beat that stood here was the whole of the wait for the row
  // to open. It is the wait now, and it ends the moment the receipt is drawn.
  const receipt = await find('#revpane .revrow[data-rk="acme#1"] .revreceipt.failed', { within: 10000 });
  if (!receipt) throw new Error("opening the row shows no receipt for the refused act");
  const why = (await receipt.innerText()).trim();
  if (!/405|conflict|refus/i.test(why)) throw new Error(`the row's receipt does not name the reason: ${JSON.stringify(why)}`);
});

console.log("\nthe press that vanished");
// **The paint that carries a refusal is never deferrable** (SKEIN-385).
//
// §6 rule 2 holds a render while the pane owns a caret or a live selection, so a summary landing
// cannot take the caret out of a half-typed comment. `revPendingPaint` handed its fallback to that
// same deferral — and a press's answer is the one render that must never wait for the reader's
// hands, which is what `renderReviewNow` exists to say (SKEIN-264, and `revRepaintRow` since
// SKEIN-284). Measured with it deferred: the act posted, GitHub refused it, `revPending` reached
// `failed`, and the bar went on offering `approve · request changes… · comment… · merge`. The
// receipt never appeared — not the refusal and not even the "posting…" before it.
//
// The press is dispatched with `el.click()` rather than the mouse, and that is a statement about
// the case rather than a shortcut: a real mouse click both collapses the selection and takes focus
// out of the textarea, so it CANNOT reach this branch, and a suite that drove the mouse here would
// pass with the deferral put back — which is exactly what it did before this comment was written.
// What is being asserted is the invariant, and the states it is asserted from are real ones: the
// composer whose corpse is still in the DOM is the one the press itself cleared, and the caret in
// it is where the reader left it.
await check("a refusal lands even when the pane is holding a render", async () => {
  const before = acts.length;
  await page.evaluate(() => { revPending.clear(); revComposing = null; });
  await openRow("acme#2");
  await page.click("#revpane .revrow.open .revrowacts .revchip:has-text('comment')");
  await page.waitForSelector("#revpane .revcompose textarea", { timeout: 5000 });
  // The precondition is read INSIDE the press, immediately before it: the fix rebuilds the pane
  // and takes the caret with it, so asking afterwards would ask about the wrong instant and answer
  // "no" for the one reason that means the fix worked.
  const held = await page.evaluate(() => {
    document.querySelector("#revpane .revcompose textarea").focus();
    const was = revRenderHeld();
    [...document.querySelectorAll("#revpane .revrow.open .revrowacts .revchip")]
      .find(e => e.textContent.trim() === "merge").click();
    return was;
  });
  if (!held) throw new Error("the pane was not holding the render at the press — not the case under test");
  for (let i = 0; i < 60 && acts.length === before; i++) await settle(100);
  if (acts.length === before) throw new Error("the press sent nothing — this is not the case under test");
  const el = await find("#revpane .revrow.open .revrowacts .revreceipt.failed", { within: 10000 });
  if (!el) {
    const bar = await page.$eval("#revpane .revrow.open .revrowacts", e => e.innerText).catch(() => "(no open row)");
    const state = await page.evaluate(() => (revPending.get("acme#2") || {}).state || "(none)");
    throw new Error(`the act reached "${state}" and the bar still reads ${JSON.stringify(bar.trim())}`
      + " — the press vanished, which is the whole of SKEIN-385");
  }
  const said = (await el.innerText()).trim();
  if (!/405|conflict|refus/i.test(said)) throw new Error(`the receipt does not name the reason: ${JSON.stringify(said)}`);
});

console.log("\na verdict GitHub refuses, from the queue");
// The other half of `revAct`, and the shape of the owner's live report — "I clicked post on 729 PR
// and it never went through, it still says posting…". A verdict is HELD for eight seconds before it
// is sent, so the answer arrives long after the press: the receipt has to make it through the wait
// and through the "posting…" it wears meanwhile, and never stop there.
await check("a refused verdict is not left saying posting…", async () => {
  const before = acts.length;
  // A clean strip: the cases above left both rows wearing a refusal, and a strip that is already a
  // receipt has no verdict to press.
  await page.evaluate(() => { revPending.clear(); revComposing = null; });
  await openRow("acme#2");
  await page.waitForSelector("#revpane .revrow.open .revrowacts .revchip:has-text('approve')", { timeout: 10000 });
  await page.click("#revpane .revrow.open .revrowacts .revchip:has-text('approve')");
  // The undo window (REV_UNDO_MS = 8s) plus the round trip.
  for (let i = 0; i < 150 && acts.length === before; i++) await settle(100);
  if (acts.length === before) throw new Error("the held approval never posted at all");
  const el = await find("#revpane .revrow.open .revrowacts .revreceipt.failed", { within: 10000 });
  if (!el) {
    const acts = await page.$eval("#revpane .revrow.open .revrowacts", e => e.innerText).catch(() => "");
    throw new Error(`the row never said the approval was refused — it reads ${JSON.stringify(acts.trim())}`);
  }
  const said = (await el.innerText()).trim();
  if (/posting/i.test(said)) throw new Error(`the receipt is still saying it is posting: ${JSON.stringify(said)}`);
  if (!/405|conflict|refus/i.test(said)) throw new Error(`the receipt does not name the reason: ${JSON.stringify(said)}`);
});

// **The moment it happens, for a reader who has moved on** (SKEIN-417).
//
// A verdict fires eight seconds AFTER the press, so being elsewhere when GitHub refuses it is the
// ordinary case rather than the edge. `revFire` says it out loud then, and the toast was its only
// voice at that moment — 3500ms, no link, on a pane the reader may not even be looking at. The row
// keeps its durable mark either way (asserted below, because a longer toast must not have been
// bought by dropping it), but the mark is what you find LATER; this is about being told now.
//
// The wait is measured from when the toast actually appears, not from the press: 3500ms is the life
// under test, and a check that started its clock at the press would be asserting the round trip.
await check("a refusal you are not looking at links to the pull request and outlives 3.5 seconds", async () => {
  const before = acts.length;
  await page.evaluate(() => {
    revPending.clear(); revComposing = null;
    const t = document.getElementById("toast");
    if (t) { t.classList.remove("show"); t.innerHTML = ""; }
  });
  await openRow("acme#2");
  await page.waitForSelector("#revpane .revrow.open .revrowacts .revchip:has-text('approve')", { timeout: 10000 });
  await page.click("#revpane .revrow.open .revrowacts .revchip:has-text('approve')");
  // Away, before the window lapses — the whole point is that the strip the press was made in is not
  // on screen when the answer comes back.
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector("#revpane .revrow.open"),
    null, { timeout: 10000 })
    .catch(() => { throw new Error("esc did not fold the row — its strip is still on screen"); });

  // The undo window (8s) plus the round trip.
  let shown = null;
  for (let i = 0; i < 200 && !shown; i++) {
    shown = await page.evaluate(() => {
      const t = document.getElementById("toast");
      return t && t.classList.contains("show") ? { at: Date.now(), text: t.innerText, href: (t.querySelector("a") || {}).href || "" } : null;
    });
    if (!shown) await settle(100);
  }
  if (acts.length === before) throw new Error("the held approval never posted at all");
  if (!shown) throw new Error("nothing was said at all when the act was refused away from its row");
  if (!/#2/.test(shown.text) || !/405|conflict|refus/i.test(shown.text)) {
    throw new Error(`the notice does not say which pull request was refused, or why: ${JSON.stringify(shown.text)}`);
  }
  if (shown.href !== "https://github.com/acme/thing/pull/2") {
    throw new Error(`the notice is not a way to the pull request — its link is ${JSON.stringify(shown.href)}`);
  }
  // Past 3500ms, measured from the toast itself. The old life is the thing being ruled out.
  const waitFrom = shown.at;
  while (Date.now() - waitFrom < 5000) await settle(200);
  const still = await page.evaluate(() => {
    const t = document.getElementById("toast");
    return !!t && t.classList.contains("show");
  });
  if (!still) throw new Error(`the notice was gone ${Date.now() - waitFrom}ms after it appeared — a reader who glanced away missed the only thing said at the moment it happened`);

  // And none of that was bought by dropping what SKEIN-385 put on the row.
  const mark = await page.$('#revpane .revrow[data-rk="acme#2"] .revtag.refused');
  if (!mark) throw new Error("the row lost its durable mark for the refused act");
});

console.log("\na merge skein already knows GitHub will refuse");
// **The smaller half, and deliberately after the rest** (SKEIN-415). Disabling a control can only
// be an improvement once a failed act is visible wherever it happens — otherwise it is one more
// way for a press to go quiet. So this is asserted with the whole of the suite above still
// standing, and with the reason on screen rather than in a tooltip: a control that is dim and mute
// is worse than one that fails loudly.
const barChips = () => page.$$eval("#revpane .revrow.open .revrowacts .revchip",
  els => els.map(e => ({ text: e.textContent.trim(), disabled: e.disabled, title: e.title })));

await check("a merge GitHub has already refused is disabled, and says so on the screen", async () => {
  const before = acts.length;
  await page.evaluate(() => { revPending.clear(); revComposing = null; });
  await openRow("acme#3");
  const known = await page.evaluate(() => (revKeyPr("acme#3") || {}).mergeable);
  if (known !== false) throw new Error(`the row skein is holding says mergeable=${JSON.stringify(known)} — nothing here is about a conflict`);
  const chips = await barChips();
  const merge = chips.find(c => c.text === "merge");
  if (!merge) throw new Error(`the merge control vanished instead of saying why it cannot run: ${JSON.stringify(chips.map(c => c.text))}`);
  if (!merge.disabled) throw new Error("a merge GitHub has already refused is still offered as a live control");
  // The reason, in words, next to the control it is about — not only in a `title` nobody hovers.
  const why = await page.$eval("#revpane .revrow.open .revrowacts .revcannot", e => e.innerText.trim()).catch(() => "");
  if (!/conflict/i.test(why) || !/main/.test(why)) {
    throw new Error(`the disabled control does not say why on the screen — beside it reads ${JSON.stringify(why)}`);
  }
  // And it took nothing else with it: a conflicted change is still one you can approve or comment
  // on, which is most of what this pane is for.
  const alsoDead = chips.filter(c => c.text !== "merge" && c.disabled).map(c => c.text);
  if (alsoDead.length) throw new Error(`disabling the merge took the verdicts with it: ${JSON.stringify(alsoDead)}`);
  // Pressed anyway, the way a reader would: nothing goes out.
  await page.evaluate(() => {
    const el = [...document.querySelectorAll("#revpane .revrow.open .revrowacts .revchip")].find(e => e.textContent.trim() === "merge");
    el.click();
  });
  await settle(400);
  if (acts.length !== before) throw new Error("the disabled merge still sent an act");
});

// Unknown is not "no", all the way from `prq::Pr::mergeable`'s `Option<bool>`. GitHub reports
// UNKNOWN for a while after every push, and taking the merge away for that long would be a worse
// bug than the one being fixed — a pull request that merges perfectly well, with no way to merge it.
await check("a pull request GitHub has not judged yet still offers the merge", async () => {
  await page.evaluate(() => { revPending.clear(); revComposing = null; });
  await openRow("acme#1");
  const known = await page.evaluate(() => (revKeyPr("acme#1") || {}).mergeable);
  if (known === false) throw new Error("the row posed as unknown is not unknown — this check proves nothing");
  const merge = (await barChips()).find(c => c.text === "merge");
  if (!merge) throw new Error("no merge control at all on a pull request nothing is known to be wrong with");
  if (merge.disabled) {
    throw new Error(`unknown was read as "no": mergeable=${JSON.stringify(known)} and the merge was taken away anyway`);
  }
});

await check("no page errors along the way", () => {
  sayBlips();
  if (noise.length) throw new Error(noise.join("\n"));
});

// ---------- report ----------
const failed = report({ log });

await browser.close();
fx.github.close();
const leftRunning = stopThenRemove([fx.root], { keep: failed.length > 0 });
if (failed.length) console.log(`fixture kept for inspection: ${fx.root}`);
process.exit(failed.length || leftRunning.length ? 1 : 0);

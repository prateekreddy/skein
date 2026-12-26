// The ledger a browser suite keeps, and the two things it asks a page.
//
// `check` / `mustSee` / the report at the bottom were copied into five suites apiece. The copies
// had already drifted in the one way that matters to somebody reading a failure: three of them
// printed the failed names BEFORE the server log, and two after — and both `smoke.mjs` and
// `onboarding.mjs` carried a comment explaining that after is the right answer, because
// `browser_suites.rs` shows only the tail of a suite's output and names printed above a 25-line log
// are names nobody sees. One copy, so that argument is settled in one place.
//
// That argument was right about the order and wrong about what it ordered. Ordering NAMES is
// arranging the least useful thing: a name says which check failed and nothing about why, and a
// suite with more failures than the window has lines pushes every message, and the count itself,
// out of the tail whatever the order. `review.mjs` failed 62 of its 82 checks in CI and the 40-line
// window held 38 bare names — no count, no message, no server log — which was read as "the suite
// died before its first check ran" and went into a work item as that (SKEIN-623). So `report` now
// ends with a bounded block carrying the count and the first few failures WITH their reasons, and
// the tail is guaranteed to hold it however many checks failed.

/** **How long one check may wait before it is a failure** (SKEIN-516's row.mjs hang, 2026-09-25).
 *
 *  A check is an `await`, and an `await` on something that never settles — a route held open, a
 *  promise nobody resolves, a page that never answers — used to hold the suite for as long as
 *  whoever ran it would wait: nine hours, once. Every other wait here has its own timeout and throws
 *  when it expires; this is the one that covers a wait somebody forgot to bound. Generous on
 *  purpose: the whole of `review.mjs` runs in about a minute, so a single check this slow is broken
 *  rather than slow, and the point is that the run ends and says which check it was.
 *
 *  The work a timed-out check started is not cancelled — nothing can cancel an arbitrary promise —
 *  so a suite goes on against whatever state it left, and its later failures are the first one's
 *  consequences. The report's "first few failures" rule already reads them that way. */
const CHECK_DEADLINE_MS = 300_000;

/** A run's checks, and the report that names the ones that failed.
 *
 * `whole` prints a failure's entire message rather than its first line — what a suite about what a
 * first run SAYS wants, since the evidence is usually the part after the colon.
 *
 * `putBack` is run after a check that failed, for a suite whose checks each leave the page as the next
 * wants it: what the failed one opened is closed there, so one failure is not twenty (SKEIN-2130). */
export function ledger({ whole = false, deadline = CHECK_DEADLINE_MS, putBack = async () => {} } = {}) {
  const results = [];
  const say = e => {
    const text = String((e && e.message) || e);
    return whole ? text.split("\n").map(l => "        " + l).join("\n") : "        " + text.split("\n")[0];
  };
  return {
    results,
    /** Run one check. A throw is a failure with a name, never a crashed suite.
     *
     * The formatted message is kept beside the name, not only printed: it is printed here at the
     * point of failure, which for a long suite is hundreds of lines above the end, and [`report`]
     * needs it again to put a diagnosis inside the window a reader actually sees. */
    async check(name, fn) {
      let timer;
      const overdue = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(
          `still waiting after ${deadline / 1000}s — a wait that never ends fails its check rather than holding the suite open`)),
          deadline);
      });
      try { await Promise.race([fn(), overdue]); results.push([true, name]); console.log(`  ok    ${name}`); }
      catch (e) {
        const why = say(e);
        results.push([false, name, why]);
        console.log(`  FAIL  ${name}\n${why}`);
        await putBack().catch(err => console.log(`        and the page could not be put back:\n${say(err)}`));
      }
      finally { clearTimeout(timer); }
    },
    /** The value form: what was got, what was wanted, compared as JSON. */
    value(name, got, want) {
      const ok = JSON.stringify(got) === JSON.stringify(want);
      const why = `        got ${JSON.stringify(got)} want ${JSON.stringify(want)}`;
      results.push([ok, name, ok ? "" : why]);
      console.log(ok ? `  ok    ${name}` : `  FAIL  ${name}\n${why}`);
    },
    /** Everything that failed, said three times over, cheapest first — because the reader who
     * matters most sees only the end.
     *
     * In order: the full list of names, which is complete and may be cut; the server's log, whose
     * last line is often the whole diagnosis (`skein: reading acme: …`); and last, the block this
     * function exists for — the count, and the first `reasons` failures each with its message.
     *
     * **The closing block is bounded and the last thing printed, so a tail of any workable size
     * holds it whatever N was.** That is the property `browser_suites.rs::tail` is sized against
     * (its doc does the arithmetic): at most `reasons` × (2 + `lines`) + 3 lines — 28 as it stands,
     * 13 when the messages are one line. The old shape had no such bound — 62 failures printed 62 names
     * after the log and pushed everything worth reading out of a 40-line window.
     *
     * FIRST few rather than a sample: an early failure is usually the cause of the later ones, and
     * "first" is a rule a reader can apply without knowing how the list was built.
     *
     * A consequence worth having: the block's absence now means something. A suite whose output
     * ends without it really did die before reporting, which is what the CI log was misread as
     * saying when the block did not exist. */
    report({ log, tail = 25, reasons = 5, lines = 3 } = {}) {
      const failed = results.filter(([ok]) => !ok);
      if (!failed.length) {
        console.log(`\nall ${results.length} checks passed`);
        return failed;
      }
      console.log(`\n${failed.length} of ${results.length} checks failed:`);
      for (const [, name] of failed) console.log(`  ✗ ${name}`);
      if (log) console.log(`\nserver log:\n${log().split("\n").slice(-tail).join("\n")}`);
      const shown = failed.slice(0, reasons);
      console.log(`\n${failed.length} of ${results.length} checks failed. The first ${shown.length}, with the reason:`);
      for (const [, name, why] of shown) {
        // Capped rather than trusted: `whole: true` keeps a whole stack, and one long message
        // would spend the window the other four reasons are supposed to share.
        const said = String(why || "        (no message)").split("\n");
        const cut = said.slice(0, lines).join("\n") + (said.length > lines ? "\n        …" : "");
        console.log(`  ✗ ${name}\n${cut}`);
      }
      if (failed.length > shown.length) {
        console.log(`  … and ${failed.length - shown.length} more, named in the list above.`);
      }
      return failed;
    },
  };
}

/** Present in the DOM is not enough — it has to be on screen.
 *
 * **Waited for, up to `within`, rather than asked once.** A render returns having written the DOM;
 * whether the browser has laid it out yet is the browser's own business, and on a loaded machine
 * that gap is wider than any fixed `settle` a caller can guess. Asked once, the element reads as
 * "in the DOM but not visible", which is a sentence about a stylesheet — so the failure sends
 * whoever reads it looking for a CSS rule that was never there. That is not a hypothetical: it is
 * what `review.mjs`'s expanded-row check reported on a four-lane run, and it is the same defect
 * class as a check that waits on a duration instead of on the thing it is about (SKEIN-621).
 *
 * The assertion itself is unchanged and cannot be satisfied by patience: an element a rule really
 * is hiding has a zero box for as long as anyone waits, and fails with the same sentence and the
 * time it was given. A visible one answers on the first look, so a green run pays nothing.
 *
 * **It answers with a LOCATOR, and that is what makes the answer safe to keep** (SKEIN-716). This
 * function used to return the `ElementHandle` it had measured — a pointer to one node, which the
 * next repaint detaches, because `renderReview` replaces `#revpane`'s whole `innerHTML`
 * (src/web/app/review.js) and several timers can fire it between a check finding something and
 * acting on it: the in-flight poll, `revStaleTimer`, a reading landing on the stream. On an idle
 * box that gap holds nothing; on four lanes pinned to one core it holds a whole repaint, and the
 * act died with `elementHandle.click: Element is not attached to the DOM`. A locator is the
 * *query*, re-resolved at the moment of the act and retried while the page is unstable, so the same
 * repaint costs a retry instead of the run.
 *
 * **A locator protects an ACT and not a READ, so what the caller does with this answer still
 * decides whether the gap is closed** (SKEIN-751). `locator.evaluate` is two protocol calls —
 * `waitForSelector({state:"attached"})` and then `handle.evaluate`, which is `Locator._withElement`
 * in playwright-core 1.62.0 —
 * `grep -n '_withElement' tests/ui/node_modules/playwright-core/lib/coreBundle.js` —
 * and the second is handed a node the repaint between them has already detached. Nothing throws,
 * which is what makes it expensive:
 * `getComputedStyle` of a detached node answers "" for every property and its `scrollWidth` is 0,
 * so the check reports a thing that is on screen as hidden and sends the reader after a CSS rule
 * again. Measured against a page repainting on a 0ms timer, 400 reads apiece: `locator.evaluate`
 * came back invisible 162 times, `page.$eval` 83 (it splits the same way), and a single
 * `page.evaluate` doing its own `querySelector` 0. So wait with this, and READ with one
 * `page.evaluate` that queries and measures in the same page task — `review.mjs`'s "each row says
 * in words why it needs you" is the worked example.
 *
 * `.first()` rather than the bare locator, because `$` answered with the first match and a bare
 * locator matching two elements refuses to act at all (Playwright's strict mode) — the point here
 * is to change what goes stale, not what a suite is allowed to say.
 *
 * The handle inside the loop is measured and dropped inside one iteration, and a repaint landing on
 * the measurement answers `null` rather than throwing, which sends the loop round to resolve `sel`
 * against the document that now exists. That is the difference between holding a handle and using
 * one. */
export function seeing(page, { within = 5000 } = {}) {
  return async function mustSee(sel, why) {
    const deadline = Date.now() + within;
    let el = null;
    for (;;) {
      el = await page.$(sel);
      const box = el && (await el.boundingBox().catch(() => null));
      if (box && box.width > 0 && box.height > 0) return page.locator(sel).first();
      if (Date.now() >= deadline) break;
      await page.waitForTimeout(50);
    }
    if (!el) throw new Error(`${why}: no element matches ${sel} (waited ${within}ms)`);
    throw new Error(
      `${why}: ${sel} is in the DOM but not visible (zero box after ${within}ms) — a CSS rule is hiding it`);
  };
}

/** The first match of `sel` as a locator, or `null` when nothing matches — [`seeing`]'s argument
 * for the checks that are not about visibility (SKEIN-716).
 *
 * This is what `const el = await page.$(sel)` and `await page.waitForSelector(sel).catch(() => null)`
 * become at a site that goes on to ACT on, or read from, what it found. Both of those answer with an
 * `ElementHandle`; the handle names one node, and the node is gone the moment the pane repaints
 * under it. What the check meant was the selector, so that is what it keeps.
 *
 * **`within: 0` asks once and does not wait**, which is `$`'s timing exactly — deliberately the
 * default, so swapping a `$` for this one changes what is held and nothing about when. Pass a
 * duration for `waitForSelector`'s timing instead.
 *
 * It answers `null` rather than throwing because these are the sites that say what was missing in
 * their own words — "no .revreceipt.failed on the row's strip after a refused merge", and then the
 * strip's text — and a generic timeout in place of that sentence is a worse failure, not a
 * stricter one. */
export function finding(page) {
  return async function found(sel, { within = 0 } = {}) {
    const at = page.locator(sel).first();
    if (await at.count()) return at;
    if (within <= 0) return null;
    return at.waitFor({ state: "attached", timeout: within }).then(() => at, () => null);
  };
}

/** A fixed wait, with this suite's own default. UI-9 is the case against most of these; until they
 * are conditions, they are at least one function. */
export function settler(page, ms = 700) {
  return (n = ms) => page.waitForTimeout(n);
}

/** The hints on screen that their field is too narrow to show, each with its width and the room it has. */
export function hintsCut(page) {
  return page.evaluate(() => {
    const pen = document.createElement("canvas").getContext("2d");
    return [...document.querySelectorAll("input[placeholder]")].filter(e => e.offsetWidth && e.placeholder).map(e => {
      const how = getComputedStyle(e);
      pen.font = how.font;
      // Not from `clientWidth`, which leaves a field's padding out in some Chromiums and not in others.
      const edges = ["paddingLeft", "paddingRight", "borderLeftWidth", "borderRightWidth"].reduce((n, k) => n + parseFloat(how[k]), 0);
      return { hint: e.placeholder, wide: Math.round(pen.measureText(e.placeholder).width),
        room: Math.round(e.getBoundingClientRect().width - edges) };
    }).filter(h => h.wide > h.room);
  });
}

/** The trimmed text of one selector, or "" when nothing matches. */
export function texter(page) {
  return async sel => ((await page.$eval(sel, e => e.textContent).catch(() => "")) || "").trim();
}

/** Is this console error the BROWSER reporting on its own transport, rather than the PAGE erring?
 * (SKEIN-998, SKEIN-1010.)
 *
 * **What "no page errors" is actually for**: the page's own JavaScript did not error. A thrown
 * exception is unambiguous — `pageerror` fires only for those. A `console` message is not: an error
 * type is also how Chromium reports a failed resource load, e.g. "[console] Failed to load
 * resource: net::ERR_NETWORK_CHANGED" — a transport blip, not a page bug, and under multi-lane load
 * (four lanes building and running suites at once, `df /var/tmp` at 99%) it failed one suite with
 * every other check green. Filtering that string would only move the failure to the next spelling,
 * the exact shape SKEIN-647 already named as a check that goes stale and is trusted anyway.
 * (Deliberately not naming a Chromium error code in backticks anywhere in this comment: this tree
 * does not define one, and a check for "the prose names a symbol the tree does not have" is right to
 * say so — the whole point is that the distinction is structural, not a list of spellings.)
 *
 * The two ARE distinguishable, structurally rather than by string: Playwright surfaces a page's own
 * console API call via the CDP event that call raises, which always carries the call's arguments —
 * even a bare one-argument call has `args().length === 1`. A failed resource load reaches Playwright
 * via CDP's separate log-entry event instead (Chromium's own diagnostic channel, covering network
 * failures, HTTP statuses, CSP, deprecations, …), which is handed only pre-formatted text and never
 * any arguments — `args().length === 0`, always. Verified against this harness's own Playwright by
 * driving both shapes through this function: a real two-argument console error arrived with
 * `args().length === 2` and a `location()` pointing at the calling script, while an aborted request,
 * a 404 and a 500 all arrived with `args().length === 0` and a `location()` pointing at the
 * resource. Three different spellings of the browser's text, one structure — which is the evidence
 * that the rule is spelling-independent. An unhandled promise rejection raises `pageerror` and no
 * console event at all, so it is still a failure rather than something this excuses. */
export function browserLevel(m) {
  return m.args().length === 0;
}

/** Everything a page got wrong, with the browser's own complaints kept apart from it.
 *
 * Five suites had copied `page.on("pageerror", …)` plus `page.on("console", …)` verbatim and let
 * both decide one check's pass/fail, so all five could go red on a transport blip (SKEIN-1010).
 * One copy, and the argument above is settled in one place rather than five.
 *
 * `errors` is the page's own doing and fails a check. `blips` is the browser's, and is REPORTED
 * rather than swallowed — a message that vanishes is how the next diagnosis gets harder — by
 * calling [`sayBlips`] inside the check that reads `errors`.
 *
 * `say` spells a line the way its suite already spelled it. `expected` is for a refusal a suite
 * provokes ON PURPOSE and asserts elsewhere; it is asked FIRST, before the structural question, so
 * that a suite which already had such a filter keeps exactly the messages it kept before. Prefer
 * leaving it unset: the structural rule is what keeps a blip from failing a check, and an
 * `expected` list is a list of the day's spellings with all of SKEIN-647's problems. */
export function erring(page, { say = (kind, text) => `[${kind}] ${text}`, expected = null } = {}) {
  const errors = [];
  const blips = [];
  page.on("pageerror", e => errors.push(say("pageerror", e.message)));
  page.on("console", m => {
    if (m.type() !== "error") return;
    if (expected && expected(m)) return;
    if (browserLevel(m)) { blips.push(say("console", m.text())); return; }
    errors.push(say("console", m.text()));
  });
  return {
    errors,
    blips,
    /** Name the browser-level messages, at the point of the check they did not fail. */
    sayBlips() {
      if (!blips.length) return;
      console.log(`        ${blips.length} browser-level transport message(s) along the `
        + "way — not the page's own JS, so not failing this check, but named rather than swallowed:");
      for (const b of blips) console.log(`        ⚠ ${b}`);
    },
  };
}

/** Close `browser` with no route handler left to fail. The suite's checks have all reported by now, so
 * what a fake reply still under way comes to says nothing about the page, and must not exit the suite
 * 1 after every check passed. Two kinds are under way:
 *
 * - A handler still waiting on the real server (`await route.fetch()`), whose answer is disposed under
 *   it (CI run 50989282496, next-fleet's `/api/boxes` handler). `unrouteAll` with `ignoreErrors` takes
 *   every handler away first and lets one still running fail quietly.
 * - A handler that calls `route.fulfill` without waiting for it, whose failure is nobody's: the process
 *   ends on "Route is already handled!" (next-inbox's `/api/boxes` handler). The listener below takes
 *   those, by the words Playwright gives a reply that has nowhere to go. Anything else goes on to the
 *   listeners that were there (`leaks.mjs`'s `quiesceOnExit`, which ends what the suite started). */
const REPLY_TOO_LATE = /^(route|apiResponse|apiRequestContext)\.[\w]+: (Route is already handled!|Response has been disposed|Target page, context or browser has been closed|Request context disposed)/;
export async function closeBrowser(browser) {
  const theirs = process.rawListeners("unhandledRejection");
  process.removeAllListeners("unhandledRejection");
  process.on("unhandledRejection", (e, p) => {
    if (REPLY_TOO_LATE.test(String((e && e.message) || e))) return;
    for (const l of theirs) l(e, p);
    console.error(e);
    process.exit(1);
  });
  for (const context of browser.contexts()) {
    for (const page of context.pages()) await page.unrouteAll({ behavior: "ignoreErrors" }).catch(() => {});
    await context.unrouteAll({ behavior: "ignoreErrors" }).catch(() => {});
  }
  await browser.close();
}

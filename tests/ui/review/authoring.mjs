// The review pane's browser suite, what a reviewer writes and keeps: setting a row aside, and
// authoring.
//
// One part of `tests/ui/review.mjs`, which runs its parts in order against the page `./setup.mjs`
// opened. Not a suite on its own: every part inherits the queue as the part before it left it, the
// way the single file this was cut from did.

import { check, laneTitles, page, pressRow, settle, until } from "./setup.mjs";

// Back to the queue: a posted verdict leaves its receipt in the reading view and stays there
// (SKEIN-162). (The standing module notes this part opened with went in SKEIN-1607.)
await page.keyboard.press("Escape");
await settle();

console.log("\nsetting aside");
// SKEIN-162 (§7.1): the press is a receipt in place with an undo window, not an immediate act —
// nothing posts inside the window, the row does not vanish under the reader, and only the next
// natural load moves it to the archived lane.
await check("set aside is a receipt in place — undo cancels, the lapse archives, the next load moves it", async () => {
  // Not the row the verdict above went to: an act's receipt stays on the strip in place of the
  // controls (SKEIN-162), so a row just commented on has no `set aside` to press.
  await pressRow("null deref", { collapsedOnly: true });
  await settle();
  const before = await laneTitles("yours");
  await page.click("#revpane .revrow.open .revacts .revchip:has-text('set aside')");
  // The receipt replacing the control IS the press (SKEIN-162), so it is what the press waits for.
  // The ROW's own strip, not the drafted review's beside it: an expanded row grew sections with
  // their own `.revacts`, and a bare selector reads whichever the document reaches first.
  await until(() => /undo/.test(
    document.querySelector("#revpane .revrow.open .revrowacts")?.textContent || ""), null,
    async () => `the control did not become the receipt: "${
      await page.$eval("#revpane .revrow.open .revrowacts", e => e.textContent || "").catch(() => "(no strip)")}"`);
  const strip = await page.$eval("#revpane .revrow.open .revrowacts", e => e.textContent || "");
  if (!/set aside/.test(strip))
    throw new Error(`the receipt does not name the act it is for: "${strip}"`);
  const held = await laneTitles("yours");
  if (held.length !== before.length) throw new Error("the row vanished inside the undo window");
  // undo: the request never left the machine, and the strip returns.
  await page.click("#revpane .revrow.open .revacts .revchip:has-text('undo')");
  await until(() => {
    const said = document.querySelector("#revpane .revrow.open .revrowacts")?.textContent || "";
    return /set aside/.test(said) && !/undo/.test(said);
  }, null, async () => `undo did not restore the strip: "${
    await page.$eval("#revpane .revrow.open .revrowacts", e => e.textContent || "").catch(() => "(no strip)")}"`);
  // Pressed for real: the window lapses, the archive posts, and the row greys IN PLACE.
  await page.click("#revpane .revrow.open .revacts .revchip:has-text('set aside')");
  // The OPEN row: an earlier verdict in this file left its own row marked done, and a bare
  // `.revrow.done` matches that one instantly — the wait would pass before this act had posted.
  await page.waitForSelector("#revpane .revrow.open.done", { timeout: 15000 });
  const after = await laneTitles("yours");
  if (after.length !== before.length) throw new Error("the done row left the lane before the next load");
  // It leaves on the next natural load, by which time you are elsewhere.
  await page.click("#revpane .revhead .revchip:has-text('refresh')");
  // The load the refresh starts, and then the lane it moves the row into — a beat here is a
  // question about GitHub's round trip answered with a stopwatch.
  await until(() => {
    const el = document.querySelector("#revpane .revlane[data-lane='archived']");
    return !revLoading && !!el && el.querySelectorAll(".revtitle").length > 0;
  }, null, "nothing reached the archived lane after the next load");
});

// A phone's width (SKEIN-2086): one screen at a time, and what Back does between them.
//
// Leaf functions: which screen the page is on, from what it knows, and what the browser's history is
// to be told when that changes. src/web/next/phone.js tells it.

// What is on the screen: `{ place, of, item }`, the place, the box or repo it shows, and what is open
// over its list: the Inbox's item or Settings' page, "" for the list. `s` is `{ place, box, repo,
// open, item, setting, settingOpen }`, as the page holds them.
export function phoneScreen(s) {
  const of = s.place === "box" ? s.box : s.place === "repo" || s.place === "memories" ? s.repo : "";
  const item = s.place === "inbox" ? s.open && s.item : s.place === "settings" ? s.settingOpen && s.setting : "";
  return { place: s.place, of: of || "", item: item || "" };
}
export const phoneSame = (a, b) => !!a && !!b && a.place === b.place && a.of === b.of && a.item === b.item;

// The history's step from the screen its present entry holds (`was`, null for none) to `now`:
//
// - "push": another screen, and Back returns to `was`;
// - "replace": the same entry, now showing something else. An answer brings the next item, and Back
//   from any item is the list, not the item answered before it;
// - "back": the item was put away, so its entry goes with it. Without that, the next Back would
//   lead from the list to the list. Only an entry pushed over the list (`over`, `phoneOver`) has one
//   under it: a page of Settings opened from the Inbox has the Inbox;
// - "none".
//
// `settle` when the page came to `now` by itself (its load, or a Back to what is gone): a new screen
// then takes the entry's place.
export function phoneStep(was, now, settle = false) {
  if (!was) return "replace";
  if (phoneSame(was, now)) return "none";
  if (was.place === now.place && was.item) return now.item || !was.over ? "replace" : "back";
  return settle ? "replace" : "push";
}

// Whether `now`, pushed after `was`, is an item over its own list.
export const phoneOver = (was, now) => !!now.item && !!was && was.place === now.place && !was.item;

// Which of the bottom bar's three a place is under: a box, a repo and everything else reached from
// the list of boxes is under Boxes.
export const phoneBar = place => (place === "inbox" || place === "fleet" ? place : "boxes");

// What each of the terminal's keys sends. An arrow has two spellings, and a program that asked for
// the application's (`app`) reads only that one.
export function phoneKeyBytes(key, app) {
  return { esc: "\x1b", up: app ? "\x1bOA" : "\x1b[A", down: app ? "\x1bOB" : "\x1b[B", enter: "\r" }[key] || "";
}

// Which open tabs name a box the fleet no longer has (SKEIN-1776).
//
// **An empty list is not evidence.** The server answers with an empty, or the last good, list
// while `sbx ls` is slow or failing, and the current cockpit once read such an answer as "none of
// these boxes exist any more", dropped every tab, and saved that over the only record of them
// (`openPending` in the old page's board.js, and tests/ui/tabs.mjs for the story). So the same rule
// here: nothing is given up while the fleet lists no box at all — which is also what "not loaded
// yet" looks like — and a box missing from a list that does name boxes is gone.
//
// **Only a box the page has known goes.** `known` is every box this page has seen listed, plus the
// tabs it restored from the saved view: a box that was there and is now missing is gone. A tab
// opened for a box no list has named yet — one being created, or one the pane is waiting for
// (box.js's "wait-box") — is waiting, not gone, and is kept until it arrives.
//
// `boxes` is `/api/boxes` as the page holds it; anything but an array is no answer.
export function goneTabs(tabs, boxes, known) {
  if (!Array.isArray(tabs) || !Array.isArray(boxes) || !boxes.length) return [];
  const listed = new Set(boxes.map(b => b && b.name));
  return tabs.filter(name => !listed.has(name) && !!known && known.has(name));
}
